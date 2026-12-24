use serde::{Deserialize, de::DeserializeOwned};
use std::{
    io,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    net::UnixStream,
    time::{error::Elapsed, timeout},
};

const WAIT: Duration = Duration::from_millis(500);
const ANSWER_LIMIT: usize = 8 * 1024 * 1024;
const SWAY_MAGIC: &[u8; 6] = b"i3-ipc";
const SWAY_INPUTS: u32 = 100;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Ipc {
    Sway(PathBuf),
    Hyprland(PathBuf),
    Silent,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum IpcError {
    #[error("talk to the compositor at {path}")]
    Talk {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("the compositor at {path} did not answer")]
    Slow {
        path: PathBuf,
        #[source]
        source: Elapsed,
    },
    #[error("read the answer of the compositor at {path}")]
    Read {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
}

#[derive(Debug, Deserialize)]
struct SwayInput {
    identifier: String,
    xkb_active_layout_index: Option<u32>,
}

#[derive(Debug, Deserialize)]
struct HyprlandDevices {
    keyboards: Vec<HyprlandKeyboard>,
}

#[derive(Debug, Deserialize)]
struct HyprlandKeyboard {
    name: String,
    main: bool,
    #[serde(default)]
    active_layout_index: u32,
}

pub(crate) fn sway_group(answer: &[u8]) -> Result<Option<u32>, serde_json::Error> {
    let inputs: Vec<SwayInput> = serde_json::from_slice(answer)?;
    Ok(inputs
        .into_iter()
        .filter(|input| !input.identifier.contains("virtual_keyboard"))
        .filter_map(|input| input.xkb_active_layout_index)
        .max())
}

pub(crate) fn hyprland_group(answer: &[u8]) -> Result<Option<u32>, serde_json::Error> {
    let devices: HyprlandDevices = serde_json::from_slice(answer)?;
    let real: Vec<HyprlandKeyboard> = devices
        .keyboards
        .into_iter()
        .filter(|keyboard| !keyboard.name.contains("virtual-keyboard"))
        .collect();
    Ok(real
        .iter()
        .find(|keyboard| keyboard.main)
        .or_else(|| {
            real.iter()
                .max_by_key(|keyboard| keyboard.active_layout_index)
        })
        .map(|keyboard| keyboard.active_layout_index))
}

async fn sway(path: &PathBuf) -> io::Result<Vec<u8>> {
    let mut stream = UnixStream::connect(path).await?;
    let mut request = SWAY_MAGIC.to_vec();
    request.extend_from_slice(&0_u32.to_ne_bytes());
    request.extend_from_slice(&SWAY_INPUTS.to_ne_bytes());
    stream.write_all(&request).await?;
    let mut header = [0; 14];
    stream.read_exact(&mut header).await?;
    let [_, _, _, _, _, _, a, b, c, d, ..] = header;
    let length = u32::from_ne_bytes([a, b, c, d]) as usize;
    if length > ANSWER_LIMIT {
        return Err(io::Error::from(io::ErrorKind::InvalidData));
    }
    let mut answer = vec![0; length];
    stream.read_exact(&mut answer).await?;
    Ok(answer)
}

async fn hyprland(path: &PathBuf) -> io::Result<Vec<u8>> {
    let mut stream = UnixStream::connect(path).await?;
    stream.write_all(b"j/devices").await?;
    let mut answer = Vec::new();
    stream
        .take(ANSWER_LIMIT as u64)
        .read_to_end(&mut answer)
        .await?;
    Ok(answer)
}

async fn ask<T: DeserializeOwned>(
    path: &Path,
    exchange: impl Future<Output = io::Result<Vec<u8>>>,
    read: impl FnOnce(&[u8]) -> Result<T, serde_json::Error>,
) -> Result<T, IpcError> {
    let answer = timeout(WAIT, exchange)
        .await
        .map_err(|source| IpcError::Slow {
            path: path.to_path_buf(),
            source,
        })?
        .map_err(|source| IpcError::Talk {
            path: path.to_path_buf(),
            source,
        })?;
    read(&answer).map_err(|source| IpcError::Read {
        path: path.to_path_buf(),
        source,
    })
}

impl Ipc {
    pub(crate) async fn group(&self) -> Result<Option<u32>, IpcError> {
        match self {
            Self::Sway(path) => ask(path, sway(path), sway_group).await,
            Self::Hyprland(path) => ask(path, hyprland(path), hyprland_group).await,
            Self::Silent => Ok(None),
        }
    }
}

#[cfg(test)]
#[path = "../../../../../tests/shared/platform/linux/compositor/ipc.rs"]
mod tests;
