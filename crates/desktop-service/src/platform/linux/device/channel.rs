use super::{
    Answer, Ask, Connector, DeviceRefusal, Frame, Gesture, Pictured, Seen,
    wire::{self, ReceiveWireError, SendWireError},
};
use rustix::net::{AddressFamily, SocketAddrUnix, SocketFlags, SocketType, connect, socket_with};
use std::{
    os::fd::{AsFd as _, OwnedFd},
    path::{Path, PathBuf},
};

#[derive(Debug, thiserror::Error)]
pub enum ChannelError {
    #[error("connect to the device channel at {path}")]
    Connect {
        path: PathBuf,
        #[source]
        source: rustix::io::Errno,
    },
    #[error("ask the desktop service for a device")]
    Send(#[from] SendWireError),
    #[error("hear from the desktop service about a device")]
    Receive(#[from] ReceiveWireError),
    #[error("the desktop service refused")]
    Refused(#[from] DeviceRefusal),
    #[error("the desktop service answered another question")]
    Mismatch,
}

#[derive(Debug)]
pub struct Channel {
    socket: OwnedFd,
}

impl Channel {
    pub fn connect(path: &Path) -> Result<Self, ChannelError> {
        let open = || {
            let socket = socket_with(
                AddressFamily::UNIX,
                SocketType::SEQPACKET,
                SocketFlags::CLOEXEC,
                None,
            )?;
            connect(&socket, &SocketAddrUnix::new(path)?)?;
            Ok(socket)
        };
        open()
            .map(|socket| Self { socket })
            .map_err(|source| ChannelError::Connect {
                path: path.to_owned(),
                source,
            })
    }

    fn ask(&self, ask: &Ask) -> Result<(Answer, Vec<OwnedFd>), ChannelError> {
        wire::send(self.socket.as_fd(), ask, &[])?;
        let (answer, memory) = wire::receive(self.socket.as_fd())?;
        match answer {
            Answer::Refused(refusal) => Err(refusal.into()),
            answer @ (Answer::Seen(_) | Answer::Frame(_) | Answer::Done | Answer::Touches(_)) => {
                Ok((answer, memory))
            }
        }
    }

    pub fn look(&self) -> Result<Pictured<Seen>, ChannelError> {
        match self.ask(&Ask::Look)? {
            (Answer::Seen(value), memory) => Ok(Pictured { value, memory }),
            (Answer::Frame(_) | Answer::Done | Answer::Touches(_) | Answer::Refused(_), _) => {
                Err(ChannelError::Mismatch)
            }
        }
    }

    pub fn frame(&self, connector: Connector) -> Result<Pictured<Frame>, ChannelError> {
        match self.ask(&Ask::Frame { connector })? {
            (Answer::Frame(value), memory) => Ok(Pictured { value, memory }),
            (Answer::Seen(_) | Answer::Done | Answer::Touches(_) | Answer::Refused(_), _) => {
                Err(ChannelError::Mismatch)
            }
        }
    }

    fn done(&self, ask: &Ask) -> Result<(), ChannelError> {
        match self.ask(ask)? {
            (Answer::Done, _) => Ok(()),
            (Answer::Seen(_) | Answer::Frame(_) | Answer::Touches(_) | Answer::Refused(_), _) => {
                Err(ChannelError::Mismatch)
            }
        }
    }

    pub fn act(&self, gestures: Vec<Gesture>) -> Result<(), ChannelError> {
        self.done(&Ask::Act(gestures))
    }

    pub fn wake(&self) -> Result<(), ChannelError> {
        self.done(&Ask::Wake)
    }

    pub fn touches(&self, beyond: Option<u64>) -> Result<u64, ChannelError> {
        match self.ask(&Ask::Touches { beyond })? {
            (Answer::Touches(touches), _) => Ok(touches),
            (Answer::Seen(_) | Answer::Frame(_) | Answer::Done | Answer::Refused(_), _) => {
                Err(ChannelError::Mismatch)
            }
        }
    }
}
