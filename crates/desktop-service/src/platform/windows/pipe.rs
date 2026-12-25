use super::{
    access::{self, Descriptor, SYSTEM},
    identity::{IdentifyError, identify},
    places,
    service::{self, ServiceError},
    text::wide,
    token::{Token, TokenError},
};
use crate::{
    broker::admission::{Admissions, RecordError},
    ipc::{Account, Endpoint},
    platform::{Connector, Listener, Peer},
};
use std::{
    os::windows::io::{AsHandle as _, AsRawHandle as _, IntoRawHandle as _},
    sync::Arc,
    time::{Duration, SystemTime},
};
use tokio::{
    net::windows::named_pipe::{NamedPipeClient, NamedPipeServer, ServerOptions},
    task::JoinSet,
    time::{Instant, sleep},
};
use windows::{
    Win32::{
        Foundation::{ERROR_PIPE_BUSY, HANDLE},
        Storage::FileSystem::{
            CreateFileW, FILE_FLAG_OVERLAPPED, FILE_SHARE_MODE, OPEN_EXISTING,
            SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT,
        },
        System::Pipes::{GetNamedPipeClientProcessId, GetNamedPipeServerProcessId},
    },
    core::{Error as OsError, PCWSTR},
};

const SERVICE_PIPE: &str = r"\\.\pipe\ArtisanStreet.DesktopService";
const HELPER_PIPE: &str = r"\\.\pipe\ArtisanStreet.DesktopHelper.";
const USE_PIPE: u32 = 0x0012_019b;
const IDENTIFYING: usize = 8;
const BUSY_WAIT: Duration = Duration::from_secs(5);
const BUSY_STEP: Duration = Duration::from_millis(20);

#[derive(Debug, thiserror::Error)]
pub enum ListenError {
    #[error("describe who may open {pipe}")]
    Describe {
        pipe: String,
        #[source]
        source: OsError,
    },
    #[error("create {pipe}")]
    Create {
        pipe: String,
        #[source]
        source: std::io::Error,
    },
    #[error("identify the account that serves the desktop")]
    Account(#[from] TokenError),
    #[error("read which programs were installed")]
    Record(#[from] RecordError),
    #[error("choose a name for a desktop pipe")]
    Name(#[from] getrandom::Error),
}

#[derive(Debug, thiserror::Error)]
pub enum ConnectError {
    #[error("open {pipe}")]
    Open {
        pipe: String,
        #[source]
        source: OsError,
    },
    #[error("use {pipe}")]
    Use {
        pipe: String,
        #[source]
        source: std::io::Error,
    },
    #[error("identify the program behind {pipe}")]
    Server {
        pipe: String,
        #[source]
        source: OsError,
    },
    #[error("ask Windows for the desktop service process")]
    Service(#[from] ServiceError),
    #[error("{pipe} belongs to process {process}, which is not the desktop service")]
    Impostor { pipe: String, process: u32 },
    #[error("identify the account that connects")]
    Account(#[from] TokenError),
    #[error("{pipe} belongs to {owner}, which cannot serve this desktop")]
    Owner { pipe: String, owner: String },
    #[error("a desktop helper on Windows cannot be reached through a socket")]
    Socket,
}

#[derive(Debug)]
pub struct PipeListener {
    name: String,
    access: Descriptor,
    admissions: Arc<Admissions>,
    waiting: NamedPipeServer,
    identifying: JoinSet<(NamedPipeServer, Result<Peer, Refused>)>,
}

#[derive(Debug, thiserror::Error)]
enum Refused {
    #[error("find the process that connected")]
    Client(#[source] OsError),
    #[error("identify the process that connected")]
    Identify(#[from] IdentifyError),
}

fn open(name: &str, access: &Descriptor, first: bool) -> Result<NamedPipeServer, ListenError> {
    let mut attributes = access.attributes();
    unsafe {
        ServerOptions::new()
            .first_pipe_instance(first)
            .reject_remote_clients(true)
            .create_with_security_attributes_raw(name, (&raw mut attributes).cast())
    }
    .map_err(|source| ListenError::Create {
        pipe: name.to_owned(),
        source,
    })
}

fn client(
    pipe: &NamedPipeServer,
    connected: SystemTime,
    admissions: &Admissions,
) -> Result<Peer, Refused> {
    let mut process = 0;
    unsafe { GetNamedPipeClientProcessId(HANDLE(pipe.as_raw_handle()), &raw mut process) }
        .map_err(Refused::Client)?;
    Ok(identify(process, connected, admissions)?)
}

impl PipeListener {
    fn listen(name: String, definition: &str) -> Result<Self, ListenError> {
        let access = Descriptor::parse(definition).map_err(|source| ListenError::Describe {
            pipe: name.clone(),
            source,
        })?;
        let waiting = open(&name, &access, true)?;
        Ok(Self {
            name,
            access,
            admissions: Arc::new(Admissions::load(&places::record())?),
            waiting,
            identifying: JoinSet::new(),
        })
    }

    pub(super) fn service() -> Result<Self, ListenError> {
        Self::listen(
            SERVICE_PIPE.to_owned(),
            &format!("O:SYD:P(A;;GA;;;SY)(A;;{USE_PIPE:#x};;;AU)"),
        )
    }

    pub(super) fn helper(forge: &Account) -> Result<(String, Self), ListenError> {
        let mut unguessable = [0_u8; 16];
        getrandom::fill(&mut unguessable)?;
        let name = format!("{HELPER_PIPE}{}", hex::encode(unguessable));
        let server = Token::current()?.account()?;
        let listener = Self::listen(
            name.clone(),
            &format!("O:{server}D:P(A;;GA;;;{server})(A;;{USE_PIPE:#x};;;{forge})"),
        )?;
        Ok((name, listener))
    }

    fn connected(&mut self) -> Result<(), ListenError> {
        let connected = SystemTime::now();
        let admissions = Arc::clone(&self.admissions);
        let next = open(&self.name, &self.access, false)?;
        let pipe = std::mem::replace(&mut self.waiting, next);
        self.identifying.spawn_blocking(move || {
            let peer = client(&pipe, connected, &admissions);
            (pipe, peer)
        });
        Ok(())
    }
}

impl Listener for PipeListener {
    type Stream = NamedPipeServer;
    type Error = ListenError;

    async fn accept(&mut self) -> Result<(NamedPipeServer, Peer), ListenError> {
        loop {
            tokio::select! {
                Some(identified) = self.identifying.join_next() => {
                    let (pipe, peer) =
                        identified.expect("invariant: identifying a desktop connection does not panic");
                    match peer {
                        Ok(peer) => return Ok((pipe, peer)),
                        Err(error) => {
                            tracing::warn!(error = %diagnostics::chain(&error), "refuse a desktop connection");
                        }
                    }
                }
                arrived = self.waiting.connect(), if self.identifying.len() < IDENTIFYING => {
                    match arrived {
                        Ok(()) => self.connected()?,
                        Err(error) => {
                            tracing::debug!(%error, "a desktop connection left at once");
                            self.waiting = open(&self.name, &self.access, false)?;
                        }
                    }
                }
            }
        }
    }
}

async fn dial(name: &str) -> Result<NamedPipeClient, ConnectError> {
    let path = wide(name);
    let deadline = Instant::now() + BUSY_WAIT;
    let handle = loop {
        let opened = unsafe {
            CreateFileW(
                PCWSTR(path.as_ptr()),
                USE_PIPE,
                FILE_SHARE_MODE(0),
                None,
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                None,
            )
        }
        .map(|handle| unsafe { std::os::windows::io::FromRawHandle::from_raw_handle(handle.0) });
        match opened {
            Ok(handle) => {
                let handle: std::os::windows::io::OwnedHandle = handle;
                break handle;
            }
            Err(error)
                if error.code() == ERROR_PIPE_BUSY.to_hresult() && Instant::now() < deadline =>
            {
                sleep(BUSY_STEP).await;
            }
            Err(source) => {
                return Err(ConnectError::Open {
                    pipe: name.to_owned(),
                    source,
                });
            }
        }
    };
    unsafe { NamedPipeClient::from_raw_handle(handle.into_raw_handle()) }.map_err(|source| {
        ConnectError::Use {
            pipe: name.to_owned(),
            source,
        }
    })
}

#[derive(Debug)]
pub struct PipeConnector;

impl Connector for PipeConnector {
    type Stream = NamedPipeClient;
    type Error = ConnectError;

    async fn connect(&self) -> Result<NamedPipeClient, ConnectError> {
        let pipe = dial(SERVICE_PIPE).await?;
        let mut process = 0;
        unsafe { GetNamedPipeServerProcessId(HANDLE(pipe.as_raw_handle()), &raw mut process) }
            .map_err(|source| ConnectError::Server {
                pipe: SERVICE_PIPE.to_owned(),
                source,
            })?;
        if service::process()? != Some(process) {
            return Err(ConnectError::Impostor {
                pipe: SERVICE_PIPE.to_owned(),
                process,
            });
        }
        Ok(pipe)
    }

    async fn link(&self, endpoint: &Endpoint) -> Result<NamedPipeClient, ConnectError> {
        let Endpoint::Pipe(name) = endpoint else {
            return Err(ConnectError::Socket);
        };
        let pipe = dial(name).await?;
        let owner = access::owner(pipe.as_handle()).map_err(|source| ConnectError::Server {
            pipe: name.clone(),
            source,
        })?;
        if owner != SYSTEM && owner != Token::current()?.account()?.as_str() {
            return Err(ConnectError::Owner {
                pipe: name.clone(),
                owner,
            });
        }
        Ok(pipe)
    }
}
