mod source;

pub use source::ImageTarget;

use crate::error::AtStep as _;
use crate::error::{StorageError, operation_error};
use crate::retained::KeptImages;
use crate::writer::InputFailure;
use crate::{Inner, SendRejected, Store};
use artisan_api::{BlobHash, BlobRef};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

pub const MAX_BLOB_BYTES: usize = artisan_api::TUNNEL_BODY_MAX_BYTES;
pub use artisan_api::MAX_MESSAGE_IMAGES;
pub const MAX_MESSAGE_IMAGE_BYTES: u64 = 128 * 1024 * 1024;
pub const MAX_IMAGE_PIXELS: u64 = 16_777_216;
const MAX_IMAGE_SIDE: u32 = 8192;

const GC_MIN_AGE: Duration = Duration::from_hours(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum BlobRejected {
    #[error("blob is not a WebP image")]
    NotWebp,
    #[error("blob is {bytes} bytes; the limit is {MAX_BLOB_BYTES}")]
    TooLarge { bytes: usize },
}

type Result<T, E = BlobFailure> = std::result::Result<T, E>;

#[derive(Debug, thiserror::Error)]
pub enum BlobFileError {
    #[error("list {}", path.display())]
    List {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("name blob {}", path.display())]
    Rename {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum BlobFailure {
    #[error(transparent)]
    Rejected(#[from] BlobRejected),
    #[error("the image is {width}x{height}; the limit is 8192 pixels a side and 16 megapixels")]
    TooManyPixels { width: u32, height: u32 },
    #[error("decode the WebP image: {step}")]
    Undecodable {
        step: &'static str,
        #[source]
        source: image::ImageError,
    },
    #[error("read the image")]
    Image(#[source] image::ImageError),
    #[error("start the WebP encoder")]
    WebPEncoder,
    #[error("encode a {width}x{height} WebP: {error:?}")]
    WebPEncode {
        width: u32,
        height: u32,
        error: webp::WebPEncodingError,
    },
    #[error("{step} {}", path.display())]
    Io {
        step: &'static str,
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("read which images the kept databases use")]
    KeptImages(#[source] crate::retained::RetainedError),
    #[error(transparent)]
    Storage(#[from] StorageError),
}

impl BlobFailure {
    #[must_use]
    pub fn invalid_image(&self) -> bool {
        match self {
            Self::Rejected(_) | Self::TooManyPixels { .. } => true,
            Self::Undecodable { source, .. } | Self::Image(source) => {
                !matches!(source, image::ImageError::IoError(_))
            }
            Self::WebPEncoder
            | Self::WebPEncode { .. }
            | Self::Io { .. }
            | Self::KeptImages(_)
            | Self::Storage(_) => false,
        }
    }
}

fn io(step: &'static str, path: &Path) -> impl FnOnce(std::io::Error) -> BlobFailure {
    let path = path.to_path_buf();
    move |source| BlobFailure::Io { step, path, source }
}

operation_error!(PutBlobError(BlobFailure), "store a blob of {bytes} bytes", bytes: usize);
operation_error!(PutImageError(BlobFailure), "store an image of {bytes} bytes", bytes: usize);
operation_error!(PutImageFileError(BlobFailure), "store image from {path:?}", path: PathBuf);
operation_error!(InputImagesError(InputFailure), "find the files of {count} input images", count: usize);
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BlobCollection {
    Removed(usize),
    Awaits { kept: Vec<PathBuf> },
}

operation_error!(CollectBlobsError(BlobFailure), "collect unreferenced blobs");

const WEBP_QUALITY: f32 = 85.0;

const EXTENSION: &str = "webp";

pub(crate) fn path(dir: &Path, hash: &BlobHash) -> Option<PathBuf> {
    hash.is_valid().then(|| {
        dir.join(hash.as_str().split_at(2).0)
            .join(hash.as_str())
            .with_extension(EXTENSION)
    })
}

pub(crate) fn name_files(dir: &Path) -> Result<usize, BlobFileError> {
    let list = |path: &Path| {
        let path = path.to_path_buf();
        move |source| BlobFileError::List { path, source }
    };
    let mut renamed = 0;
    for shard in fs::read_dir(dir).map_err(list(dir))? {
        let shard = shard.map_err(list(dir))?.path();
        if !shard.is_dir() {
            continue;
        }
        for file in fs::read_dir(&shard).map_err(list(&shard))? {
            let file = file.map_err(list(&shard))?.path();
            let Some(name) = file.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            if !BlobHash(name.to_owned()).is_valid() {
                continue;
            }
            fs::rename(&file, file.with_extension(EXTENSION)).map_err(|source| {
                BlobFileError::Rename {
                    path: file.clone(),
                    source,
                }
            })?;
            renamed += 1;
        }
    }
    Ok(renamed)
}

pub(crate) fn input_images(
    dir: &Path,
    hashes: &[BlobHash],
) -> Result<(Vec<PathBuf>, u64), InputFailure> {
    if hashes.len() > MAX_MESSAGE_IMAGES {
        return Err(SendRejected::TooManyImages {
            count: hashes.len(),
        }
        .into());
    }
    let mut paths = Vec::with_capacity(hashes.len());
    let mut bytes = 0u64;
    for hash in hashes {
        let file = path(dir, hash).ok_or_else(|| SendRejected::MissingBlob(hash.clone()))?;
        let metadata = fs::metadata(&file).map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                InputFailure::Rejected(SendRejected::MissingBlob(hash.clone()))
            } else {
                InputFailure::ImageMetadata {
                    path: file.clone(),
                    source: error,
                }
            }
        })?;
        if !metadata.is_file() {
            return Err(SendRejected::MissingBlob(hash.clone()).into());
        }
        if metadata.len() > MAX_BLOB_BYTES as u64 {
            return Err(SendRejected::ImageTooLarge {
                blob: hash.clone(),
                bytes: metadata.len(),
            }
            .into());
        }
        bytes = bytes.saturating_add(metadata.len());
        if bytes > MAX_MESSAGE_IMAGE_BYTES {
            return Err(SendRejected::ImagesTooLarge { bytes }.into());
        }
        paths.push(file);
    }
    Ok((paths, bytes))
}

fn put(dir: &Path, bytes: &[u8]) -> Result<BlobRef> {
    use image::ImageDecoder as _;
    if bytes.len() > MAX_BLOB_BYTES {
        return Err(BlobRejected::TooLarge { bytes: bytes.len() }.into());
    }
    if !is_webp(bytes) {
        return Err(BlobRejected::NotWebp.into());
    }
    let mut decoder =
        image::codecs::webp::WebPDecoder::new(std::io::Cursor::new(bytes)).map_err(|source| {
            BlobFailure::Undecodable {
                step: "read the header",
                source,
            }
        })?;
    let (width, height) = decoder.dimensions();
    if width > MAX_IMAGE_SIDE
        || height > MAX_IMAGE_SIDE
        || u64::from(width) * u64::from(height) > MAX_IMAGE_PIXELS
    {
        return Err(BlobFailure::TooManyPixels { width, height });
    }
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_SIDE);
    limits.max_image_height = Some(MAX_IMAGE_SIDE);
    limits.max_alloc = Some(64 * 1024 * 1024);
    decoder
        .set_limits(limits)
        .map_err(|source| BlobFailure::Undecodable {
            step: "limit the decoder",
            source,
        })?;
    let hash = BlobHash(hex::encode(Sha256::digest(bytes)));
    let blob_ref = BlobRef {
        hash,
        bytes: bytes.len() as u64,
    };
    let target = path(dir, &blob_ref.hash).expect("invariant: a SHA-256 hex digest is a blob hash");
    let shard = target
        .parent()
        .expect("invariant: a blob path sits in its shard folder");
    if target.exists() {
        fs::File::options()
            .write(true)
            .open(&target)
            .and_then(|file| file.set_modified(SystemTime::now()))
            .map_err(io("refresh blob", &target))?;
        return Ok(blob_ref);
    }
    let new_shard = !shard.is_dir();
    fs::create_dir_all(shard).map_err(io("create blob shard", shard))?;

    let mut temporary =
        tempfile::NamedTempFile::new_in(shard).map_err(io("create a blob file in", shard))?;
    temporary
        .write_all(bytes)
        .and_then(|()| temporary.as_file().sync_all())
        .map_err(io("write blob", &target))?;
    match temporary.persist_noclobber(&target) {
        Ok(_) => {}
        Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(io("write blob", &target)(error.error)),
    }
    sync_folder(shard)?;
    if new_shard {
        sync_folder(
            shard
                .parent()
                .expect("invariant: a blob shard sits in the blob folder"),
        )?;
    }
    Ok(blob_ref)
}

#[cfg(unix)]
fn sync_folder(folder: &Path) -> Result<(), BlobFailure> {
    fs::File::open(folder)
        .and_then(|folder| folder.sync_all())
        .map_err(io("flush blob folder", folder))
}

#[cfg(not(unix))]
#[expect(
    clippy::unnecessary_wraps,
    reason = "Windows has no folder fsync and NTFS journals renames; callers handle one signature"
)]
fn sync_folder(_folder: &Path) -> Result<(), BlobFailure> {
    Ok(())
}

#[derive(Debug)]
pub struct BlobUpload {
    store: Store,
    _slot: tokio::sync::OwnedSemaphorePermit,
}

impl BlobUpload {
    pub async fn put(self, bytes: Vec<u8>) -> Result<BlobRef, PutBlobError> {
        let length = bytes.len();
        self.store
            .persist_blob(bytes)
            .await
            .map_err(|cause| PutBlobError {
                bytes: length,
                cause: Box::new(cause),
            })
    }
}

impl Store {
    pub async fn admit_blob(&self) -> BlobUpload {
        let slot = std::sync::Arc::clone(&self.inner.blob_uploads)
            .acquire_owned()
            .await
            .expect("invariant: the blob upload slots are never closed");
        BlobUpload {
            store: self.clone(),
            _slot: slot,
        }
    }

    pub async fn put_blob(&self, bytes: Vec<u8>) -> Result<BlobRef, PutBlobError> {
        self.admit_blob().await.put(bytes).await
    }

    pub async fn put_image(&self, bytes: Vec<u8>) -> Result<BlobRef, PutImageError> {
        let length = bytes.len();
        let failed = |cause| PutImageError {
            bytes: length,
            cause: Box::new(cause),
        };
        let upload = self.admit_blob().await;
        let webp = tokio::task::spawn_blocking(move || to_webp(bytes))
            .await
            .map_err(|task| failed(BlobFailure::Storage(StorageError::Task(task))))?
            .map_err(failed)?;
        upload.store.persist_blob(webp).await.map_err(failed)
    }

    pub async fn put_image_file(
        &self,
        path: &Path,
        file: fs::File,
        target: ImageTarget,
    ) -> Result<BlobRef, PutImageFileError> {
        let failed = |cause| PutImageFileError {
            path: path.to_owned(),
            cause: Box::new(cause),
        };
        let upload = self.admit_blob().await;
        let webp = tokio::task::spawn_blocking(move || source::convert(file, target))
            .await
            .map_err(|task| failed(BlobFailure::Storage(StorageError::Task(task))))?
            .map_err(failed)?;
        upload.store.persist_blob(webp).await.map_err(failed)
    }

    async fn persist_blob(&self, bytes: Vec<u8>) -> Result<BlobRef> {
        let persisting = std::sync::Arc::clone(&self.inner.blob_lock)
            .lock_owned()
            .await;
        let inner = std::sync::Arc::clone(&self.inner);
        tokio::task::spawn_blocking(move || {
            let _persisting = persisting;
            let _generation = inner.lock_blobs()?;
            put(&inner.blob_dir, &bytes)
        })
        .await
        .map_err(|task| BlobFailure::Storage(StorageError::Task(task)))?
    }

    pub async fn input_image_paths(
        &self,
        images: Vec<BlobHash>,
    ) -> Result<Vec<PathBuf>, InputImagesError> {
        if images.is_empty() {
            return Ok(Vec::new());
        }
        let count = images.len();
        let dir = self.inner.blob_dir.clone();
        let found = tokio::task::spawn_blocking(move || {
            input_images(&dir, &images).map(|(paths, _)| paths)
        })
        .await;
        found
            .map_err(|task| InputFailure::from(StorageError::Task(task)))
            .and_then(|found| found)
            .map_err(|cause| InputImagesError {
                count,
                cause: Box::new(cause),
            })
    }

    #[must_use]
    pub fn blob_dir(&self) -> &Path {
        &self.inner.blob_dir
    }

    #[must_use]
    pub fn blob_path(&self, hash: &BlobHash) -> Option<PathBuf> {
        path(&self.inner.blob_dir, hash).filter(|path| path.is_file())
    }

    pub async fn gc_blobs(&self) -> Result<BlobCollection, CollectBlobsError> {
        self.collect_blobs()
            .await
            .map_err(|cause| CollectBlobsError {
                cause: Box::new(cause),
            })
    }

    async fn collect_blobs(&self) -> Result<BlobCollection> {
        let inner = std::sync::Arc::clone(&self.inner);
        let kept =
            tokio::task::spawn_blocking(move || crate::retained::kept_images(&inner.database))
                .await
                .map_err(StorageError::Task)?
                .map_err(BlobFailure::KeptImages)?;
        let mut protected = match kept {
            KeptImages::Listed(kept) => kept,
            KeptImages::Unlisted(kept) => return Ok(BlobCollection::Awaits { kept }),
        };
        let inner = std::sync::Arc::clone(&self.inner);
        let mut candidates = tokio::task::spawn_blocking(move || {
            inner.with_reader(|conn| crate::blob_owners::protect_owned(conn, &mut protected))?;
            unclaimed(&inner.blob_dir, &protected)
        })
        .await
        .map_err(StorageError::Task)??;
        if candidates.is_empty() {
            return Ok(BlobCollection::Removed(0));
        }
        let (seen, candidates) = self
            .scan(move |conn| {
                let snapshot = conn.unchecked_transaction().at("begin a read snapshot")?;
                let seen = crate::read::max_seq(&snapshot)?;
                let referenced = referenced_since(&snapshot, 0)?;
                snapshot.commit().at("end the read snapshot")?;
                candidates.retain(|candidate| !referenced.contains(&candidate.hash));
                Ok::<_, StorageError>((seen, candidates))
            })
            .await?;
        if candidates.is_empty() {
            return Ok(BlobCollection::Removed(0));
        }
        let inner = std::sync::Arc::clone(&self.inner);
        self.write(move |tx| {
            let referenced = referenced_since(tx, seen)?;
            let _generation = inner.lock_blobs()?;
            Ok(BlobCollection::Removed(remove_unreferenced(
                candidates,
                &referenced,
            )))
        })
        .await
    }
}

impl Inner {
    fn lock_blobs(&self) -> Result<fs::File> {
        use fs2::FileExt as _;
        let lock = self.blob_dir.with_extension("lock");
        let file = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&lock)
            .map_err(io("open the blob lock", &lock))?;
        file.lock_exclusive()
            .map_err(io("lock the blobs with", &lock))?;
        Ok(file)
    }
}

fn referenced_since(
    conn: &rusqlite::Connection,
    seq: artisan_api::Seq,
) -> Result<HashSet<String>, StorageError> {
    let mut hashes = HashSet::new();
    let mut statement = conn
        .prepare_cached(include_str!("sql/blobs/referenced.sql"))
        .at("blobs/referenced.sql")?;
    for hash in statement
        .query_map([seq], |row| row.get::<_, Option<String>>(0))
        .at("blobs/referenced.sql")?
    {
        if let Some(hash) = hash.at("blobs/referenced.sql")?
            && BlobHash(hash.clone()).is_valid()
        {
            hashes.insert(hash);
        }
    }
    Ok(hashes)
}

struct Candidate {
    hash: String,
    path: PathBuf,
}

fn unclaimed(dir: &Path, protected: &HashSet<String>) -> Result<Vec<Candidate>> {
    let cutoff = SystemTime::now() - GC_MIN_AGE;
    let mut candidates = Vec::new();
    for shard in fs::read_dir(dir).map_err(io("list", dir))? {
        let shard = shard.map_err(io("list", dir))?.path();
        if !shard.is_dir() {
            continue;
        }
        for file in fs::read_dir(&shard).map_err(io("list", &shard))? {
            let file = file.map_err(io("list", &shard))?;
            let name = file.file_name();
            let name = name.to_string_lossy();
            let hash = name.strip_suffix(".webp").unwrap_or(&name);
            if protected.contains(hash) {
                continue;
            }
            let modified = file
                .metadata()
                .and_then(|metadata| metadata.modified())
                .map_err(io("read the age of", &file.path()))?;
            if modified <= cutoff {
                candidates.push(Candidate {
                    hash: hash.to_owned(),
                    path: file.path(),
                });
            }
        }
    }
    Ok(candidates)
}

fn remove_unreferenced(candidates: Vec<Candidate>, referenced: &HashSet<String>) -> usize {
    let cutoff = SystemTime::now() - GC_MIN_AGE;
    let mut removed = 0;
    for candidate in candidates {
        if referenced.contains(&candidate.hash) {
            continue;
        }
        match fs::metadata(&candidate.path).and_then(|metadata| metadata.modified()) {
            Ok(modified) if modified <= cutoff => {}
            Ok(_) => continue,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => {
                tracing::warn!(path = %candidate.path.display(), %error, "read the age of an unreferenced blob");
                continue;
            }
        }
        match fs::remove_file(&candidate.path) {
            Ok(()) => removed += 1,
            Err(error) => {
                tracing::warn!(path = %candidate.path.display(), %error, "remove unreferenced blob");
            }
        }
    }
    removed
}

fn is_webp(bytes: &[u8]) -> bool {
    bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP"
}

fn to_webp(bytes: Vec<u8>) -> Result<Vec<u8>> {
    use image::ImageDecoder as _;
    if bytes.len() > MAX_BLOB_BYTES {
        return Err(BlobRejected::TooLarge { bytes: bytes.len() }.into());
    }
    let mut reader = image::ImageReader::new(std::io::Cursor::new(&bytes))
        .with_guessed_format()
        .map_err(|source| BlobFailure::Image(image::ImageError::IoError(source)))?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    let decoder = reader.into_decoder().map_err(BlobFailure::Image)?;
    let (width, height) = decoder.dimensions();
    if u64::from(width) * u64::from(height) > MAX_IMAGE_PIXELS {
        return Err(BlobFailure::TooManyPixels { width, height });
    }
    if is_webp(&bytes) {
        drop(decoder);
        return Ok(bytes);
    }
    let image = image::DynamicImage::from_decoder(decoder).map_err(BlobFailure::Image)?;
    encode_image(image)
}

pub(crate) fn encode_webp(
    image: image::DynamicImage,
    config: &webp::WebPConfig,
) -> std::result::Result<Vec<u8>, webp::WebPEncodingError> {
    let (width, height) = (image.width(), image.height());
    if image.color().has_alpha() {
        let rgba = image.into_rgba8();
        webp::Encoder::from_rgba(&rgba, width, height)
            .encode_advanced(config)
            .map(|memory| memory.to_vec())
    } else {
        let rgb = image.into_rgb8();
        webp::Encoder::from_rgb(&rgb, width, height)
            .encode_advanced(config)
            .map(|memory| memory.to_vec())
    }
}

fn encode_image(image: image::DynamicImage) -> Result<Vec<u8>> {
    let (width, height) = (image.width(), image.height());
    let mut config = webp::WebPConfig::new().map_err(|()| BlobFailure::WebPEncoder)?;
    config.quality = WEBP_QUALITY;
    config.use_sharp_yuv = 1;
    let encoded = encode_webp(image, &config);
    encoded.map_err(|error| BlobFailure::WebPEncode {
        width,
        height,
        error,
    })
}

#[cfg(test)]
#[path = "../tests/blobs/unit.rs"]
mod tests;
