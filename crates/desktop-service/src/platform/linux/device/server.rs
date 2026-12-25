use super::{
    Answer, Ask, DeviceRefusal, Gesture, Seen,
    input::{InputError, Pressed, devices},
    scanout::{Scanout, ScanoutError},
    touch::{touches, touches_beyond},
    wire::{self, ReceiveWireError, SendWireError},
};
use crate::{
    ipc::SessionId,
    platform::linux::login::{self, LoginError},
};
use rustix::{
    event::{PollFd, PollFlags, poll},
    net::{
        AddressFamily, SocketAddrUnix, SocketFlags, SocketType, accept_with, bind, listen,
        socket_with, sockopt::socket_peercred,
    },
};
use std::{
    os::{
        fd::{AsFd as _, OwnedFd},
        unix::fs::{PermissionsExt as _, chown},
    },
    path::{Path, PathBuf},
    time::Duration,
};

const PATIENCE: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::platform::linux) enum Offer {
    Everything,
    Touches,
}

#[derive(Debug, thiserror::Error)]
pub enum ServeError {
    #[error("prepare virtual input devices")]
    Input(#[from] InputError),
    #[error("listen for device requests at {path}")]
    Listen {
        path: PathBuf,
        #[source]
        source: rustix::io::Errno,
    },
    #[error("give user {user} the device channel at {path}")]
    Give {
        path: PathBuf,
        user: u32,
        #[source]
        source: std::io::Error,
    },
    #[error("follow helper {process}")]
    Follow {
        process: u32,
        #[source]
        source: rustix::io::Errno,
    },
}

#[derive(Debug, thiserror::Error)]
enum RequestError {
    #[error("read which session is on the screen")]
    Showing(#[from] LoginError),
    #[error("session {session} is no longer on the screen")]
    Left { session: SessionId },
    #[error("session {session} only follows whether someone is at the computer")]
    NotOffered { session: SessionId },
    #[error("read the screen")]
    Scanout(#[from] ScanoutError),
    #[error("send input")]
    Input(#[from] InputError),
}

impl RequestError {
    const fn refusal(&self) -> DeviceRefusal {
        match self {
            Self::Left { .. } => DeviceRefusal::AnotherSession,
            Self::NotOffered { .. } => DeviceRefusal::NotOffered,
            Self::Scanout(error) => error.refusal(),
            Self::Showing(_) | Self::Input(_) => DeviceRefusal::Failed,
        }
    }
}

#[derive(Debug, thiserror::Error)]
enum ConversationError {
    #[error("receive a device request")]
    Receive(#[from] ReceiveWireError),
    #[error("answer a device request")]
    Send(#[from] SendWireError),
}

struct Conversation {
    offer: Offer,
    session: SessionId,
    scanout: Scanout,
    pressed: Pressed,
}

impl Conversation {
    fn guard(&self) -> Result<(), RequestError> {
        if login::showing()? == self.session {
            Ok(())
        } else {
            Err(RequestError::Left {
                session: self.session.clone(),
            })
        }
    }

    fn answer(&mut self, ask: Ask) -> Result<(Answer, Vec<OwnedFd>), RequestError> {
        self.guard()?;
        let answer = match ask {
            Ask::Touches { beyond } => {
                let touches = beyond.map_or_else(touches, |known| touches_beyond(known, PATIENCE));
                (Answer::Touches(touches), Vec::new())
            }
            Ask::Look | Ask::Frame { .. } | Ask::Act(_) | Ask::Wake
                if self.offer == Offer::Touches =>
            {
                return Err(RequestError::NotOffered {
                    session: self.session.clone(),
                });
            }
            Ask::Look => {
                let (outputs, cursor, memory) = self.scanout.look()?;
                let caps_lock = devices().caps_lock()?;
                let seen = Seen {
                    outputs,
                    cursor,
                    touches: touches(),
                    caps_lock,
                };
                (Answer::Seen(seen), memory)
            }
            Ask::Frame { connector } => {
                let pictured = self.scanout.frame(&connector)?;
                (Answer::Frame(pictured.value), pictured.memory)
            }
            Ask::Act(gestures) => {
                self.act(gestures)?;
                (Answer::Done, Vec::new())
            }
            Ask::Wake => {
                devices().wake()?;
                (Answer::Done, Vec::new())
            }
        };
        self.guard()?;
        Ok(answer)
    }

    fn act(&mut self, gestures: Vec<Gesture>) -> Result<(), RequestError> {
        let mut devices = devices();
        for gesture in gestures {
            self.pressed.note(gesture);
            devices.act(gesture)?;
        }
        Ok(())
    }

    fn serve(&mut self, socket: &OwnedFd) -> Result<(), ConversationError> {
        loop {
            let (ask, _) = match wire::receive::<Ask>(socket.as_fd()) {
                Ok(received) => received,
                Err(ReceiveWireError::Closed) => return Ok(()),
                Err(error) => return Err(error.into()),
            };
            let (answer, memory) = match self.answer(ask) {
                Ok(answered) => answered,
                Err(error) => {
                    tracing::debug!(session = %self.session, error = %diagnostics::chain(&error), "refuse a device request");
                    (Answer::Refused(error.refusal()), Vec::new())
                }
            };
            match wire::send(socket.as_fd(), &answer, &memory) {
                Ok(()) => {}
                Err(SendWireError::Send(rustix::io::Errno::PIPE)) => return Ok(()),
                Err(error) => return Err(error.into()),
            }
        }
    }
}

impl Drop for Conversation {
    fn drop(&mut self) {
        if self.offer == Offer::Touches {
            return;
        }
        let mut devices = devices();
        for gesture in std::mem::take(&mut self.pressed).release() {
            if let Err(error) = devices.act(gesture) {
                tracing::warn!(session = %self.session, error = %diagnostics::chain(&error), "release remote input");
            }
        }
    }
}

fn converse(socket: &OwnedFd, session: SessionId, offer: Offer) {
    let mut conversation = Conversation {
        offer,
        session,
        scanout: Scanout::default(),
        pressed: Pressed::default(),
    };
    if let Err(error) = conversation.serve(socket) {
        tracing::warn!(session = %conversation.session, error = %diagnostics::chain(&error), "end a device channel");
    }
}

fn admit(
    listener: &OwnedFd,
    life: &OwnedFd,
    process: u32,
    session: &SessionId,
    offer: Offer,
) -> Result<(), rustix::io::Errno> {
    loop {
        let mut waiting = [
            PollFd::new(listener, PollFlags::IN),
            PollFd::new(life, PollFlags::IN),
        ];
        match poll(&mut waiting, None) {
            Ok(_) => {}
            Err(rustix::io::Errno::INTR) => continue,
            Err(error) => return Err(error),
        }
        let [arrived, ended] = waiting.map(|waiting| !waiting.revents().is_empty());
        if ended {
            return Ok(());
        }
        if !arrived {
            continue;
        }
        let socket = accept_with(listener, SocketFlags::CLOEXEC)?;
        let peer = socket_peercred(&socket)?.pid.as_raw_nonzero().get();
        if u32::try_from(peer) != Ok(process) {
            tracing::warn!(
                peer,
                process,
                "refuse devices to a program that is not the helper"
            );
            continue;
        }
        let session = session.clone();
        std::thread::spawn(move || converse(&socket, session, offer));
    }
}

pub(in crate::platform::linux) fn serve(
    path: &Path,
    user: u32,
    process: u32,
    session: SessionId,
    offer: Offer,
) -> Result<(), ServeError> {
    match offer {
        Offer::Everything => devices().prepare()?,
        Offer::Touches => {}
    }
    let life = i32::try_from(process)
        .ok()
        .and_then(rustix::process::Pid::from_raw)
        .ok_or(rustix::io::Errno::SRCH)
        .and_then(|process| {
            rustix::process::pidfd_open(process, rustix::process::PidfdFlags::empty())
        })
        .map_err(|source| ServeError::Follow { process, source })?;
    let open = || {
        let listener = socket_with(
            AddressFamily::UNIX,
            SocketType::SEQPACKET,
            SocketFlags::CLOEXEC,
            None,
        )?;
        bind(&listener, &SocketAddrUnix::new(path)?)?;
        listen(&listener, 8)?;
        Ok(listener)
    };
    let listener = open().map_err(|source| ServeError::Listen {
        path: path.to_owned(),
        source,
    })?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
        .and_then(|()| chown(path, Some(user), None))
        .map_err(|source| ServeError::Give {
            path: path.to_owned(),
            user,
            source,
        })?;
    std::thread::spawn(move || {
        if let Err(error) = admit(&listener, &life, process, &session, offer) {
            tracing::warn!(process, %error, "stop accepting device requests");
        }
    });
    Ok(())
}
