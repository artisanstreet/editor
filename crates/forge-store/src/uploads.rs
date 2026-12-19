use crate::blobs::MAX_BLOB_BYTES;
use crate::error::StorageError;
use crate::{Inner, Store};
use artisan_api::UploadedFile;
use sha2::{Digest as _, Sha256};
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};

const MAX_NAME_BYTES: usize = 200;
const UNNAMED: &str = "file";

#[derive(Debug, thiserror::Error)]
pub enum StoreUploadError {
    #[error("the file is {bytes} bytes; the limit is {MAX_BLOB_BYTES}")]
    TooLarge { bytes: usize },
    #[error("{step} {}", path.display())]
    Io {
        step: &'static str,
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("the uploads folder {} is not a Unicode path", path.display())]
    NonUnicodeFolder { path: PathBuf },
    #[error("store an uploaded file of {bytes} bytes")]
    Task {
        bytes: usize,
        #[source]
        source: StorageError,
    },
}

fn io(step: &'static str, path: &Path) -> impl FnOnce(std::io::Error) -> StoreUploadError {
    let path = path.to_path_buf();
    move |source| StoreUploadError::Io { step, path, source }
}

#[must_use]
pub fn stored_name(sent: &str) -> String {
    let last = sent.rsplit(['/', '\\']).next().unwrap_or(sent);
    let safe: String = last
        .chars()
        .map(|character| {
            if character.is_control()
                || matches!(character, '<' | '>' | ':' | '"' | '|' | '?' | '*')
            {
                '_'
            } else {
                character
            }
        })
        .collect();
    let safe = safe.trim().trim_end_matches(['.', ' ']);
    if safe.is_empty() {
        return UNNAMED.to_owned();
    }
    let named = if reserved_on_windows(safe) {
        format!("_{safe}")
    } else {
        safe.to_owned()
    };
    shortened(&named)
}

fn reserved_on_windows(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).trim_end();
    let stem = stem.to_ascii_uppercase();
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ["COM", "LPT"].iter().any(|port| {
            stem.strip_prefix(port)
                .is_some_and(|number| matches!(number.as_bytes(), [b'1'..=b'9']))
        })
}

fn shortened(name: &str) -> String {
    if name.len() <= MAX_NAME_BYTES {
        return name.to_owned();
    }
    let extension = name
        .rfind('.')
        .map(|dot| name.split_at(dot).1)
        .filter(|extension| extension.len() <= MAX_NAME_BYTES / 4)
        .unwrap_or("");
    let kept = name.floor_char_boundary(MAX_NAME_BYTES - extension.len());
    format!("{}{extension}", name.split_at(kept).0)
}

fn put(dir: &Path, name: &str, bytes: &[u8]) -> Result<UploadedFile, StoreUploadError> {
    if bytes.len() > MAX_BLOB_BYTES {
        return Err(StoreUploadError::TooLarge { bytes: bytes.len() });
    }
    let folder = dir.join(hex::encode(Sha256::digest(bytes)));
    let target = folder.join(stored_name(name));
    fs::create_dir_all(&folder).map_err(io("create the upload folder", &folder))?;
    if !target.is_file() {
        let mut temporary =
            tempfile::NamedTempFile::new_in(&folder).map_err(io("create an upload in", &folder))?;
        temporary
            .write_all(bytes)
            .and_then(|()| temporary.as_file().sync_all())
            .map_err(io("write the upload", &target))?;
        match temporary.persist_noclobber(&target) {
            Ok(_) => {}
            Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(io("write the upload", &target)(error.error)),
        }
    }
    target
        .into_os_string()
        .into_string()
        .map(|path| UploadedFile { path })
        .map_err(|path| StoreUploadError::NonUnicodeFolder { path: path.into() })
}

impl Inner {
    fn upload_dir(&self) -> PathBuf {
        self.blob_dir.with_file_name("uploads")
    }
}

impl Store {
    pub async fn put_upload(
        &self,
        name: String,
        contents: Vec<u8>,
    ) -> Result<UploadedFile, StoreUploadError> {
        let bytes = contents.len();
        let dir = self.inner.upload_dir();
        tokio::task::spawn_blocking(move || put(&dir, &name, &contents))
            .await
            .map_err(|task| StoreUploadError::Task {
                bytes,
                source: StorageError::Task(task),
            })?
    }
}
