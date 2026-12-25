use std::io::{ErrorKind, Read as _, Write as _};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

#[cfg(not(unix))]
pub(crate) const DEADLINE: Duration = Duration::from_secs(5);
const KNOCK: &[u8] = b"GET /health HTTP/1.0\r\n\r\n";

#[derive(Debug, thiserror::Error)]
pub(crate) enum Unhealthy {
    #[error("connect to Forge on {address}")]
    Unreachable {
        address: SocketAddr,
        #[source]
        source: std::io::Error,
    },
    #[error("set how long to wait for Forge on {address}")]
    Deadline {
        address: SocketAddr,
        #[source]
        source: std::io::Error,
    },
    #[error("Forge accepted a connection on {address} but didn't react within {}", crate::ui::count(within.as_secs(), "second", "seconds"))]
    Silent {
        address: SocketAddr,
        within: Duration,
    },
}

pub(crate) fn check(address: SocketAddr, within: Duration) -> Result<(), Unhealthy> {
    let address = if address.ip().is_unspecified() {
        SocketAddr::from(([127, 0, 0, 1], address.port()))
    } else {
        address
    };
    let mut connection = TcpStream::connect_timeout(&address, within)
        .map_err(|source| Unhealthy::Unreachable { address, source })?;
    connection
        .set_read_timeout(Some(within))
        .and_then(|()| connection.set_write_timeout(Some(within)))
        .map_err(|source| Unhealthy::Deadline { address, source })?;
    let reacted = connection
        .write_all(KNOCK)
        .and_then(|()| connection.read(&mut [0; 1]));
    match reacted {
        Err(error) if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
            Err(Unhealthy::Silent { address, within })
        }
        Ok(_) | Err(_) => Ok(()),
    }
}

#[cfg(test)]
#[path = "../tests/health.rs"]
mod tests;
