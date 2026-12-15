use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct FolderId(u64);

impl FolderId {
    pub const ROOT: Self = Self(0);
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SessionId([u8; 16]);

#[cfg(feature = "host")]
impl SessionId {
    #[must_use]
    fn fresh() -> Self {
        Self(uuid::Uuid::now_v7().into_bytes())
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub struct Selection {
    pub session: SessionId,
    pub folder: FolderId,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Folder {
    pub id: FolderId,
    pub name: String,
    pub modified: i64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Root {
    Directory,
    Drives,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Opened {
    pub session: SessionId,
    pub root: Root,
    pub home: Vec<Folder>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, thiserror::Error)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Failure {
    #[error("This folder changed or was removed. Choose it again.")]
    Gone,
    #[error("You don’t have permission to open this folder.")]
    Denied,
    #[error("This folder has too many entries to display.")]
    TooLarge,
    #[error("Forge couldn’t read this folder.")]
    Unavailable,
    #[error("The folder picker expired. Reopen it to continue.")]
    Expired,
    #[error("Forge is handling too many folder requests. Try again shortly.")]
    Busy,
}

#[cfg(feature = "desktop")]
mod catalog;
#[cfg(feature = "desktop")]
mod desktop;
#[cfg(all(feature = "host", any(unix, windows)))]
pub mod forge;
#[cfg(any(feature = "desktop", feature = "host"))]
pub mod names;
#[cfg(feature = "desktop")]
pub use desktop::{Dialog, PickError, SourceError, pick_local, pick_remote};
#[cfg(all(feature = "desktop", windows))]
#[expect(
    unsafe_code,
    reason = "Windows projects directory metadata and removes directories by handle"
)]
mod explorer;
#[cfg(all(feature = "desktop", windows))]
pub use explorer::{DialogEvent, FolderUpdate, Listing};
#[cfg(all(feature = "desktop", target_os = "macos"))]
mod finder;
#[cfg(all(feature = "desktop", target_os = "linux"))]
mod linux;
