use pulseaudio::Client;
use std::ffi::OsStr;
use std::io::ErrorKind;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum ConnectError {
    #[error("PulseAudio is not running")]
    NotRunning,
    #[error("couldn't connect to PulseAudio at {}", socket.display())]
    Socket {
        socket: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("PulseAudio refused the connection")]
    Refused(#[source] pulseaudio::ClientError),
    #[error("PulseAudio refused the connection (no auth cookie found)")]
    NoCookie(#[source] pulseaudio::ClientError),
    #[error(
        "PulseAudio refused the connection without the auth cookie at {} ({refused})",
        cookie.display()
    )]
    UnreadableCookie {
        cookie: PathBuf,
        #[source]
        source: std::io::Error,
        refused: pulseaudio::ClientError,
    },
}

enum Cookie {
    Read(Vec<u8>),
    Missing,
    Unreadable(PathBuf, std::io::Error),
}

fn read_cookie(
    explicit: Option<PathBuf>,
    config_home: Option<PathBuf>,
    home: Option<PathBuf>,
) -> Cookie {
    let configured = config_home
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join("pulse/cookie"));
    let standard = home.as_ref().map(|dir| dir.join(".config/pulse/cookie"));
    let legacy = home.map(|dir| dir.join(".pulse-cookie"));
    for path in [explicit, configured, standard, legacy]
        .into_iter()
        .flatten()
    {
        match std::fs::read(&path) {
            Ok(bytes) => return Cookie::Read(bytes),
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Cookie::Unreadable(path, error),
        }
    }
    Cookie::Missing
}

pub fn connect() -> Result<Client, ConnectError> {
    let connection = open_socket(
        std::env::var_os("PULSE_SERVER").as_deref(),
        std::env::var_os("PULSE_RUNTIME_PATH").map(PathBuf::from),
        std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from),
        [
            PathBuf::from(format!(
                "/run/user/{}/pulse/native",
                rustix::process::geteuid().as_raw()
            )),
            PathBuf::from("/mnt/wslg/PulseServer"),
        ],
    )?;
    let cookie = read_cookie(
        std::env::var_os("PULSE_COOKIE").map(PathBuf::from),
        std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from),
        std::env::home_dir(),
    );
    match cookie {
        Cookie::Read(bytes) => Client::new_unix(c"Artisan Editor", connection, Some(bytes))
            .map_err(ConnectError::Refused),
        Cookie::Missing => Client::new_unix(c"Artisan Editor", connection, None::<Vec<u8>>)
            .map_err(ConnectError::NoCookie),
        Cookie::Unreadable(cookie, source) => {
            Client::new_unix(c"Artisan Editor", connection, None::<Vec<u8>>).map_err(|refused| {
                ConnectError::UnreadableCookie {
                    cookie,
                    source,
                    refused,
                }
            })
        }
    }
}

fn open_socket(
    server: Option<&OsStr>,
    runtime: Option<PathBuf>,
    session: Option<PathBuf>,
    fallbacks: impl IntoIterator<Item = PathBuf>,
) -> Result<UnixStream, ConnectError> {
    let configured = server.and_then(|server| {
        let bytes = server.as_bytes();
        let path = bytes.strip_prefix(b"unix:").unwrap_or(bytes);
        path.starts_with(b"/")
            .then(|| PathBuf::from(OsStr::from_bytes(path)))
    });
    let native = runtime.as_ref().map(|dir| dir.join("native"));
    let legacy = runtime.map(|dir| dir.join("pulse/native"));
    let desktop = session.map(|dir| dir.join("pulse/native"));
    for socket in [configured, native, legacy, desktop]
        .into_iter()
        .flatten()
        .chain(fallbacks)
    {
        match UnixStream::connect(&socket) {
            Ok(connection) => return Ok(connection),
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(source) => return Err(ConnectError::Socket { socket, source }),
        }
    }
    Err(ConnectError::NotRunning)
}

#[cfg(test)]
#[path = "../tests/pulse.rs"]
mod tests;
