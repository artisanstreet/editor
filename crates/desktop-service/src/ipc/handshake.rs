use super::{
    framing::{ReceiveError, SendError, receive, send},
    ticket::{Prover, Ticket, random},
};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncWrite};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Protocol(u16);

pub const PROTOCOL: Protocol = Protocol(1);

impl std::fmt::Display for Protocol {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum HandshakeError {
    #[error("send the desktop service greeting")]
    Send(#[from] SendError),
    #[error("receive the desktop service greeting")]
    Receive(#[from] ReceiveError),
    #[error("the desktop service speaks version {theirs}, this program speaks {ours}")]
    Version { ours: Protocol, theirs: Protocol },
    #[error("create a desktop service challenge")]
    Challenge(#[from] getrandom::Error),
    #[error("the other end does not hold the ticket for this desktop connection")]
    Ticket,
}

fn check(theirs: Protocol) -> Result<(), HandshakeError> {
    if theirs == PROTOCOL {
        Ok(())
    } else {
        Err(HandshakeError::Version {
            ours: PROTOCOL,
            theirs,
        })
    }
}

pub async fn greet(
    stream: &mut (impl AsyncRead + AsyncWrite + Unpin + Send),
) -> Result<(), HandshakeError> {
    send(stream, &PROTOCOL).await?;
    check(receive(stream).await?)
}

pub async fn open_link(
    stream: &mut (impl AsyncRead + AsyncWrite + Unpin + Send),
    ticket: &Ticket,
) -> Result<(), HandshakeError> {
    greet(stream).await?;
    let forge = random()?;
    send(stream, &forge).await?;
    let (helper, proof): ([u8; 32], Vec<u8>) = receive(stream).await?;
    if !ticket.proves(Prover::Helper, &forge, &helper, &proof) {
        return Err(HandshakeError::Ticket);
    }
    send(stream, &ticket.prove(Prover::Forge, &forge, &helper)).await?;
    Ok(())
}

pub async fn accept_link(
    stream: &mut (impl AsyncRead + AsyncWrite + Unpin + Send),
    ticket: &Ticket,
) -> Result<(), HandshakeError> {
    greet(stream).await?;
    let forge: [u8; 32] = receive(stream).await?;
    let helper = random()?;
    let proof = ticket.prove(Prover::Helper, &forge, &helper);
    send(stream, &(helper, proof)).await?;
    let answer: Vec<u8> = receive(stream).await?;
    if ticket.proves(Prover::Forge, &forge, &helper, &answer) {
        Ok(())
    } else {
        Err(HandshakeError::Ticket)
    }
}
