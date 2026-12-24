use super::{Answer, Ask};
use rustix::{
    cmsg_space,
    net::{
        RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, ReturnFlags, SendAncillaryBuffer,
        SendAncillaryMessage, SendFlags, recvmsg, sendmsg,
    },
};
use std::{
    io::{IoSlice, IoSliceMut},
    mem::MaybeUninit,
    os::fd::{AsFd as _, BorrowedFd, OwnedFd},
};

const LONGEST: usize = 96 * 1024;
const MOST_MEMORY: usize = 64;

pub(super) trait Message: serde::Serialize + serde::de::DeserializeOwned {}
impl Message for Ask {}
impl Message for Answer {}

#[derive(Debug, thiserror::Error)]
pub enum SendWireError {
    #[error("write a device message")]
    Encode(#[source] serde_json::Error),
    #[error("a device message has {bytes} bytes and {memory} buffers, which is too large")]
    TooLarge { bytes: usize, memory: usize },
    #[error("send a device message")]
    Send(#[source] rustix::io::Errno),
}

#[derive(Debug, thiserror::Error)]
pub enum ReceiveWireError {
    #[error("the other end of the device channel closed")]
    Closed,
    #[error("receive a device message")]
    Receive(#[source] rustix::io::Errno),
    #[error("a device message was cut short")]
    Cut,
    #[error("understand a device message")]
    Decode(#[source] serde_json::Error),
}

pub(super) fn send(
    socket: BorrowedFd<'_>,
    message: &impl Message,
    memory: &[OwnedFd],
) -> Result<(), SendWireError> {
    let bytes = serde_json::to_vec(message).map_err(SendWireError::Encode)?;
    let borrowed: Vec<_> = memory.iter().map(|memory| memory.as_fd()).collect();
    let mut space = [MaybeUninit::uninit(); cmsg_space!(ScmRights(MOST_MEMORY))];
    let mut control = SendAncillaryBuffer::new(&mut space);
    let fits = bytes.len() <= LONGEST
        && borrowed.len() <= MOST_MEMORY
        && (borrowed.is_empty() || control.push(SendAncillaryMessage::ScmRights(&borrowed)));
    if !fits {
        return Err(SendWireError::TooLarge {
            bytes: bytes.len(),
            memory: memory.len(),
        });
    }
    rustix::io::retry_on_intr(|| {
        sendmsg(
            socket,
            &[IoSlice::new(&bytes)],
            &mut control,
            SendFlags::NOSIGNAL,
        )
    })
    .map(|_| ())
    .map_err(SendWireError::Send)
}

pub(super) fn receive<T: Message>(
    socket: BorrowedFd<'_>,
) -> Result<(T, Vec<OwnedFd>), ReceiveWireError> {
    let mut bytes = vec![0; LONGEST];
    let mut space = [MaybeUninit::uninit(); cmsg_space!(ScmRights(MOST_MEMORY))];
    let mut control = RecvAncillaryBuffer::new(&mut space);
    let received = rustix::io::retry_on_intr(|| {
        recvmsg(
            socket,
            &mut [IoSliceMut::new(&mut bytes)],
            &mut control,
            RecvFlags::CMSG_CLOEXEC,
        )
    })
    .map_err(ReceiveWireError::Receive)?;
    let memory = control
        .drain()
        .filter_map(|message| {
            if let RecvAncillaryMessage::ScmRights(memory) = message {
                Some(memory)
            } else {
                None
            }
        })
        .flatten()
        .collect();
    if received
        .flags
        .intersects(ReturnFlags::TRUNC | ReturnFlags::CTRUNC)
    {
        return Err(ReceiveWireError::Cut);
    }
    if received.bytes == 0 {
        return Err(ReceiveWireError::Closed);
    }
    let message =
        serde_json::from_slice(&bytes[..received.bytes]).map_err(ReceiveWireError::Decode)?;
    Ok((message, memory))
}
