use super::{environment, login::Entry};
use crate::ipc::SessionId;
use rustix::{
    io::Errno,
    net::{AddressFamily, SocketAddrUnix, SocketFlags, SocketType, connect, socket_with},
    process::Uid,
    thread::set_thread_res_uid,
};
use std::{
    os::unix::net::UnixStream,
    path::PathBuf,
    time::{Duration, Instant},
};
use zbus::address::transport::{Transport, UnixSocket};

const PROGRAMS: [&str; 17] = [
    "gtklock",
    "hyprlock",
    "i3lock",
    "i3lock-color",
    "kscreenlocker_greet",
    "mate-screensaver-dialog",
    "physlock",
    "slock",
    "swaylock",
    "swaylock-effects",
    "vlock",
    "waylock",
    "xfce4-screensaver-dialog",
    "xlock",
    "xscreensaver-auth",
    "xsecurelock",
    "xtrlock",
];
const SCREENSAVERS: [(&str, &str); 4] = [
    ("org.xfce.ScreenSaver", "/org/xfce/ScreenSaver"),
    ("org.mate.ScreenSaver", "/org/mate/ScreenSaver"),
    ("org.cinnamon.ScreenSaver", "/org/cinnamon/ScreenSaver"),
    ("org.gnome.ScreenSaver", "/org/gnome/ScreenSaver"),
];
const ANSWER: Duration = Duration::from_secs(1);
const CONNECT_AGAIN: Duration = Duration::from_secs(5);

#[derive(Debug, thiserror::Error)]
pub(super) enum ScreensaverError {
    #[error("list the programs of account {user}")]
    Programs {
        user: u32,
        #[source]
        source: std::io::Error,
    },
    #[error("understand the message bus address of account {user}")]
    Address {
        user: u32,
        #[source]
        source: Box<zbus::Error>,
    },
    #[error("the message bus of account {user} has no socket file")]
    NoSocketFile { user: u32 },
    #[error("connect to the message bus of account {user} at {path}")]
    Connect {
        user: u32,
        path: PathBuf,
        #[source]
        source: Errno,
    },
    #[error("greet the message bus of account {user}")]
    Greet {
        user: u32,
        #[source]
        source: Box<zbus::Error>,
    },
    #[error("the message bus of account {user} did not answer in time")]
    Silent { user: u32 },
    #[error("ask the message bus of account {user} for {question}")]
    Ask {
        user: u32,
        question: &'static str,
        #[source]
        source: Box<zbus::Error>,
    },
}

fn unwrapped(program: &str) -> &str {
    let program = program.strip_suffix(" (deleted)").unwrap_or(program);
    program
        .strip_prefix('.')
        .and_then(|hidden| hidden.trim_end_matches('_').strip_suffix("-wrapped"))
        .unwrap_or(program)
}

pub(super) fn locks(program: &str) -> bool {
    PROGRAMS.contains(&unwrapped(program))
}

fn socket_file(address: &str, user: u32) -> Result<PathBuf, ScreensaverError> {
    let address: zbus::Address = address
        .parse()
        .map_err(|source| ScreensaverError::Address {
            user,
            source: Box::new(source),
        })?;
    if let Transport::Unix(unix) = address.transport()
        && let UnixSocket::File(path) = unix.path()
    {
        Ok(path.clone())
    } else {
        Err(ScreensaverError::NoSocketFile { user })
    }
}

fn dial_as(user: u32, path: &std::path::Path) -> Result<UnixStream, Errno> {
    set_thread_res_uid(None, Uid::from_raw(user), None)?;
    let socket = socket_with(
        AddressFamily::UNIX,
        SocketType::STREAM,
        SocketFlags::CLOEXEC | SocketFlags::NONBLOCK,
        None,
    )?;
    connect(&socket, &SocketAddrUnix::new(path)?)?;
    Ok(UnixStream::from(socket))
}

fn dial(user: u32, path: PathBuf) -> Result<UnixStream, ScreensaverError> {
    std::thread::scope(|scope| scope.spawn(|| dial_as(user, &path)).join())
        .expect("invariant: connecting to a socket never panics")
        .map_err(|source| ScreensaverError::Connect { user, path, source })
}

async fn open(session: &SessionId, entry: Entry) -> Result<zbus::Connection, ScreensaverError> {
    let user = entry.user;
    let processes =
        environment::processes().map_err(|source| ScreensaverError::Programs { user, source })?;
    let around = environment::surroundings(processes, user, session, entry.graphics);
    let path = match around.variables.get("DBUS_SESSION_BUS_ADDRESS") {
        Some(address) => socket_file(address, user)?,
        None => PathBuf::from(format!("/run/user/{user}/bus")),
    };
    let greeting = zbus::connection::Builder::async_io_unix_stream(dial(user, path)?)
        .user_id(user)
        .method_timeout(ANSWER)
        .build();
    tokio::time::timeout(ANSWER, greeting)
        .await
        .map_err(|_elapsed| ScreensaverError::Silent { user })?
        .map_err(|source| ScreensaverError::Greet {
            user,
            source: Box::new(source),
        })
}

async fn covers(bus: &zbus::Connection, user: u32) -> Result<bool, ScreensaverError> {
    let ask = |question| {
        move |source| ScreensaverError::Ask {
            user,
            question,
            source: Box::new(source),
        }
    };
    let names: Vec<String> = bus
        .call_method(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            Some("org.freedesktop.DBus"),
            "ListNames",
            &(),
        )
        .await
        .and_then(|reply| reply.body().deserialize())
        .map_err(ask("its names"))?;
    for (name, object) in SCREENSAVERS {
        if !names.iter().any(|known| known == name) {
            continue;
        }
        let active: bool = bus
            .call_method(Some(name), object, Some(name), "GetActive", &())
            .await
            .and_then(|reply| reply.body().deserialize())
            .map_err(ask(name))?;
        if active {
            return Ok(true);
        }
    }
    Ok(false)
}

#[derive(Debug)]
enum Bus {
    Closed { since: Option<Instant> },
    Open(zbus::Connection),
}

#[derive(Debug)]
pub(super) struct Screensaver {
    session: SessionId,
    entry: Entry,
    bus: Bus,
    covering: bool,
}

impl Screensaver {
    pub(super) fn new(session: SessionId, entry: Entry) -> Self {
        Self {
            session,
            entry,
            bus: Bus::Closed { since: None },
            covering: false,
        }
    }

    pub(super) fn watches(&self, session: &SessionId) -> bool {
        self.session == *session
    }

    async fn ask(&mut self) -> Result<bool, ScreensaverError> {
        let bus = match &self.bus {
            Bus::Open(bus) => bus.clone(),
            Bus::Closed { since: Some(since) } if since.elapsed() < CONNECT_AGAIN => {
                return Ok(self.covering);
            }
            Bus::Closed { .. } => {
                let bus = open(&self.session, self.entry).await?;
                self.bus = Bus::Open(bus.clone());
                bus
            }
        };
        covers(&bus, self.entry.user).await
    }

    pub(super) async fn covering(&mut self) -> bool {
        match self.ask().await {
            Ok(covering) => self.covering = covering,
            Err(error) => {
                tracing::info!(session = %self.session, error = %diagnostics::chain(&error), "ask for the screensaver of a session");
                self.bus = Bus::Closed {
                    since: Some(Instant::now()),
                };
            }
        }
        self.covering
    }
}

#[cfg(test)]
#[path = "../../../tests/platform/linux/lockers.rs"]
mod tests;
