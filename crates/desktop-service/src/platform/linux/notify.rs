use std::os::{
    linux::net::SocketAddrExt as _,
    unix::net::{SocketAddr, UnixDatagram},
};

#[derive(Debug, thiserror::Error)]
#[error("notify systemd at {socket}")]
pub struct NotifyError {
    socket: String,
    #[source]
    source: std::io::Error,
}

pub(super) fn ready() -> Result<(), NotifyError> {
    let Ok(socket) = std::env::var("NOTIFY_SOCKET") else {
        tracing::debug!("the desktop service was not started by systemd");
        return Ok(());
    };
    let send = || {
        let address = match socket.strip_prefix('@') {
            Some(name) => SocketAddr::from_abstract_name(name)?,
            None => SocketAddr::from_pathname(&socket)?,
        };
        UnixDatagram::unbound()?.send_to_addr(b"READY=1", &address)
    };
    send().map(|_| ()).map_err(|source| NotifyError {
        socket: socket.clone(),
        source,
    })
}
