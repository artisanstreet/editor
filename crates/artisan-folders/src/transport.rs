#[cfg(windows)]
use crate::names;
use crate::{Failure, Folder, FolderId, Reply, Request, wire};
#[cfg(windows)]
use std::{
    ffi::OsString,
    io::BufReader,
    os::windows::process::CommandExt,
    process::{Child, Command, Stdio},
};
use std::{
    io,
    sync::mpsc::{self, Receiver, SyncSender},
    thread,
    time::Duration,
};

#[derive(Debug, thiserror::Error)]
pub enum ConnectError {
    #[cfg(windows)]
    #[error("start folder transport {program:?}")]
    Start {
        program: OsString,
        #[source]
        source: io::Error,
    },
    #[error("start folder transport worker")]
    Worker(#[source] io::Error),
}

#[derive(Debug, thiserror::Error)]
pub enum ExchangeError {
    #[error("send folder request {request:?}")]
    Send {
        request: Request,
        #[source]
        source: wire::SendError,
    },
    #[error("read reply for {request:?}")]
    Receive {
        request: Request,
        #[source]
        source: wire::ReadError,
    },
    #[error("connection closed during {0:?}")]
    Closed(Request),
    #[cfg(windows)]
    #[error("Windows requested an unprojected folder {0:?}")]
    Unknown(FolderId),
    #[cfg(windows)]
    #[error("folder {0:?} already has a different path")]
    Conflict(FolderId),
    #[error("queue folder request {0:?}")]
    Busy(Request),
    #[error("wait for {request:?}")]
    Wait {
        request: Request,
        #[source]
        source: mpsc::RecvTimeoutError,
    },
    #[error("unexpected response to {0:?}")]
    Unexpected(Request),
    #[error("Forge declined {request:?}")]
    Failed {
        request: Request,
        #[source]
        source: Failure,
    },
    #[cfg(windows)]
    #[error("project folder names under {folder:?}")]
    Names {
        folder: FolderId,
        #[source]
        source: names::ProjectError,
    },
}

struct Job {
    request: Request,
    reply: SyncSender<Result<Reply, ExchangeError>>,
}

#[derive(Debug)]
pub(crate) struct Client {
    jobs: SyncSender<Job>,
}

fn process(mut input: impl io::BufRead, mut output: impl io::Write, jobs: Receiver<Job>) {
    for Job { request, reply } in jobs {
        let result = wire::send(&mut output, &request)
            .map_err(|source| ExchangeError::Send { request, source })
            .and_then(|()| {
                wire::receive(&mut input)
                    .map_err(|source| ExchangeError::Receive { request, source })
            })
            .and_then(|response| response.ok_or(ExchangeError::Closed(request)));
        let disconnected = result.is_err();
        if reply.send(result).is_err() || disconnected {
            break;
        }
    }
}

impl Client {
    #[cfg(windows)]
    pub(crate) fn connect(transport: &[OsString]) -> Result<(Self, Child), ConnectError> {
        let (program, arguments) = transport
            .split_first()
            .expect("invariant: the CLI requires a transport");
        let mut child = Command::new(program)
            .args(arguments)
            .creation_flags(0x0800_0000)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|source| ConnectError::Start {
                program: program.clone(),
                source,
            })?;
        let input = BufReader::new(
            child
                .stdout
                .take()
                .expect("invariant: transport stdout is piped"),
        );
        let output = child
            .stdin
            .take()
            .expect("invariant: transport stdin is piped");
        let client = Self::from_streams(input, output)?;
        Ok((client, child))
    }

    pub(crate) fn from_streams(
        input: impl io::BufRead + Send + 'static,
        output: impl io::Write + Send + 'static,
    ) -> Result<Self, ConnectError> {
        let (jobs, receiver) = mpsc::sync_channel(32);
        thread::Builder::new()
            .name("folder-transport".into())
            .spawn(move || process(input, output, receiver))
            .map_err(ConnectError::Worker)?;
        Ok(Self { jobs })
    }

    fn exchange(&self, request: Request) -> Result<Reply, ExchangeError> {
        let (reply, response) = mpsc::sync_channel(1);
        match self.jobs.try_send(Job { request, reply }) {
            Ok(()) => {}
            Err(mpsc::TrySendError::Disconnected(_)) => return Err(ExchangeError::Closed(request)),
            Err(mpsc::TrySendError::Full(_)) => return Err(ExchangeError::Busy(request)),
        }
        let result = response
            .recv_timeout(Duration::from_secs(12))
            .map_err(|source| ExchangeError::Wait { request, source })??;
        match result {
            Reply::Failed { error } => Err(ExchangeError::Failed {
                request,
                source: error,
            }),
            Reply::Listing { .. } | Reply::Selected { .. } => Ok(result),
        }
    }

    pub(crate) fn list(&self, folder: FolderId) -> Result<Vec<Folder>, ExchangeError> {
        let request = Request::List { folder };
        match self.exchange(request)? {
            Reply::Listing { folders } => {
                #[cfg(windows)]
                let folders = names::windows(folders)
                    .map_err(|source| ExchangeError::Names { folder, source })?;
                Ok(folders)
            }
            Reply::Selected { .. } => Err(ExchangeError::Unexpected(request)),
            Reply::Failed { .. } => {
                unreachable!("failed replies are exchange errors for {request:?}")
            }
        }
    }

    pub(crate) fn resolve(&self, folder: FolderId) -> Result<String, ExchangeError> {
        let request = Request::Resolve { folder };
        match self.exchange(request)? {
            Reply::Selected { path } => Ok(path),
            Reply::Listing { .. } => Err(ExchangeError::Unexpected(request)),
            Reply::Failed { .. } => {
                unreachable!("failed replies are exchange errors for {request:?}")
            }
        }
    }
}
