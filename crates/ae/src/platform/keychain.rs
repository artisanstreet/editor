use crate::sys::{self, RunError};
use artisan_account::SessionCredential;
use std::path::{Path, PathBuf};

const DEFAULT_SERVER: &str = "https://api.artisan.st";
const ITEM_NOT_FOUND: i32 = 44;

#[derive(Debug, thiserror::Error)]
pub(crate) enum ForgetSessionError {
    #[error("read the Editor's account file {}", path.display())]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("parse the Editor's account file {}", path.display())]
    Parse {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error("delete the Keychain item {} of the Editor in {}", SessionCredential::SERVICE, dir.display())]
    Delete {
        dir: PathBuf,
        #[source]
        source: RunError,
    },
}

#[derive(serde::Deserialize)]
struct SavedAccount {
    #[serde(default)]
    base_url: Option<String>,
    #[serde(default)]
    in_keychain: bool,
}

pub(crate) fn forget_session(dir: &Path) -> Result<(), ForgetSessionError> {
    let path = dir.join("account.json");
    let text = match std::fs::read(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(source) => return Err(ForgetSessionError::Read { path, source }),
    };
    let saved: SavedAccount = serde_json::from_slice(&text)
        .map_err(|source| ForgetSessionError::Parse { path, source })?;
    if !saved.in_keychain {
        return Ok(());
    }
    let server = saved
        .base_url
        .filter(|url| !url.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_SERVER.to_owned());
    let credential = SessionCredential::of_editor(dir, &server);
    match sys::run(
        "security",
        &[
            "delete-generic-password",
            "-s",
            SessionCredential::SERVICE,
            "-a",
            credential.account(),
        ],
    ) {
        Ok(()) => Ok(()),
        Err(RunError::Failed { status, .. }) if status.code() == Some(ITEM_NOT_FOUND) => Ok(()),
        Err(source) => Err(ForgetSessionError::Delete {
            dir: dir.to_owned(),
            source,
        }),
    }
}
