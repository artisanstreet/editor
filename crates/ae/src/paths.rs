use artisan_paths::{App, RootError};
use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
#[error("find where {} lives", app.display_name())]
pub(crate) struct LocateError {
    pub app: App,
    #[source]
    pub source: Box<RootError>,
}

impl LocateError {
    pub(crate) fn new(app: App, source: impl Into<RootError>) -> Self {
        Self {
            app,
            source: Box::new(source.into()),
        }
    }
}

pub(crate) fn binary(app: App) -> Result<PathBuf, LocateError> {
    app.binary().map_err(|source| LocateError::new(app, source))
}

pub(crate) fn launcher(app: App) -> Result<PathBuf, LocateError> {
    app.launcher()
        .map_err(|source| LocateError::new(app, source))
}

pub(crate) fn dir(app: App) -> Result<PathBuf, LocateError> {
    app.dir().map_err(|source| LocateError::new(app, source))
}

pub(crate) fn install_dir(app: App) -> Result<PathBuf, LocateError> {
    app.install_dir()
        .map_err(|source| LocateError::new(app, source))
}

pub(crate) fn layout(app: App) -> Result<artisan_paths::Paths, LocateError> {
    app.paths().map_err(|source| LocateError::new(app, source))
}

pub(crate) fn data(app: App) -> Result<PathBuf, LocateError> {
    app.data().map_err(|source| LocateError::new(app, source))
}

pub(crate) fn legacy_dir(app: App) -> Result<PathBuf, LocateError> {
    let data = data(app)?;
    Ok(data
        .parent()
        .expect("invariant: each Artisan data directory is under its app directory")
        .to_owned())
}
