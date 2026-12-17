use crate::core::{Core, DesktopFileError, HostId};
use crate::ui::rich::actions::OpenReference;
use std::path::Path;

#[derive(Debug, thiserror::Error)]
pub(crate) enum RevealError {
    #[error("the link to {path} belongs to no thread")]
    NoThread { path: String },
    #[error("{path} is on a Forge that isn't connected")]
    HostGone { path: String, host: HostId },
    #[error(transparent)]
    Locate(#[from] DesktopFileError),
    #[cfg(windows)]
    #[error("Explorer couldn't open {path}")]
    Open {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[cfg(not(any(windows, target_arch = "wasm32")))]
    #[error("the file manager couldn't open {path}")]
    Open {
        path: String,
        #[source]
        source: aqua::prelude::OpenError,
    },
    #[cfg(target_arch = "wasm32")]
    #[error("a browser can't open {path} in a folder")]
    Browser { path: String },
}

impl RevealError {
    pub(crate) fn path(&self) -> &str {
        match self {
            Self::NoThread { path } | Self::HostGone { path, .. } => path,
            Self::Locate(error) => error.path(),
            #[cfg(not(target_arch = "wasm32"))]
            Self::Open { path, .. } => path,
            #[cfg(target_arch = "wasm32")]
            Self::Browser { path } => path,
        }
    }
}

pub(crate) fn reveal(core: &Core, reference: &OpenReference) -> Result<(), RevealError> {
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
    show(&config.desktop_file(project, path)?)
}

#[cfg(windows)]
fn show(file: &Path) -> Result<(), RevealError> {
    std::process::Command::new("explorer.exe")
        .arg("/select,")
        .arg(file)
        .spawn()
        .map(drop)
        .map_err(|source| RevealError::Open {
            path: file.display().to_string(),
            source,
        })
}

#[cfg(not(any(windows, target_arch = "wasm32")))]
fn show(file: &Path) -> Result<(), RevealError> {
    aqua::prelude::OpenTarget::reveal(file)
        .and_then(|target| target.execute())
        .map_err(|source| RevealError::Open {
            path: file.display().to_string(),
            source,
        })
}

#[cfg(target_arch = "wasm32")]
fn show(file: &Path) -> Result<(), RevealError> {
    Err(RevealError::Browser {
        path: file.display().to_string(),
    })
}
