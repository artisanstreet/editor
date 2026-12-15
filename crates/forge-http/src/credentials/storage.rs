use super::state::Record;
use forge_engines::credentials::Slot;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("open engine credential sync state at {}", path.display())]
    File {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("read the engine credential revision at {}", path.display())]
    Decode {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error("encode the engine credential revision")]
    Encode(#[source] serde_json::Error),
    #[error(transparent)]
    Private(#[from] artisan_paths::private::PrivateFileError),
    #[error("wait for engine credential sync")]
    Wait(#[source] tokio::task::JoinError),
}

pub(super) struct Storage {
    folder: PathBuf,
    _guard: fs::File,
}

fn lock(folder: PathBuf) -> Result<Storage, StoreError> {
    artisan_paths::private::create_folder(&folder)?;
    let path = folder.join("sync.lock");
    let guard = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&path)
        .map_err(|source| StoreError::File {
            path: path.clone(),
            source,
        })?;
    fs2::FileExt::lock_exclusive(&guard).map_err(|source| StoreError::File { path, source })?;
    Ok(Storage {
        folder,
        _guard: guard,
    })
}

fn read(path: PathBuf) -> Result<Option<Vec<u8>>, StoreError> {
    match fs::read(&path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(StoreError::File { path, source }),
    }
}

fn remove(path: PathBuf) -> Result<(), StoreError> {
    match fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(StoreError::File { path, source }),
    }
}

impl Storage {
    pub(super) async fn open(data: &Path) -> Result<Self, StoreError> {
        let folder = data.join("engine-logins");
        tokio::task::spawn_blocking(move || lock(folder))
            .await
            .map_err(StoreError::Wait)?
    }

    fn path(&self, slot: &Slot, suffix: &str) -> PathBuf {
        self.folder
            .join(format!("{}-{}.{suffix}", slot.engine(), slot.name()))
    }

    pub(super) fn record(&self, slot: &Slot) -> Result<Option<Record>, StoreError> {
        let path = self.path(slot, "json");
        read(path.clone())?
            .map(|bytes| {
                serde_json::from_slice(&bytes).map_err(|source| StoreError::Decode { path, source })
            })
            .transpose()
    }

    pub(super) fn save(&self, slot: &Slot, record: &Record) -> Result<(), StoreError> {
        let bytes = serde_json::to_vec(record).map_err(StoreError::Encode)?;
        artisan_paths::private::write_file(&self.path(slot, "json"), &bytes)?;
        self.finish_removal(slot)
    }

    pub(super) fn detach(&self, slot: &Slot) -> Result<(), StoreError> {
        remove(self.path(slot, "json"))?;
        self.finish_removal(slot)
    }

    pub(super) fn request_removal(&self, slot: &Slot) -> Result<(), StoreError> {
        if let Some(record) = self.record(slot)? {
            artisan_paths::private::write_file(
                &self.path(slot, "remove"),
                record.revision.to_string().as_bytes(),
            )?;
        }
        Ok(())
    }

    pub(super) fn removing(
        &self,
        slot: &Slot,
        record: Option<&Record>,
    ) -> Result<bool, StoreError> {
        let marker = read(self.path(slot, "remove"))?;
        Ok(marker.is_some_and(|bytes| {
            record.is_some_and(|state| bytes == state.revision.to_string().as_bytes())
        }))
    }

    pub(super) fn finish_removal(&self, slot: &Slot) -> Result<(), StoreError> {
        remove(self.path(slot, "remove"))
    }
}
