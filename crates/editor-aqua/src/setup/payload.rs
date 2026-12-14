use artisan_payload::{Payload, WritePayloadError};
use std::path::PathBuf;

pub(super) static AE: Payload<'static> = artisan_payload::payload!("ae.gz");
static AE_LINUX: Payload<'static> = artisan_payload::payload!("ae-linux.gz");
static NOTICES: Payload<'static> = artisan_payload::payload!("notices.gz");

#[derive(Debug, thiserror::Error)]
pub enum StageError {
    #[error("create a folder for the installer")]
    Folder(#[source] std::io::Error),
    #[error("write the installer")]
    Installer(#[source] WritePayloadError),
    #[error("write the Linux installer")]
    LinuxInstaller(#[source] WritePayloadError),
    #[error("stage the Editor's third-party notices")]
    Notices(#[source] WritePayloadError),
}

pub(super) struct Staged {
    _folder: tempfile::TempDir,
    pub(crate) ae: PathBuf,
    pub(crate) notices: PathBuf,
    pub(crate) linux_ae: Option<PathBuf>,
}

pub(super) fn stage() -> Result<Staged, StageError> {
    let folder = tempfile::Builder::new()
        .prefix("artisan-setup-")
        .tempdir()
        .map_err(StageError::Folder)?;
    let ae = folder.path().join(artisan_paths::App::Ae.binary_name());
    AE.write_program(&ae).map_err(StageError::Installer)?;
    let notices = folder.path().join("NOTICES.txt");
    NOTICES.write(&notices).map_err(StageError::Notices)?;
    let linux_ae = AE_LINUX
        .present()
        .then(|| {
            let path = folder.path().join("ae-linux");
            AE_LINUX
                .write_program(&path)
                .map_err(StageError::LinuxInstaller)?;
            Ok(path)
        })
        .transpose()?;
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
