use std::net::{Ipv4Addr, SocketAddr, TcpListener};
use std::path::{Path, PathBuf};

const PREFERRED: SocketAddr = loopback(47_900);
const FALLBACK: SocketAddr = loopback(27_900);
const RECORD_FILE: &str = "listening.json";

const fn loopback(port: u16) -> SocketAddr {
    SocketAddr::new(std::net::IpAddr::V4(Ipv4Addr::LOCALHOST), port)
}

#[derive(Debug, thiserror::Error)]
pub enum ForgeListenError {
    #[error("resolve Forge's configuration for {}", data.display())]
    Paths {
        data: PathBuf,
        #[source]
        source: Box<crate::RootError>,
    },
    #[error("read {}", path.display())]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("parse {}", path.display())]
    Parse {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
}

#[derive(Debug, thiserror::Error)]
#[error("listen on {listen}")]
pub struct BindError {
    pub listen: ForgeListen,
    #[source]
    pub source: std::io::Error,
}

#[derive(Debug, thiserror::Error)]
#[error("record Forge's address in {}", path.display())]
pub struct RecordError {
    path: PathBuf,
    #[source]
    source: std::io::Error,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ForgeListen {
    At(SocketAddr),
    FirstFree {
        first: SocketAddr,
        second: SocketAddr,
    },
}

impl ForgeListen {
    fn automatic(last: Option<SocketAddr>) -> Self {
        if last == Some(FALLBACK) {
            Self::FirstFree {
                first: FALLBACK,
                second: PREFERRED,
            }
        } else {
            Self::FirstFree {
                first: PREFERRED,
                second: FALLBACK,
            }
        }
    }

    #[must_use]
    pub const fn expected(self) -> SocketAddr {
        match self {
            Self::At(address) | Self::FirstFree { first: address, .. } => address,
        }
    }

    #[must_use]
    pub const fn unrecorded(self) -> SocketAddr {
        match self {
            Self::At(address) => address,
            Self::FirstFree { .. } => PREFERRED,
        }
    }

    pub fn bind(self) -> Result<TcpListener, BindError> {
        match self {
            Self::At(address) => TcpListener::bind(address),
            Self::FirstFree { first, second } => {
                TcpListener::bind(first).or_else(|_taken| TcpListener::bind(second))
            }
        }
        .and_then(|listener| {
            listener.set_nonblocking(true)?;
            Ok(listener)
        })
        .map_err(|source| BindError {
            listen: self,
            source,
        })
    }
}

impl std::fmt::Display for ForgeListen {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::At(address) => address.fmt(f),
            Self::FirstFree { first, second } => write!(f, "{first} or {second}"),
        }
    }
}

impl From<SocketAddr> for ForgeListen {
    fn from(address: SocketAddr) -> Self {
        Self::At(address)
    }
}

impl std::str::FromStr for ForgeListen {
    type Err = std::net::AddrParseError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        text.parse().map(Self::At)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Listening {
    pub pid: u32,
    pub address: SocketAddr,
}

impl Listening {
    pub fn record(self, data_dir: &Path) -> Result<(), RecordError> {
        let path = data_dir.join(RECORD_FILE);
        let text = serde_json::to_vec(&self).expect("invariant: an address encodes as JSON");
        std::fs::write(&path, text).map_err(|source| RecordError { path, source })
    }

    #[must_use]
    pub fn recorded(data_dir: &Path) -> Option<Self> {
        serde_json::from_slice(&std::fs::read(data_dir.join(RECORD_FILE)).ok()?).ok()
    }
}

pub fn forge_listen(data_dir: &Path) -> Result<ForgeListen, ForgeListenError> {
    #[derive(serde::Deserialize)]
    struct Config {
        listen: Option<SocketAddr>,
    }
    let paths = |source| ForgeListenError::Paths {
        data: data_dir.to_owned(),
        source: Box::new(source),
    };
    let path = crate::App::Forge
        .paths_for(data_dir)
        .map_err(paths)?
        .config_file("config.json")
        .map_err(|source| paths(source.into()))?;
    let listen = match std::fs::read(&path) {
        Ok(bytes) => {
            serde_json::from_slice::<Config>(&bytes)
                .map_err(|source| ForgeListenError::Parse {
                    path: path.clone(),
                    source,
                })?
                .listen
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(source) => return Err(ForgeListenError::Read { path, source }),
    };
    Ok(listen.map_or_else(
        || ForgeListen::automatic(Listening::recorded(data_dir).map(|last| last.address)),
        ForgeListen::At,
    ))
}

#[cfg(test)]
#[path = "../tests/listen/unit.rs"]
mod tests;
