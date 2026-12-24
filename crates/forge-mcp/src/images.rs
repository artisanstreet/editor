use crate::server::Failure;
use artisan_api::{BlobHash, MAX_MESSAGE_IMAGES};
use forge_runs::Hub;
use forge_store::{BlobFailure, ImageTarget, MAX_BLOB_BYTES};
use std::path::{Path, PathBuf};

#[derive(Debug, thiserror::Error)]
pub enum AttachError {
    #[error("{count} images are attached; a message takes at most {MAX_MESSAGE_IMAGES}")]
    TooMany { count: usize },
    #[error("{} is not an absolute path", path.display())]
    Relative { path: PathBuf },
    #[error("read the image {}", path.display())]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("{} is not a file", path.display())]
    NotAFile { path: PathBuf },
    #[error("{} is {bytes} bytes; an attached image is at most {MAX_BLOB_BYTES} bytes", path.display())]
    TooLarge { path: PathBuf, bytes: u64 },
    #[error(transparent)]
    Store(#[from] forge_store::PutImageFileError),
}

impl AttachError {
    pub(crate) fn failure(&self) -> Failure {
        match self {
            Self::TooMany { .. }
            | Self::Relative { .. }
            | Self::Read { .. }
            | Self::NotAFile { .. }
            | Self::TooLarge { .. } => Failure::Refused(diagnostics::chain(self)),
            Self::Store(error) => match &*error.cause {
                BlobFailure::Rejected(_)
                | BlobFailure::TooManyPixels { .. }
                | BlobFailure::Undecodable { .. }
                | BlobFailure::Image(_) => Failure::Refused(diagnostics::chain(self)),
                BlobFailure::WebPEncoder
                | BlobFailure::WebPEncode { .. }
                | BlobFailure::Io { .. }
                | BlobFailure::KeptImages(_)
                | BlobFailure::Storage(_) => Failure::Broken,
            },
        }
    }
}

pub(crate) async fn attach(hub: &Hub, paths: &[String]) -> Result<Vec<BlobHash>, AttachError> {
    if paths.len() > MAX_MESSAGE_IMAGES {
        return Err(AttachError::TooMany { count: paths.len() });
    }
    let mut images = Vec::with_capacity(paths.len());
    for path in paths {
        images.push(store(hub, Path::new(path)).await?);
    }
    Ok(images)
}

async fn store(hub: &Hub, path: &Path) -> Result<BlobHash, AttachError> {
    if !path.is_absolute() {
        return Err(AttachError::Relative {
            path: path.to_owned(),
        });
    }
    let read = |source| AttachError::Read {
        path: path.to_owned(),
        source,
    };
    let file = tokio::fs::File::open(path).await.map_err(read)?;
    let metadata = file.metadata().await.map_err(read)?;
    if !metadata.is_file() {
        return Err(AttachError::NotAFile {
            path: path.to_owned(),
        });
    }
    if metadata.len() > MAX_BLOB_BYTES as u64 {
        return Err(AttachError::TooLarge {
            path: path.to_owned(),
            bytes: metadata.len(),
        });
    }
    Ok(hub
        .store()
        .put_image_file(path, file.into_std().await, ImageTarget::Attached)
        .await?
        .hash)
}
