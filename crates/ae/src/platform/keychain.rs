#[cfg(target_os = "macos")]
use crate::sys::{self, RunError};
use artisan_account::SessionCredential;
use std::path::{Path, PathBuf};

const DEFAULT_SERVER: &str = "https://api.artisan.st";
#[cfg(target_os = "macos")]
const ITEM_NOT_FOUND: i32 = 44;

#[cfg(target_os = "macos")]
pub(crate) const STORE: &str = "your Keychain";
#[cfg(windows)]
pub(crate) const STORE: &str = "the Windows Credential Manager";
#[cfg(not(any(target_os = "macos", windows)))]
pub(crate) const STORE: &str = "your keyring";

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
    #[cfg(target_os = "macos")]
    #[error("delete the Keychain item {} of the Editor in {}", SessionCredential::SERVICE, dir.display())]
    Delete {
        dir: PathBuf,
        #[source]
        source: RunError,
    },
    #[cfg(not(target_os = "macos"))]
    #[error("open the saved sign-in {} of the Editor in {}", SessionCredential::SERVICE, dir.display())]
    Open {
        dir: PathBuf,
        #[source]
        source: keyring::Error,
    },
    #[cfg(not(target_os = "macos"))]
    #[error("delete the saved sign-in {} of the Editor in {}", SessionCredential::SERVICE, dir.display())]
    Delete {
        dir: PathBuf,
        #[source]
        source: keyring::Error,
    },
}

#[derive(serde::Deserialize)]
struct SavedAccount {
    #[serde(default)]
    base_url: Option<String>,
    #[serde(default)]
    in_keychain: bool,
}

fn saved_credential(dir: &Path) -> Result<Option<SessionCredential>, ForgetSessionError> {
    let path = dir.join("account.json");
    let text = match std::fs::read(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(source) => return Err(ForgetSessionError::Read { path, source }),
    };
    let saved: SavedAccount = serde_json::from_slice(&text)
        .map_err(|source| ForgetSessionError::Parse { path, source })?;
    if !saved.in_keychain {
        return Ok(None);
    }
    let server = saved
        .base_url
        .filter(|url| !url.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_SERVER.to_owned());
    Ok(Some(SessionCredential::of_editor(dir, &server)))
}

pub(crate) fn forget_session(dir: &Path) -> Result<(), ForgetSessionError> {
    match saved_credential(dir)? {
        Some(credential) => delete(&credential, dir),
        None => Ok(()),
    }
}

#[cfg(target_os = "macos")]
fn delete(credential: &SessionCredential, dir: &Path) -> Result<(), ForgetSessionError> {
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

#[cfg(not(target_os = "macos"))]
fn delete(credential: &SessionCredential, dir: &Path) -> Result<(), ForgetSessionError> {
    let entry = keyring::Entry::new(SessionCredential::SERVICE, credential.account()).map_err(
        |source| ForgetSessionError::Open {
            dir: dir.to_owned(),
            source,
        },
    )?;
    match entry.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(source) => Err(ForgetSessionError::Delete {
            dir: dir.to_owned(),
            source,
        }),
    }
}

#[cfg(test)]
#[path = "../../tests/platform/keychain.rs"]
mod tests;
