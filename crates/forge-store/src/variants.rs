use crate::Store;
use crate::error::operation_error;
use artisan_api::{BlobHash, Edge};
use image::{DynamicImage, ImageDecoder as _, ImageError, ImageFormat};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

const WEBP_QUALITY: f32 = 85.0;
const MAX_SIDE: u32 = 16_384;
const MAX_DECODED_BYTES: u64 = 256 * 1024 * 1024;
const MAX_AGE: Duration = Duration::from_hours(14 * 24);
const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImageVariant {
    Original(Vec<u8>),
    Webp(Vec<u8>),
}

#[derive(Debug, thiserror::Error)]
pub enum VariantFailure {
    #[error("{step} {}", path.display())]
    Io {
        step: &'static str,
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("start the WebP encoder")]
    WebPEncoder,
    #[error("encode a {width}x{height} WebP: {error:?}")]
    WebPEncode {
        width: u32,
        height: u32,
        error: webp::WebPEncodingError,
    },
    #[error("run the image copy task")]
    Task(#[source] tokio::task::JoinError),
}

fn io(step: &'static str, path: &Path) -> impl FnOnce(std::io::Error) -> VariantFailure {
    let path = path.to_path_buf();
    move |source| VariantFailure::Io { step, path, source }
}

operation_error!(
    BlobVariantError(VariantFailure),
    "make the {edge}px copy of blob {hash}",
    hash: BlobHash,
    edge: Edge,
);
operation_error!(
    ImageVariantError(VariantFailure),
    "make the {edge}px copy of a {bytes}-byte image",
    bytes: usize,
    edge: Edge,
);
operation_error!(
    CollectVariantsError(VariantFailure),
    "collect old image copies"
);

enum Kept {
    Fits { width: u32, height: u32 },
    Animated,
    Unsupported,
    TooLarge(ImageError),
    Undecodable(ImageError),
}

impl std::fmt::Display for Kept {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Fits { width, height } => write!(f, "it is already {width}x{height}"),
            Self::Animated => f.write_str("it may be animated"),
            Self::Unsupported => f.write_str("Forge can't resize this format"),
            Self::TooLarge(error) => write!(f, "it is too large to decode: {error}"),
            Self::Undecodable(error) => write!(f, "it doesn't decode: {error}"),
        }
    }
}

enum Lookup<T> {
    Served(ImageVariant),
    Make(T),
}

enum Plan {
    Keep(Kept),
    Resize(DynamicImage),
}

fn cache_path(dir: &Path, key: &str, edge: Edge) -> PathBuf {
    dir.join(key.split_at(2).0)
        .join(format!("{key}-{edge}"))
        .with_extension("webp")
}

fn read_cached(path: &Path) -> Result<Option<Vec<u8>>, VariantFailure> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(io("read image copy", path)(error)),
    }
}

fn keep_copy(path: &Path, bytes: &[u8]) -> Result<(), VariantFailure> {
    let shard = path
        .parent()
        .expect("invariant: an image copy sits in its shard folder");
    fs::create_dir_all(shard).map_err(io("create image copy shard", shard))?;
    let mut temporary =
        tempfile::NamedTempFile::new_in(shard).map_err(io("create an image copy in", shard))?;
    temporary
        .write_all(bytes)
        .map_err(io("write image copy", path))?;
    temporary
        .persist(path)
        .map(drop)
        .map_err(|error| io("name image copy", path)(error.error))
}

fn animated(bytes: &[u8]) -> bool {
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return true;
    }
    if bytes.starts_with(b"RIFF") && bytes.get(8..16) == Some(b"WEBPVP8X") {
        return bytes.get(20).is_some_and(|flags| flags & 0x02 != 0);
    }
    if let Some(mut chunks) = bytes.strip_prefix(PNG_SIGNATURE) {
        while let (Some(length), Some(kind)) = (chunks.get(..4), chunks.get(4..8)) {
            match kind {
                b"acTL" => return true,
                b"IDAT" | b"IEND" => return false,
                _ => {}
            }
            let length = u32::from_be_bytes([length[0], length[1], length[2], length[3]]);
            let skip =
                usize::try_from(length).map_or(usize::MAX, |length| length.saturating_add(12));
            match chunks.get(skip..) {
                Some(next) => chunks = next,
                None => return false,
            }
        }
    }
    false
}

fn resizable(bytes: &[u8]) -> Option<ImageFormat> {
    match image::guess_format(bytes) {
        Ok(format @ (ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP))
            if !animated(bytes) =>
        {
            Some(format)
        }
        Ok(_) | Err(_) => None,
    }
}

fn kept(error: ImageError) -> Kept {
    match error {
        ImageError::Limits(_) => Kept::TooLarge(error),
        ImageError::Unsupported(_) => Kept::Unsupported,
        ImageError::Decoding(_)
        | ImageError::Encoding(_)
        | ImageError::Parameter(_)
        | ImageError::IoError(_) => Kept::Undecodable(error),
    }
}

fn plan(bytes: &[u8], edge: Edge) -> Plan {
    let Some(format) = resizable(bytes) else {
        return Plan::Keep(if animated(bytes) {
            Kept::Animated
        } else {
            Kept::Unsupported
        });
    };
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes));
    reader.set_format(format);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(MAX_DECODED_BYTES);
    reader.limits(limits);
    let decoded = reader.into_decoder().and_then(|mut decoder| {
        let (width, height) = decoder.dimensions();
        if width.max(height) <= edge.pixels() {
            return Ok(Plan::Keep(Kept::Fits { width, height }));
        }
        let orientation = decoder.orientation()?;
        let mut image = DynamicImage::from_decoder(decoder)?;
        image.apply_orientation(orientation);
        Ok(Plan::Resize(image))
    });
    decoded.unwrap_or_else(|error| Plan::Keep(kept(error)))
}

fn encode(image: &DynamicImage) -> Result<Vec<u8>, VariantFailure> {
    let (width, height) = (image.width(), image.height());
    let mut config = webp::WebPConfig::new().map_err(|()| VariantFailure::WebPEncoder)?;
    config.quality = WEBP_QUALITY;
    config.use_sharp_yuv = 1;
    let encoded = if image.color().has_alpha() {
        let rgba = image.to_rgba8();
        webp::Encoder::from_rgba(&rgba, width, height)
            .encode_advanced(&config)
            .map(|memory| memory.to_vec())
    } else {
        let rgb = image.to_rgb8();
        webp::Encoder::from_rgb(&rgb, width, height)
            .encode_advanced(&config)
            .map(|memory| memory.to_vec())
    };
    encoded.map_err(|error| VariantFailure::WebPEncode {
        width,
        height,
        error,
    })
}

fn produce(bytes: Vec<u8>, copy: &Path, edge: Edge) -> ImageVariant {
    match plan(&bytes, edge) {
        Plan::Keep(kept) => {
            tracing::debug!(%edge, bytes = bytes.len(), %kept, "serve the original image");
            ImageVariant::Original(bytes)
        }
        Plan::Resize(image) => {
            let resized = image.resize(
                edge.pixels(),
                edge.pixels(),
                image::imageops::FilterType::CatmullRom,
            );
            drop(image);
            match encode(&resized) {
                Ok(webp) => {
                    if let Err(error) = keep_copy(copy, &webp) {
                        tracing::warn!(%edge, "keep the image copy: {}", diagnostics::chain(&error));
                    }
                    ImageVariant::Webp(webp)
                }
                Err(error) => {
                    tracing::warn!(
                        %edge,
                        bytes = bytes.len(),
                        "serve the original image: {}",
                        diagnostics::chain(&error)
                    );
                    ImageVariant::Original(bytes)
                }
            }
        }
    }
}

fn collect(dir: &Path) -> Result<usize, VariantFailure> {
    let cutoff = SystemTime::now() - MAX_AGE;
    let shards = match fs::read_dir(dir) {
        Ok(shards) => shards,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(io("list", dir)(error)),
    };
    let mut removed = 0;
    for shard in shards {
        let shard = shard.map_err(io("list", dir))?.path();
        if !shard.is_dir() {
            continue;
        }
        for copy in fs::read_dir(&shard).map_err(io("list", &shard))? {
            let copy = copy.map_err(io("list", &shard))?.path();
            let modified = fs::metadata(&copy)
                .and_then(|metadata| metadata.modified())
                .map_err(io("read the age of", &copy))?;
            if modified <= cutoff {
                fs::remove_file(&copy).map_err(io("remove old image copy", &copy))?;
                removed += 1;
            }
        }
    }
    Ok(removed)
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, VariantFailure> + Send + 'static,
) -> Result<T, VariantFailure> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(VariantFailure::Task)?
}

impl Store {
    async fn variant_slot(&self) -> tokio::sync::OwnedSemaphorePermit {
        std::sync::Arc::clone(&self.inner.variant_slots)
            .acquire_owned()
            .await
            .expect("invariant: the image copy slots are never closed")
    }

    pub async fn blob_variant(
        &self,
        hash: &BlobHash,
        edge: Edge,
    ) -> Result<Option<ImageVariant>, BlobVariantError> {
        let failed = |cause| BlobVariantError {
            hash: hash.clone(),
            edge,
            cause: Box::new(cause),
        };
        let Some(source) = crate::blobs::path(&self.inner.blob_dir, hash) else {
            return Ok(None);
        };
        let copy = cache_path(&self.inner.variant_dir, hash.as_str(), edge);
        let (found, lookup) = (source.clone(), copy.clone());
        let looked_up = blocking(move || {
            if !found.is_file() {
                return Ok(None);
            }
            Ok(Some(match read_cached(&lookup)? {
                Some(cached) => Lookup::Served(ImageVariant::Webp(cached)),
                None => Lookup::Make(()),
            }))
        })
        .await
        .map_err(failed)?;
        match looked_up {
            None => return Ok(None),
            Some(Lookup::Served(served)) => return Ok(Some(served)),
            Some(Lookup::Make(())) => {}
        }
        let _slot = self.variant_slot().await;
        blocking(move || match fs::read(&source) {
            Ok(bytes) => Ok(Some(produce(bytes, &copy, edge))),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(io("read blob", &source)(error)),
        })
        .await
        .map_err(failed)
    }

    pub async fn image_variant(
        &self,
        bytes: Vec<u8>,
        edge: Edge,
    ) -> Result<ImageVariant, ImageVariantError> {
        let length = bytes.len();
        let failed = |cause| ImageVariantError {
            bytes: length,
            edge,
            cause: Box::new(cause),
        };
        let dir = self.inner.variant_dir.clone();
        let looked_up = blocking(move || {
            if resizable(&bytes).is_none() {
                return Ok(Lookup::Served(ImageVariant::Original(bytes)));
            }
            let copy = cache_path(&dir, &hex::encode(Sha256::digest(&bytes)), edge);
            Ok(match read_cached(&copy)? {
                Some(cached) => Lookup::Served(ImageVariant::Webp(cached)),
                None => Lookup::Make((bytes, copy)),
            })
        })
        .await
        .map_err(failed)?;
        let (bytes, copy) = match looked_up {
            Lookup::Make(missing) => missing,
            Lookup::Served(served) => return Ok(served),
        };
        let _slot = self.variant_slot().await;
        blocking(move || Ok(produce(bytes, &copy, edge)))
            .await
            .map_err(failed)
    }

    pub async fn gc_image_variants(&self) -> Result<usize, CollectVariantsError> {
        let dir = self.inner.variant_dir.clone();
        blocking(move || collect(&dir))
            .await
            .map_err(|cause| CollectVariantsError {
                cause: Box::new(cause),
            })
    }
}
