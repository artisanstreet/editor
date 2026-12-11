use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};

const FORGE_DEFAULT_PORT: u16 = 47_900;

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

pub fn forge_listen(data_dir: &Path) -> Result<SocketAddr, ForgeListenError> {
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
    Ok(listen.unwrap_or_else(|| SocketAddr::new(Ipv4Addr::LOCALHOST.into(), FORGE_DEFAULT_PORT)))
}
