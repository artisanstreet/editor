use super::draft_session::KeptDraft;
use artisan_api::BlobHash;
use editor_core::config_file::{
    self, MoveConfigError, ReadConfigError, UpdateConfigError, WriteConfigError,
};
use serde::{Deserialize, Serialize};
use sha2::Digest as _;
use std::{
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct DraftId(String);

impl DraftId {
    pub(crate) fn fresh() -> Self {
        Self(uuid::Uuid::now_v7().to_string())
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for DraftId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DraftKeeper {
    ThisComputer,
    Account(String),
}

impl DraftKeeper {
    fn folder(&self) -> String {
        match self {
            Self::ThisComputer => "local".to_owned(),
            Self::Account(account) => format!("account-{}", hex::encode(account)),
        }
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Record {
    #[serde(default)]
    drafts: BTreeMap<DraftId, KeptDraft>,
    #[serde(default)]
    images: HashSet<BlobHash>,
}

impl Record {
    fn take_unused_images(&mut self) -> Vec<BlobHash> {
        let used: HashSet<&BlobHash> = self
            .drafts
            .values()
            .flat_map(KeptDraft::image_hashes)
            .collect();
        let unused: Vec<BlobHash> = self
            .images
            .iter()
            .filter(|image| !used.contains(image))
            .cloned()
            .collect();
        for image in &unused {
            self.images.remove(image);
        }
        unused
    }
}

#[derive(Debug, thiserror::Error)]
pub enum OpenShelfError {
    #[error("read the drafts kept on this device")]
    Read(#[source] ReadConfigError),
    #[error("the drafts kept on this device were unreadable and were moved to {}", moved_to.display())]
    SetAside {
        moved_to: PathBuf,
        #[source]
        source: ReadConfigError,
    },
    #[error("the drafts kept on this device at {} are unreadable ({unreadable}) and couldn't be moved aside", path.display())]
    Blocked {
        path: PathBuf,
        unreadable: Box<ReadConfigError>,
        #[source]
        source: MoveConfigError,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum KeepImageError {
    #[error("write the image {hash}")]
    Write {
        hash: BlobHash,
        #[source]
        source: WriteConfigError,
    },
    #[error("list the image {hash} with the kept drafts")]
    List {
        hash: BlobHash,
        #[source]
        source: UpdateConfigError,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum ReadKeptImageError {
    #[error("read the image {hash}")]
    Read {
        hash: BlobHash,
        #[source]
        source: ReadConfigError,
    },
    #[error("the image {hash} doesn't match its digest")]
    Damaged { hash: BlobHash },
}

#[derive(Clone, Debug)]
pub struct Shelf(Arc<Places>);

#[derive(Debug)]
struct Places {
    record: PathBuf,
    images: PathBuf,
}

impl Shelf {
    #[must_use]
    pub fn new(editor_dir: &Path, keeper: &DraftKeeper) -> Self {
        let folder = editor_dir.join("kept-drafts").join(keeper.folder());
        Self(Arc::new(Places {
            record: folder.join("drafts.json"),
            images: folder.join("images"),
        }))
    }

    pub(crate) fn open(&self) -> Result<BTreeMap<DraftId, KeptDraft>, OpenShelfError> {
        let mut record: Record = match config_file::read(&self.0.record) {
            Ok(record) => record,
            Err(unreadable @ ReadConfigError::Decode { .. }) => {
                return Err(self.set_aside(unreadable));
            }
            Err(source) => return Err(OpenShelfError::Read(source)),
        };
        if !record.take_unused_images().is_empty() {
            self.sweep();
        }
        Ok(record.drafts)
    }

    fn set_aside(&self, unreadable: ReadConfigError) -> OpenShelfError {
        let moved_to = self
            .0
            .record
            .with_file_name(format!("drafts-unreadable-{}.json", artisan_api::now()));
        match config_file::move_aside(&self.0.record, &moved_to) {
            Ok(()) => OpenShelfError::SetAside {
                moved_to,
                source: unreadable,
            },
            Err(source) => OpenShelfError::Blocked {
                path: self.0.record.clone(),
                unreadable: Box::new(unreadable),
                source,
            },
        }
    }

    pub(crate) fn sweep(&self) {
        match config_file::update(&self.0.record, Record::take_unused_images) {
            Ok((_, unused)) => self.discard_images(&unused),
            Err(error) => tracing::warn!(
                error = %diagnostics::chain(&error),
                "couldn't clear images no draft uses any more; trying again when the Editor next opens"
            ),
        }
    }

    pub(crate) fn keep(&self, id: &DraftId, draft: KeptDraft) -> Result<(), UpdateConfigError> {
        config_file::update(&self.0.record, |record: &mut Record| {
            record.drafts.insert(id.clone(), draft);
        })
        .map(drop)
    }

    pub(crate) fn forget(&self, id: &DraftId) -> Result<(), UpdateConfigError> {
        let (_, unused) = config_file::update(&self.0.record, |record: &mut Record| {
            let Some(forgotten) = record.drafts.remove(id) else {
                return Vec::new();
            };
            let used: HashSet<BlobHash> = record
                .drafts
                .values()
                .flat_map(KeptDraft::image_hashes)
                .cloned()
                .collect();
            let unused: Vec<BlobHash> = forgotten
                .image_hashes()
                .filter(|image| !used.contains(image))
                .cloned()
                .collect();
            for image in &unused {
                record.images.remove(image);
            }
            unused
        })?;
        self.discard_images(&unused);
        Ok(())
    }

    fn discard_images(&self, images: &[BlobHash]) {
        for hash in images {
            if let Err(error) = config_file::discard(&self.image_path(hash)) {
                tracing::warn!(
                    image = %hash,
                    error = %diagnostics::chain(&error),
                    "couldn't remove an image no draft uses any more"
                );
            }
        }
    }

    fn image_path(&self, hash: &BlobHash) -> PathBuf {
        self.0.images.join(format!("{hash}.webp"))
    }

    pub(crate) fn keep_image(&self, webp: &[u8]) -> Result<BlobHash, KeepImageError> {
        let hash = digest(webp);
        config_file::write_bytes(&self.image_path(&hash), webp).map_err(|source| {
            KeepImageError::Write {
                hash: hash.clone(),
                source,
            }
        })?;
        config_file::update(&self.0.record, |record: &mut Record| {
            record.images.insert(hash.clone());
        })
        .map_err(|source| KeepImageError::List {
            hash: hash.clone(),
            source,
        })?;
        Ok(hash)
    }

    pub(crate) fn image(&self, hash: &BlobHash) -> Result<Option<Vec<u8>>, ReadKeptImageError> {
        let bytes = config_file::read_bytes(&self.image_path(hash)).map_err(|source| {
            ReadKeptImageError::Read {
                hash: hash.clone(),
                source,
            }
        })?;
        match bytes {
            Some(bytes) if digest(&bytes) != *hash => {
                Err(ReadKeptImageError::Damaged { hash: hash.clone() })
            }
            bytes => Ok(bytes),
        }
    }
}

fn digest(webp: &[u8]) -> BlobHash {
    BlobHash(hex::encode(sha2::Sha256::digest(webp)))
}

#[cfg(test)]
#[path = "../../tests/composer/shelf.rs"]
mod tests;
