use super::{
    framing::{ReceiveError, SendError, receive, send},
    ticket::{Prover, Ticket, random},
};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncWrite};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Protocol(u16);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Protocols {
    oldest: Protocol,
    newest: Protocol,
}

pub const PROTOCOLS: Protocols = Protocols {
    oldest: Protocol(1),
    newest: Protocol(1),
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Greeting {
    protocols: Protocols,
    version: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Met {
    pub protocol: Protocol,
    pub version: String,
}

impl Met {
    #[must_use]
    pub fn same_release(&self) -> bool {
        self.version == env!("CARGO_PKG_VERSION")
    }
}

impl Protocols {
    fn agree(self, theirs: Self) -> Option<Protocol> {
        let newest = self.newest.min(theirs.newest);
        (newest >= self.oldest && newest >= theirs.oldest).then_some(newest)
    }
}

impl Greeting {
    fn ours() -> Self {
        Self {
            protocols: PROTOCOLS,
            version: env!("CARGO_PKG_VERSION").to_owned(),
        }
    }

    fn meet(&self, theirs: Self) -> Result<Met, HandshakeError> {
        match self.protocols.agree(theirs.protocols) {
            Some(protocol) => Ok(Met {
                protocol,
                version: theirs.version,
            }),
            None => Err(HandshakeError::Version {
                ours: self.protocols,
                theirs: theirs.protocols,
            }),
        }
    }
}

impl std::fmt::Display for Protocol {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl std::fmt::Display for Protocols {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} to {}", self.oldest, self.newest)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum HandshakeError {
    #[error("send the desktop service greeting")]
    Send(#[from] SendError),
    #[error("receive the desktop service greeting")]
    Receive(#[from] ReceiveError),
    #[error("the desktop service speaks versions {theirs}, this program speaks {ours}")]
    Version { ours: Protocols, theirs: Protocols },
    #[error("create a desktop service challenge")]
    Challenge(#[from] getrandom::Error),
    #[error("the other end does not hold the ticket for this desktop connection")]
    Ticket,
}

pub async fn greet(
    stream: &mut (impl AsyncRead + AsyncWrite + Unpin + Send),
) -> Result<Met, HandshakeError> {
    let ours = Greeting::ours();
    send(stream, &ours).await?;
    ours.meet(receive(stream).await?)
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

#[cfg(test)]
#[path = "../../tests/ipc/handshake.rs"]
mod tests;
