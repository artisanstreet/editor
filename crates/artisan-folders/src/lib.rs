use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct FolderId(u64);

impl FolderId {
    pub const ROOT: Self = Self(0);
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Folder {
    pub id: FolderId,
    pub name: String,
    pub modified: i64,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum Request {
    List { folder: FolderId },
    Resolve { folder: FolderId },
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum Reply {
    Listing { folders: Vec<Folder> },
    Selected { path: String },
    Failed { error: Failure },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, thiserror::Error)]
#[serde(rename_all = "snake_case")]
pub enum Failure {
    #[error("folder is no longer available")]
    Gone,
    #[error("permission denied")]
    Denied,
    #[error("directory listing exceeds the size limit")]
    TooLarge,
    #[error("could not read directory")]
    Unavailable,
}

#[cfg(windows)]
#[expect(
    unsafe_code,
    reason = "Cloud Files passes requests and directory metadata across its native callback ABI"
)]
pub mod explorer;
#[cfg(target_os = "macos")]
pub mod finder;
#[cfg(any(unix, windows))]
pub mod forge;
pub mod names;
#[cfg(any(windows, target_os = "macos"))]
mod transport;
pub mod wire;
