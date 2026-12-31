use super::{
    INSTALLED, PROGRAMS, SERVICE_SOCKET,
    peer::{Admission, IdentifyError, identify},
};
use crate::{
    broker::admission::{Admissions, RecordError},
    ipc::Endpoint,
    platform::Peer,
};
use std::{
    os::unix::fs::PermissionsExt as _,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use tokio::{
    net::{UnixListener, UnixStream},
    task::JoinSet,
};

const MOST_CHECKS: usize = 16;

#[derive(Debug, thiserror::Error)]
pub enum ListenError {
    #[error("read which Forge this service was installed with")]
    Installed(#[from] RecordError),
    #[error("remove the earlier desktop socket at {path}")]
    Clear {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("listen at {path}")]
    Bind {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("let other accounts reach {path}")]
    Open {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("accept a desktop connection at {path}")]
    Accept {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

#[derive(Debug)]
pub struct Listener {
    path: PathBuf,
    socket: UnixListener,
    admission: Arc<Admission>,
    checks: JoinSet<(UnixStream, Result<Peer, IdentifyError>)>,
}

pub(super) fn clear(path: &Path) -> Result<(), std::io::Error> {
    match std::fs::remove_file(path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
        Ok(()) | Err(_) => Ok(()),
    }
}

impl Listener {
    pub(super) fn service() -> Result<Self, ListenError> {
        let admission = Admission::KnownForge {
            admissions: Box::new(Admissions::load(&Path::new(PROGRAMS).join(INSTALLED))?),
            fingerprints: Mutex::default(),
        };
        Self::bind(Path::new(SERVICE_SOCKET), admission)
    }

    pub(super) fn helper(path: &Path) -> Result<Self, ListenError> {
        Self::bind(path, Admission::AnyoneWithATicket)
    }

    fn bind(path: &Path, admission: Admission) -> Result<Self, ListenError> {
        let path = path.to_owned();
        clear(&path).map_err(|source| ListenError::Clear {
            path: path.clone(),
            source,
        })?;
        let socket = UnixListener::bind(&path).map_err(|source| ListenError::Bind {
            path: path.clone(),
            source,
        })?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o666)).map_err(
            |source| ListenError::Open {
                path: path.clone(),
                source,
            },
        )?;
        Ok(Self {
            path,
            socket,
            admission: Arc::new(admission),
            checks: JoinSet::new(),
        })
    }
}

impl crate::platform::Listener for Listener {
    type Stream = UnixStream;
    type Error = ListenError;

    async fn accept(&mut self) -> Result<(UnixStream, Peer), ListenError> {
        loop {
            tokio::select! {
                Some(checked) = self.checks.join_next() => {
                    let (stream, peer) = checked
                        .expect("invariant: checking a desktop peer neither panics nor is cancelled");
                    match peer {
                        Ok(peer) => return Ok((stream, peer)),
                        Err(error) => {
                            tracing::warn!(error = %diagnostics::chain(&error), "refuse a desktop connection");
                        }
                    }
                }
                accepted = self.socket.accept(), if self.checks.len() < MOST_CHECKS => {
                    let (stream, _) = accepted.map_err(|source| ListenError::Accept {
                        path: self.path.clone(),
                        source,
                    })?;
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

#[derive(Debug, thiserror::Error)]
pub enum ConnectError {
    #[error("connect to {path}")]
    Connect {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("{name} is a Windows pipe, which this computer does not have")]
    Pipe { name: String },
}

#[derive(Clone, Copy, Debug)]
pub struct Connector;

async fn connect(path: &Path) -> Result<UnixStream, ConnectError> {
    UnixStream::connect(path)
        .await
        .map_err(|source| ConnectError::Connect {
            path: path.to_owned(),
            source,
        })
}

impl crate::platform::Connector for Connector {
    type Stream = UnixStream;
    type Error = ConnectError;

    async fn connect(&self) -> Result<UnixStream, ConnectError> {
        connect(Path::new(SERVICE_SOCKET)).await
    }

    async fn link(&self, endpoint: &Endpoint) -> Result<UnixStream, ConnectError> {
        match endpoint {
            Endpoint::Socket(path) => connect(path).await,
            Endpoint::Pipe(name) => Err(ConnectError::Pipe { name: name.clone() }),
        }
    }
}
