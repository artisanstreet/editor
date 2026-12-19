use crate::{App, EnvPathError, RootError, home, present};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

pub const BUNDLE: &str = "Artisan Editor.app";

pub fn bundle() -> Result<PathBuf, EnvPathError> {
    Ok(home()?.join("Applications").join(BUNDLE))
}

#[must_use]
pub fn program(bundle: &Path) -> PathBuf {
    bundle
        .join("Contents/MacOS")
        .join(App::Editor.binary_name_on("macos"))
}

#[must_use]
pub fn record(bundle: &Path) -> PathBuf {
    bundle.join("Contents/Resources/installed-editor")
}

pub fn starts(bundle: &Path, editor: &Path) -> Result<bool, RootError> {
    let inspect = |path: &Path, source| RootError::InspectInstall {
        path: path.to_owned(),
        source,
    };
    let program = program(bundle);
    match std::fs::read_link(&program) {
        Ok(target) => return Ok(target == editor),
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::InvalidInput) => {}
        Err(source) => return Err(inspect(&program, source)),
    }
    let record = record(bundle);
    match std::fs::read(&record) {
        Ok(installed) => {
            Ok(installed == editor.as_os_str().as_encoded_bytes() && present(&program)?)
        }
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            Ok(false)
        }
        Err(source) => Err(inspect(&record, source)),
    }
}

#[cfg(all(test, unix))]
#[path = "../tests/paths/launcher.rs"]
mod tests;
