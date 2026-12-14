use std::fs::File;
use std::path::{Path, PathBuf};

#[derive(Debug, thiserror::Error)]
pub enum LockError {
    #[error("open Forge's maintenance lock {}", path.display())]
    Open {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("take Forge's maintenance lock {}", path.display())]
    Lock {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

fn acquire(
    data: &Path,
    lock: fn(&File) -> Result<(), std::fs::TryLockError>,
) -> Result<Option<File>, LockError> {
    let path = data.join("maintenance.lock");
    let file = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)
        .map_err(|source| LockError::Open {
            path: path.clone(),
            source,
        })?;
    match lock(&file) {
        Ok(()) => Ok(Some(file)),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(source)) => Err(LockError::Lock { path, source }),
    }
}

pub(crate) fn start_work(data: &Path) -> Result<Option<File>, LockError> {
    acquire(data, File::try_lock_shared)
}

pub fn pause_if_idle(data: &Path) -> Result<Option<File>, LockError> {
    acquire(data, File::try_lock)
}
