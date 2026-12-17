use crate::core::delivery::Delivery;
use crate::core::{Core, DesktopFileError, HostId, runtime};
use crate::ui::rich::actions::OpenReference;
use aqua::mailbox::Mailbox;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};

#[derive(Debug, thiserror::Error)]
pub(crate) enum RevealError {
    #[error("The link to {path} belongs to no thread")]
    NoThread { path: String },
    #[error("{path} is on a Forge that isn't connected")]
    HostGone { path: String, host: HostId },
    #[error(transparent)]
    Locate(#[from] DesktopFileError),
    #[error("{path} doesn't exist anymore")]
    Missing { path: String },
    #[error("{path} couldn't be read")]
    Read {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[cfg(windows)]
    #[error("Explorer couldn't open {path}")]
    Open {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[cfg(not(any(windows, target_arch = "wasm32")))]
    #[error("The file manager couldn't open {path}")]
    Open {
        path: String,
        #[source]
        source: aqua::prelude::OpenError,
    },
    #[cfg(target_arch = "wasm32")]
    #[error("A browser can't open {path} in a folder")]
    Browser { path: String },
}

impl RevealError {
    pub(crate) fn path(&self) -> &str {
        match self {
            Self::NoThread { path }
            | Self::HostGone { path, .. }
            | Self::Missing { path }
            | Self::Read { path, .. } => path,
            Self::Locate(error) => error.path(),
            #[cfg(not(target_arch = "wasm32"))]
            Self::Open { path, .. } => path,
            #[cfg(target_arch = "wasm32")]
            Self::Browser { path } => path,
        }
    }
}

pub(crate) struct Reveals {
    failures: Delivery<RevealError>,
}

impl Default for Reveals {
    fn default() -> Self {
        Self {
            failures: Delivery::new(NonZeroUsize::MIN),
        }
    }
}

impl Reveals {
    pub(crate) fn wake_mailbox(&self) -> Option<&Mailbox<()>> {
        self.failures.wake_mailbox()
    }

    pub(crate) fn drain(&mut self) -> Vec<RevealError> {
        self.failures.drain()
    }

    pub(crate) fn open(&self, core: &Core, reference: &OpenReference) -> Result<(), RevealError> {
        let file = locate(core, reference)?;
        let path = reference.path.clone();
        let failures = self.failures.sender();
        runtime::runtime().spawn(async move {
            match runtime::spawn_blocking(move || reveal(path, &file)).await {
                Ok(Ok(())) => {}
                Ok(Err(error)) => failures.offer(error).await,
                Err(error) => tracing::error!(%error, "the task showing a linked file stopped"),
            }
        });
        Ok(())
    }
}

fn locate(core: &Core, reference: &OpenReference) -> Result<PathBuf, RevealError> {
    let path = &reference.path;
    let scope = reference
        .scope
        .as_ref()
        .ok_or_else(|| RevealError::NoThread { path: path.clone() })?;
    let (config, data) = core
        .hosts()
        .find(|(config, _)| config.id.0 == scope.host)
        .ok_or_else(|| RevealError::HostGone {
            path: path.clone(),
            host: HostId(scope.host.clone()),
        })?;
    let project = data
        .threads
        .get(&scope.thread)
        .and_then(|thread| data.projects.get(&thread.project_id))
        .map(|project| project.path.as_str());
    Ok(config.desktop_file(project, path)?)
}

fn reveal(path: String, file: &Path) -> Result<(), RevealError> {
    let file = existing(&path, file)?;
    show(path, &file)
}

fn existing(path: &str, file: &Path) -> Result<PathBuf, RevealError> {
    for candidate in std::iter::once(file.to_owned()).chain(percent_decoded(file)) {
        match std::fs::symlink_metadata(&candidate) {
            Ok(_) => return Ok(candidate),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(source) => {
                return Err(RevealError::Read {
                    path: path.to_owned(),
                    source,
                });
            }
        }
    }
    Err(RevealError::Missing {
        path: path.to_owned(),
    })
}

fn percent_decoded(file: &Path) -> Option<PathBuf> {
    let written = file.to_str()?;
    match percent_encoding::percent_decode_str(written).decode_utf8() {
        Ok(decoded) if decoded != written => Some(PathBuf::from(decoded.into_owned())),
        Ok(_) | Err(std::str::Utf8Error { .. }) => None,
    }
}

#[cfg(windows)]
fn with_native_separators(file: &Path) -> PathBuf {
    file.components().collect()
}

#[cfg(windows)]
fn show(path: String, file: &Path) -> Result<(), RevealError> {
    std::process::Command::new("explorer.exe")
        .arg("/select,")
        .arg(with_native_separators(file))
        .spawn()
        .map(drop)
        .map_err(|source| RevealError::Open { path, source })
}

#[cfg(not(any(windows, target_arch = "wasm32")))]
fn show(path: String, file: &Path) -> Result<(), RevealError> {
    aqua::prelude::OpenTarget::reveal(file)
        .and_then(|target| target.execute())
        .map_err(|source| RevealError::Open { path, source })
}

#[cfg(target_arch = "wasm32")]
fn show(path: String, _file: &Path) -> Result<(), RevealError> {
    Err(RevealError::Browser { path })
}

#[cfg(test)]
#[path = "../../tests/shell/reveal_files.rs"]
mod tests;
