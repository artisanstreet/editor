use std::sync::Arc;

#[derive(Debug, Clone)]
pub enum MediaData {
    Bytes(Arc<[u8]>),
    #[cfg(not(target_arch = "wasm32"))]
    File(Arc<tempfile::NamedTempFile>),
}

#[derive(Debug, thiserror::Error)]
pub enum CollectError {
    #[error("reserve memory for the incoming media at byte {offset}")]
    Reserve {
        offset: usize,
        #[source]
        source: std::collections::TryReserveError,
    },
    #[error("the temporary file task stopped")]
    Task(#[source] crate::core::runtime::JoinError),
    #[error("create a temporary media file")]
    Create(#[source] std::io::Error),
    #[error("write the incoming media at byte {offset}")]
    Write {
        offset: u64,
        #[source]
        source: std::io::Error,
    },
    #[error("finish writing the media file")]
    Flush(#[source] std::io::Error),
    #[error("open the downloaded media file")]
    Open(#[source] std::io::Error),
    #[error("measure the downloaded media file")]
    Measure(#[source] std::io::Error),
    #[error("the downloaded file has {size} bytes and does not fit in the address space")]
    Size {
        size: u64,
        #[source]
        source: std::num::TryFromIntError,
    },
    #[error("read the downloaded media file")]
    Read(#[source] std::io::Error),
}

impl MediaData {
    pub async fn into_bytes(self) -> Result<Arc<[u8]>, CollectError> {
        match self {
            Self::Bytes(bytes) => Ok(bytes),
            #[cfg(not(target_arch = "wasm32"))]
            Self::File(file) => crate::core::runtime::spawn_blocking(move || {
                use std::io::Read as _;
                let mut input = file.reopen().map_err(CollectError::Open)?;
                let size = input.metadata().map_err(CollectError::Measure)?.len();
                let len =
                    usize::try_from(size).map_err(|source| CollectError::Size { size, source })?;
                let mut bytes = Vec::new();
                bytes
                    .try_reserve_exact(len)
                    .map_err(|source| CollectError::Reserve { offset: 0, source })?;
                bytes.resize(len, 0);
                input.read_exact(&mut bytes).map_err(CollectError::Read)?;
                Ok(bytes.into())
            })
            .await
            .map_err(CollectError::Task)?,
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) enum Collector {
    Memory(Vec<u8>),
    File {
        output: tokio::fs::File,
        path: tempfile::TempPath,
    },
}

#[cfg(not(target_arch = "wasm32"))]
impl Collector {
    pub(crate) fn new() -> Self {
        Self::Memory(Vec::new())
    }

    pub(crate) async fn append(&mut self, offset: u64, chunk: &[u8]) -> Result<(), CollectError> {
        use tokio::io::AsyncWriteExt as _;
        if let Self::Memory(bytes) = self {
            if bytes.len().saturating_add(chunk.len()) <= artisan_api::RESOURCE_RANGE_BYTES {
                bytes
                    .try_reserve(chunk.len())
                    .map_err(|source| CollectError::Reserve {
                        offset: bytes.len(),
                        source,
                    })?;
                bytes.extend_from_slice(chunk);
                return Ok(());
            }
            let file = crate::core::runtime::spawn_blocking(tempfile::NamedTempFile::new)
                .await
                .map_err(CollectError::Task)?
                .map_err(CollectError::Create)?;
            let (file, path) = file.into_parts();
            let mut output = tokio::fs::File::from_std(file);
            output
                .write_all(bytes)
                .await
                .map_err(|source| CollectError::Write { offset: 0, source })?;
            *self = Self::File { output, path };
        }
        let Self::File { output, .. } = self else {
            unreachable!("invariant: the collector opened a file before writing byte {offset}");
        };
        output
            .write_all(chunk)
            .await
            .map_err(|source| CollectError::Write { offset, source })
    }

    pub(crate) async fn finish(self) -> Result<MediaData, CollectError> {
        use tokio::io::AsyncWriteExt as _;
        match self {
            Self::Memory(bytes) => Ok(MediaData::Bytes(bytes.into())),
            Self::File { mut output, path } => {
                output.flush().await.map_err(CollectError::Flush)?;
                Ok(MediaData::File(Arc::new(
                    tempfile::NamedTempFile::from_parts(output.into_std().await, path),
                )))
            }
        }
    }
}
