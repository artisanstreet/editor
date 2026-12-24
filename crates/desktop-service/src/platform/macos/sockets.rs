use super::{
    identity::{Caller, IdentityError, Standing},
    places,
    running::{Running, RunningError},
};
use crate::{
    broker::admission::{Admissions, Application, RecordError},
    ipc::{Account, Endpoint, Program},
    platform::{Connector, Listener, Peer},
};
use std::{
    ffi::OsStr,
    io,
    os::{
        fd::AsFd as _,
        unix::{ffi::OsStrExt as _, fs::PermissionsExt as _},
    },
    path::{Path, PathBuf},
    sync::Arc,
};
use tokio::{
    net::{UnixListener, UnixStream},
    task::JoinSet,
};

const MOST_CHECKS: usize = 16;

#[derive(Debug, thiserror::Error)]
pub enum SocketError {
    #[error("{step} at {path}")]
    File {
        step: &'static str,
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("read which Forge this service was installed with")]
    Installed(#[from] RecordError),
    #[error("accept a desktop connection")]
    Accept(#[source] io::Error),
    #[error("connect to {path}")]
    Connect {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("identify the program behind {path}")]
    Identify {
        path: PathBuf,
        #[source]
        source: IdentityError,
    },
    #[error("{path} is served by account {account}, not by the desktop service")]
    Impostor { path: PathBuf, account: Account },
    #[error("macOS does not connect desktop helpers through the pipe {0}")]
    Pipe(String),
}

fn failed(step: &'static str, path: &Path) -> impl FnOnce(io::Error) -> SocketError {
    let path = path.to_owned();
    move |source| SocketError::File { step, path, source }
}

pub(super) fn prepare_runtime() -> Result<(), SocketError> {
    let folder = places::runtime();
    std::fs::create_dir_all(&folder).map_err(failed("create the service folder", &folder))?;
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o755))
        .map_err(failed("open the service folder", &folder))
}

pub(super) fn clear(path: &Path) -> Result<(), SocketError> {
    match std::fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => {
            Err(failed("remove the previous socket", path)(error))
        }
        Ok(()) | Err(_) => Ok(()),
    }
}

pub(super) fn open_to_everyone(path: &Path) -> Result<(), SocketError> {
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o666))
        .map_err(failed("open the socket", path))
}

#[derive(Debug)]
struct Folder(PathBuf);

impl Folder {
    fn unguessable() -> Result<Self, SocketError> {
        let mut template = b"/tmp/artisan-desktop.XXXXXXXX\0".to_vec();
        let made = unsafe { libc::mkdtemp(template.as_mut_ptr().cast()) };
        let path = PathBuf::from(OsStr::from_bytes(&template[..template.len() - 1]));
        if made.is_null() {
            return Err(failed("create a private folder", &path)(
                io::Error::last_os_error(),
            ));
        }
        let folder = Self(path);
        std::fs::set_permissions(&folder.0, std::fs::Permissions::from_mode(0o711))
            .map_err(failed("let Forge into the private folder", &folder.0))?;
        Ok(folder)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        if let Err(error) = std::fs::remove_dir_all(&self.0) {
            tracing::warn!(path = %self.0.display(), %error, "remove a desktop connection folder");
        }
    }
}

#[derive(Debug)]
enum Admission {
    KnownForge(Admissions),
    AnyoneWithATicket,
}

#[derive(Debug, thiserror::Error)]
enum IdentifyError {
    #[error("identify the caller")]
    Caller(#[from] IdentityError),
    #[error("find out which program is calling")]
    Running(#[from] RunningError),
}

fn identify(stream: &UnixStream, admission: &Admission) -> Result<Peer, IdentifyError> {
    let caller = Caller::of(stream.as_fd())?;
    let program = match (caller.standing()?, admission) {
        (Standing::Helper, _) => Program::Helper,
        (Standing::Administrator, _) => Program::Administrator,
        (Standing::Stranger, Admission::AnyoneWithATicket) => Program::Forge,
        (Standing::Stranger, Admission::KnownForge(admissions)) => {
            let running = Running::of(caller)?;
            match admissions.admit(Application::Forge, &running.digest, &running.folder) {
                Ok(ground) => {
                    tracing::debug!(process = caller.process(), ?ground, "recognize Forge");
                    Program::Forge
                }
                Err(error) => {
                    tracing::warn!(process = caller.process(), folder = %running.folder.display(), error = %diagnostics::chain(&error), "a program is not a Forge this Mac trusts");
                    Program::UnrecognizedForge
                }
            }
        }
    };
    Ok(Peer {
        process: caller.process(),
        account: caller.account(),
        session: Some(caller.session()),
        program,
    })
}

#[derive(Debug)]
pub struct MacListener {
    socket: UnixListener,
    admission: Arc<Admission>,
    checks: JoinSet<(UnixStream, Result<Peer, IdentifyError>)>,
    _folder: Option<Folder>,
}

impl MacListener {
    pub(super) fn service() -> Result<Self, SocketError> {
        let admission = Admission::KnownForge(Admissions::load(&places::programs())?);
        prepare_runtime()?;
        let path = places::service_socket();
        clear(&path)?;
        let socket = UnixListener::bind(&path).map_err(failed("listen", &path))?;
        open_to_everyone(&path)?;
        Ok(Self {
            socket,
            admission: Arc::new(admission),
            checks: JoinSet::new(),
            _folder: None,
        })
    }

    pub(super) fn helper() -> Result<(Endpoint, Self), SocketError> {
        let folder = Folder::unguessable()?;
        let path = folder.0.join("forge.sock");
        let socket = UnixListener::bind(&path).map_err(failed("listen", &path))?;
        open_to_everyone(&path)?;
        Ok((
            Endpoint::Socket(path),
            Self {
                socket,
                admission: Arc::new(Admission::AnyoneWithATicket),
                checks: JoinSet::new(),
                _folder: Some(folder),
            },
        ))
    }
}

impl Listener for MacListener {
    type Stream = UnixStream;
    type Error = SocketError;

    async fn accept(&mut self) -> Result<(UnixStream, Peer), SocketError> {
        loop {
            tokio::select! {
                Some(checked) = self.checks.join_next() => {
                    let (stream, peer) = checked
                        .expect("invariant: checking a desktop peer neither panics nor is cancelled");
                    match peer {
                        Ok(peer) => return Ok((stream, peer)),
                        Err(IdentifyError::Caller(IdentityError::Token(error)))
                            if error.kind() == io::ErrorKind::NotConnected =>
                        {
                            tracing::debug!("a desktop connection closed before it was identified");
                        }
                        Err(error) => {
                            tracing::warn!(error = %diagnostics::chain(&error), "refuse a desktop connection");
                        }
                    }
                }
                accepted = self.socket.accept(), if self.checks.len() < MOST_CHECKS => {
                    let (stream, _) = accepted.map_err(SocketError::Accept)?;
                    let admission = Arc::clone(&self.admission);
                    self.checks.spawn_blocking(move || {
                        let peer = identify(&stream, &admission);
                        (stream, peer)
                    });
                }
            }
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct MacConnector;

async fn connect(path: &Path) -> Result<UnixStream, SocketError> {
    UnixStream::connect(path)
        .await
        .map_err(|source| SocketError::Connect {
            path: path.to_owned(),
            source,
        })
}

impl Connector for MacConnector {
    type Stream = UnixStream;
    type Error = SocketError;

    async fn connect(&self) -> Result<UnixStream, SocketError> {
        let path = places::service_socket();
        let stream = connect(&path).await?;
        let server = Caller::of(stream.as_fd()).map_err(|source| SocketError::Identify {
            path: path.clone(),
            source,
        })?;
        if server.user() == 0 {
            Ok(stream)
        } else {
            Err(SocketError::Impostor {
                path,
                account: server.account(),
            })
        }
    }

    async fn link(&self, endpoint: &Endpoint) -> Result<UnixStream, SocketError> {
        match endpoint {
            Endpoint::Socket(path) => connect(path).await,
            Endpoint::Pipe(name) => Err(SocketError::Pipe(name.clone())),
        }
    }
}
