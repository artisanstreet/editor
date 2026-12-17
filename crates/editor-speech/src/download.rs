use crate::{Model, ModelId};
use sha2::{Digest, Sha256};
use std::{
    io,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::io::AsyncWriteExt;

#[derive(Debug, thiserror::Error)]
pub enum DownloadError {
    #[error("Cannot locate editor storage")]
    Root(#[source] artisan_paths::RootError),
    #[error("Cannot create model directory {path}")]
    Directory {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("Cannot check free space at {path}")]
    Space {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("Cannot inspect {path}")]
    Inspect {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("Not enough free space for {model:?}")]
    Full {
        model: ModelId,
        available: u64,
        required: u64,
    },
    #[error("Cannot resolve download for {model:?}")]
    Referral {
        model: ModelId,
        #[source]
        source: reqwest::Error,
    },
    #[error("Invalid model referral for {model:?}")]
    Invalid {
        model: ModelId,
        #[source]
        source: serde_json::Error,
    },
    #[error("Cannot parse model address for {model:?}")]
    Address {
        model: ModelId,
        #[source]
        source: url::ParseError,
    },
    #[error("Unsafe download address for {model:?}")]
    Unsafe { model: ModelId },
    #[error("Model referral for {model:?} is too large")]
    Oversize { model: ModelId },
    #[error("Cannot download {model:?}")]
    Network {
        model: ModelId,
        #[source]
        source: reqwest::Error,
    },
    #[error("Cannot write {path}")]
    Write {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("Unexpected size for {model:?}: received {received} of {expected} bytes")]
    Size {
        model: ModelId,
        received: u64,
        expected: u64,
    },
    #[error("Checksum mismatch for {model:?}")]
    Checksum { model: ModelId },
    #[error("Cannot install {path}")]
    Install {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum RemoveError {
    #[error("Cannot locate {model:?}")]
    Locate {
        model: ModelId,
        #[source]
        source: DownloadError,
    },
    #[error("Cannot delete {model:?} at {path}")]
    Delete {
        model: ModelId,
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

fn directory() -> Result<PathBuf, DownloadError> {
    artisan_paths::App::Editor
        .data()
        .map(|p| p.join("speech"))
        .map_err(DownloadError::Root)
}

#[derive(Debug, Default)]
pub struct Capacity {
    pub memory: Option<u64>,
    pub space: Option<u64>,
}

impl Capacity {
    pub fn probe() -> Result<Self, DownloadError> {
        let mut system = sysinfo::System::new();
        system.refresh_memory();
        let memory = system.total_memory();
        let path = directory()?;
        let parent = path.ancestors().find(|p| p.is_dir()).unwrap_or(&path);
        let space = fs2::available_space(parent).map_err(|source| DownloadError::Space {
            path: parent.to_owned(),
            source,
        })?;
        Ok(Self {
            memory: (memory > 0).then_some(memory),
            space: Some(space),
        })
    }

    #[must_use]
    pub fn fits(&self, model: Model, installed: bool) -> bool {
        self.memory.is_none_or(|bytes| bytes >= model.bytes)
            && (installed || self.space.is_none_or(|bytes| bytes >= model.bytes))
    }
}

pub fn model_path(model: Model) -> Result<PathBuf, DownloadError> {
    Ok(directory()?.join(model.file))
}

pub fn installed(model: Model) -> Result<bool, DownloadError> {
    let path = model_path(model)?;
    match std::fs::metadata(&path) {
        Ok(meta) => Ok(meta.is_file() && meta.len() == model.bytes),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(source) => Err(DownloadError::Inspect { path, source }),
    }
}

pub async fn remove(model: Model) -> Result<(), RemoveError> {
    let folder = directory().map_err(|source| RemoveError::Locate {
        model: model.id,
        source,
    })?;
    discard(model, &folder).await
}

pub async fn discard(model: Model, folder: &Path) -> Result<(), RemoveError> {
    let path = folder.join(model.file);
    match tokio::fs::remove_file(&path).await {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(RemoveError::Delete {
            model: model.id,
            path,
            source,
        }),
    }
}

#[derive(serde::Deserialize)]
struct Referral {
    url: String,
}

pub fn target(model: ModelId, body: &[u8]) -> Result<reqwest::Url, DownloadError> {
    let referral: Referral =
        serde_json::from_slice(body).map_err(|source| DownloadError::Invalid { model, source })?;
    match reqwest::Url::parse(&referral.url) {
        Ok(url)
            if url.scheme() == "https"
                && url.username().is_empty()
                && url.password().is_none()
                && url.fragment().is_none() =>
        {
            Ok(url)
        }
        Ok(_) => Err(DownloadError::Unsafe { model }),
        Err(source) => Err(DownloadError::Address { model, source }),
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Source {
    Artisan,
    Publisher,
}

fn publisher(model: ModelId) -> reqwest::Url {
    let url = match model {
        ModelId::CohereNano => {
            "https://huggingface.co/handy-computer/cohere-transcribe-2.0-nano-gguf/resolve/e964315c3683c5c767418452ccce0819f455ac11/cohere-transcribe-2.0-nano-Q8_0.gguf?download=true"
        }
        ModelId::ParakeetUltra => {
            "https://huggingface.co/handy-computer/parakeet-ultra-gguf/resolve/a1539be1b849ea7463b88343e5277b373d0c4ea9/parakeet-ultra-Q8_0.gguf?download=true"
        }
        ModelId::WhisperLargeV3Turbo => {
            "https://huggingface.co/handy-computer/whisper-large-v3-turbo-gguf/resolve/18ada752005f5fddef499256f9a458d0b37a203a/whisper-large-v3-turbo-Q8_0.gguf?download=true"
        }
    };
    reqwest::Url::parse(url).expect("invariant: model publisher URLs are valid")
}

async fn resolve(client: &reqwest::Client, model: Model) -> Result<reqwest::Url, DownloadError> {
    let failure = |source: reqwest::Error| DownloadError::Referral {
        model: model.id,
        source: source.without_url(),
    };
    let url = format!("https://cdn.artisan.st/refer/{}", model.slug);
    let response = match client.get(url).send().await {
        Err(error) if error.is_connect() => {
            tracing::warn!(model=?model.id,%error,"CDN unreachable, using pinned Artisan referral");
            client.get(format!("https://raw.githubusercontent.com/artisanstreet/cloud/99a7235b4a4b7ec88ad333e5c017f26026c83602/apps/editor/models/{}.json",model.slug)).send().await.map_err(failure)?
        }
        result => result.map_err(failure)?,
    };
    let mut response = response.error_for_status().map_err(failure)?;
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(failure)? {
        if body.len() + chunk.len() > 4096 {
            return Err(DownloadError::Oversize { model: model.id });
        }
        body.extend_from_slice(&chunk);
    }
    target(model.id, &body)
}

pub async fn install<F: Future<Output = ()>>(
    model: Model,
    source: Source,
    progress: impl FnMut(u64) -> F,
) -> Result<(), DownloadError> {
    let folder = directory()?;
    tokio::fs::create_dir_all(&folder)
        .await
        .map_err(|source| DownloadError::Directory {
            path: folder.clone(),
            source,
        })?;
    let available = fs2::available_space(&folder).map_err(|source| DownloadError::Space {
        path: folder.clone(),
        source,
    })?;
    if available < model.bytes {
        return Err(DownloadError::Full {
            model: model.id,
            available,
            required: model.bytes,
        });
    }
    let network = |source: reqwest::Error| DownloadError::Network {
        model: model.id,
        source: source.without_url(),
    };
    let client = reqwest::Client::builder()
        .https_only(true)
        .connect_timeout(Duration::from_secs(20))
        .read_timeout(Duration::from_secs(60))
        .build()
        .map_err(network)?;
    let url = match source {
        Source::Artisan => resolve(&client, model).await?,
        Source::Publisher => publisher(model.id),
    };
    let response = client
        .get(url)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(network)?;
    store(model, folder, response, progress).await
}

pub async fn store<F: Future<Output = ()>>(
    model: Model,
    folder: PathBuf,
    mut response: reqwest::Response,
    mut progress: impl FnMut(u64) -> F,
) -> Result<(), DownloadError> {
    let path = folder.join(model.file);
    let write = |source| DownloadError::Write {
        path: path.clone(),
        source,
    };
    let network = |source: reqwest::Error| DownloadError::Network {
        model: model.id,
        source: source.without_url(),
    };
    let (file, temp) = tempfile::NamedTempFile::new_in(&folder)
        .map_err(write)?
        .into_parts();
    let mut output =
        tokio::io::BufWriter::with_capacity(256 * 1024, tokio::fs::File::from_std(file));
    let mut checksum = Sha256::new();
    let mut received = 0;
    let mut reported = 0;
    while let Some(chunk) = response.chunk().await.map_err(network)? {
        received += chunk.len() as u64;
        if received > model.bytes {
            break;
        }
        output.write_all(&chunk).await.map_err(write)?;
        checksum.update(&chunk);
        let percent = received * 100 / model.bytes;
        if percent > reported {
            progress(percent).await;
            reported = percent;
        }
    }
    if received != model.bytes {
        return Err(DownloadError::Size {
            model: model.id,
            received,
            expected: model.bytes,
        });
    }
    if hex::encode(checksum.finalize()) != model.sha256 {
        return Err(DownloadError::Checksum { model: model.id });
    }
    output.flush().await.map_err(write)?;
    output.get_ref().sync_all().await.map_err(write)?;
    drop(output);
    temp.persist(&path).map_err(|error| DownloadError::Install {
        path,
        source: error.error,
    })
}
