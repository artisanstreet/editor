use serde::{Serialize, de::DeserializeOwned};
use std::io::{self, BufRead, Read, Write};

const FRAME_LIMIT: usize = 4 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum ReadError {
    #[error("read folder message")]
    Read(#[source] io::Error),
    #[error("folder message exceeds {FRAME_LIMIT} bytes")]
    TooLarge,
    #[error("connection ended during folder message")]
    Truncated,
    #[error("decode folder message")]
    Decode(#[source] serde_json::Error),
}

#[derive(Debug, thiserror::Error)]
pub enum SendError {
    #[error("encode folder message")]
    Encode(#[source] serde_json::Error),
    #[error("folder message exceeds {FRAME_LIMIT} bytes")]
    TooLarge,
    #[error("send folder message")]
    Send(#[source] io::Error),
}

pub fn receive<T: DeserializeOwned>(input: &mut impl BufRead) -> Result<Option<T>, ReadError> {
    let mut bytes = Vec::new();
    let length = input
        .take((FRAME_LIMIT + 1) as u64)
        .read_until(b'\n', &mut bytes)
        .map_err(ReadError::Read)?;
    if length == 0 {
        return Ok(None);
    }
    if length > FRAME_LIMIT {
        return Err(ReadError::TooLarge);
    }
    if bytes.last() != Some(&b'\n') {
        return Err(ReadError::Truncated);
    }
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(ReadError::Decode)
}

pub fn send(output: &mut impl Write, message: &impl Serialize) -> Result<(), SendError> {
    let mut bytes = serde_json::to_vec(message).map_err(SendError::Encode)?;
    if bytes.len() >= FRAME_LIMIT {
        return Err(SendError::TooLarge);
    }
    bytes.push(b'\n');
    output
        .write_all(&bytes)
        .and_then(|()| output.flush())
        .map_err(SendError::Send)
}
