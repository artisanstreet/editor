use std::io::Write as _;
use std::path::{Path, PathBuf};

#[derive(Debug, thiserror::Error)]
pub enum PrivateFileError {
    #[error("creating the private folder {path}")]
    CreateFolder {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("restricting {path} to this user")]
    Restrict {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("writing the private file {path}")]
    Write {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("replacing the private file {path}")]
    Replace {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("the private file {path} has no folder")]
    NoFolder { path: PathBuf },
}

pub fn create_directories(path: &Path) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, FOLDER_MODE);
    builder.create(path)
}

pub fn create_folder(path: &Path) -> Result<(), PrivateFileError> {
    create_directories(path).map_err(|source| PrivateFileError::CreateFolder {
        path: path.to_path_buf(),
        source,
    })?;
    restrict(path, FOLDER_MODE)
}

pub fn restrict_file(path: &Path) -> Result<(), PrivateFileError> {
    restrict(path, FILE_MODE)
}

pub fn write_file(path: &Path, contents: &[u8]) -> Result<(), PrivateFileError> {
    let folder = path
        .parent()
        .filter(|folder| !folder.as_os_str().is_empty())
        .ok_or_else(|| PrivateFileError::NoFolder {
            path: path.to_path_buf(),
        })?;
    create_folder(folder)?;
    let failed = |source| PrivateFileError::Write {
        path: path.to_path_buf(),
        source,
    };
    let mut temporary = tempfile::NamedTempFile::new_in(folder).map_err(failed)?;
    restrict_file(temporary.path())?;
    temporary.write_all(contents).map_err(failed)?;
    temporary.as_file().sync_all().map_err(failed)?;
    temporary
        .persist(path)
        .map_err(|error| PrivateFileError::Replace {
            path: path.to_path_buf(),
            source: error.error,
        })?;
    Ok(())
}

const FOLDER_MODE: u32 = 0o700;
const FILE_MODE: u32 = 0o600;

#[cfg(unix)]
fn restrict(path: &Path, mode: u32) -> Result<(), PrivateFileError> {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).map_err(|source| {
        PrivateFileError::Restrict {
            path: path.to_path_buf(),
            source,
        }
    })
}

#[cfg(not(unix))]
#[expect(
    clippy::unnecessary_wraps,
    reason = "Windows keeps per-user ACLs on the profile folder Artisan's data lives in"
)]
fn restrict(_path: &Path, _mode: u32) -> Result<(), PrivateFileError> {
    Ok(())
}

#[cfg(test)]
#[path = "../tests/paths/private.rs"]
mod tests;
