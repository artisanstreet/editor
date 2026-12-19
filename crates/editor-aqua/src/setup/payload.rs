use artisan_payload::attached::{self, Attached, ReadAttachedError, WriteAttachedError};
use artisan_payload::{Payload, WritePayloadError};
use std::path::{Path, PathBuf};

static NOTICES: Payload<'static> = artisan_payload::payload!("notices.gz");

#[derive(Debug, thiserror::Error)]
pub enum CarriedError {
    #[error("find this program")]
    CurrentExe(#[source] std::io::Error),
    #[error("look for the installer this Editor carries")]
    Read(#[source] ReadAttachedError),
}

#[derive(Debug, thiserror::Error)]
pub enum StageError {
    #[error(transparent)]
    Carried(#[from] CarriedError),
    #[error("this Editor no longer carries its installer")]
    Absent,
    #[error("create a folder for the installer")]
    Folder(#[source] std::io::Error),
    #[error("write the installer")]
    Installer(#[source] WriteAttachedError),
    #[error("write the Linux installer")]
    LinuxInstaller(#[source] WriteAttachedError),
    #[error("stage the Editor's third-party notices")]
    Notices(#[source] WritePayloadError),
}

pub(super) struct Staged {
    _folder: tempfile::TempDir,
    pub(crate) ae: PathBuf,
    pub(crate) notices: PathBuf,
    pub(crate) linux_ae: Option<PathBuf>,
}

#[cfg(target_os = "macos")]
fn carrier(program: &Path) -> PathBuf {
    program
        .with_file_name("..")
        .join("Resources/carried-programs")
}

#[cfg(not(target_os = "macos"))]
fn carrier(program: &Path) -> PathBuf {
    program.to_owned()
}

pub(super) fn carried() -> Result<Option<Attached>, CarriedError> {
    let program = std::env::current_exe().map_err(CarriedError::CurrentExe)?;
    attached::read(&carrier(&program)).map_err(CarriedError::Read)
}

pub(super) fn stage() -> Result<Staged, StageError> {
    let carried = carried()?.ok_or(StageError::Absent)?;
    let folder = tempfile::Builder::new()
        .prefix("artisan-setup-")
        .tempdir()
        .map_err(StageError::Folder)?;
    let ae = folder.path().join(artisan_paths::App::Ae.binary_name());
    carried
        .ae
        .write_program(&ae)
        .map_err(StageError::Installer)?;
    let notices = folder.path().join("NOTICES.txt");
    NOTICES.write(&notices).map_err(StageError::Notices)?;
    let linux_ae = match carried.linux_ae {
        Some(program) => {
            let path = folder.path().join("ae-linux");
            program
                .write_program(&path)
                .map_err(StageError::LinuxInstaller)?;
            Some(path)
        }
        None => None,
    };
    Ok(Staged {
        _folder: folder,
        ae,
        notices,
        linux_ae,
    })
}

pub(crate) static LICENCES: &[artisan_payload::licences::Licence] =
    artisan_payload::licences!("licences.rs");

#[cfg(test)]
#[path = "../../tests/setup/payload.rs"]
mod tests;
