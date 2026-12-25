use serde::{Serialize, de::DeserializeOwned};
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};

pub const CONTROL_LIMIT: usize = 64 * 1024;
pub const PICTURE_LIMIT: usize = 72 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum SendError {
    #[error("write a desktop service message")]
    Encode(#[source] serde_json::Error),
    #[error("a desktop service message of {bytes} bytes is above the limit of {limit}")]
    TooLong { bytes: usize, limit: usize },
    #[error("send a desktop service message")]
    Write(#[source] std::io::Error),
}

#[derive(Debug, thiserror::Error)]
pub enum ReceiveError {
    #[error("the other end closed the desktop service connection")]
    Closed,
    #[error("a desktop service message of {bytes} bytes is above the limit of {limit}")]
    TooLong { bytes: usize, limit: usize },
    #[error("receive a desktop service message")]
    Read(#[source] std::io::Error),
    #[error("read a desktop service message")]
    Decode(#[source] serde_json::Error),
}

pub async fn send_bytes(
    stream: &mut (impl AsyncWrite + Unpin + Send),
    bytes: &[u8],
    limit: usize,
) -> Result<(), SendError> {
    let length = u32::try_from(bytes.len())
        .ok()
        .filter(|_| bytes.len() <= limit)
        .ok_or(SendError::TooLong {
            bytes: bytes.len(),
            limit,
        })?;
    stream
        .write_all(&length.to_le_bytes())
        .await
        .map_err(SendError::Write)?;
    stream.write_all(bytes).await.map_err(SendError::Write)?;
    stream.flush().await.map_err(SendError::Write)
}

pub async fn receive_bytes(
    stream: &mut (impl AsyncRead + Unpin + Send),
    limit: usize,
) -> Result<Vec<u8>, ReceiveError> {
    let mut length = [0; 4];
    let first = stream.read(&mut length).await.map_err(ReceiveError::Read)?;
    if first == 0 {
        return Err(ReceiveError::Closed);
    }
    stream
        .read_exact(&mut length[first..])
        .await
        .map_err(ReceiveError::Read)?;
    let bytes = usize::try_from(u32::from_le_bytes(length))
        .expect("invariant: a u32 fits usize on supported targets");
    if bytes > limit {
        return Err(ReceiveError::TooLong { bytes, limit });
    }
    let mut body = vec![0; bytes];
    stream
        .read_exact(&mut body)
        .await
        .map_err(ReceiveError::Read)?;
    Ok(body)
}

pub async fn send<T: Serialize + Sync>(
    stream: &mut (impl AsyncWrite + Unpin + Send),
    message: &T,
) -> Result<(), SendError> {
    let bytes = serde_json::to_vec(message).map_err(SendError::Encode)?;
    send_bytes(stream, &bytes, CONTROL_LIMIT).await
}

pub async fn receive<T: DeserializeOwned>(
    stream: &mut (impl AsyncRead + Unpin + Send),
) -> Result<T, ReceiveError> {
    let bytes = receive_bytes(stream, CONTROL_LIMIT).await?;
    serde_json::from_slice(&bytes).map_err(ReceiveError::Decode)
}
