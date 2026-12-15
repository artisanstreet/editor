use artisan_api::{AccountId, EngineId};
use std::io;
use std::path::{Path, PathBuf};

mod overlay;
pub mod schedule;

pub(crate) use overlay::{OverlayError, sync as sync_overlay};

pub(crate) const RETIRED_MARKER: &str = "retired";
const EXCLUDED_MARKER: &str = "excluded";
const PRIMARY_EXCLUDED_MARKER: &str = "primary.excluded";

pub(crate) fn primary_marker(folder: &Path) -> PathBuf {
    folder.join(PRIMARY_EXCLUDED_MARKER)
}

pub(crate) fn pooled_marker(home: &Path) -> PathBuf {
    home.join(EXCLUDED_MARKER)
}

pub(crate) fn pooling(marker: &Path) -> artisan_api::Pooling {
    if marker.exists() {
        artisan_api::Pooling::Excluded
    } else {
        artisan_api::Pooling::Included
    }
}

#[derive(Debug, thiserror::Error)]
#[error("mark {} as {pooling:?} in the pool", marker.display())]
pub struct MarkPoolingError {
    marker: PathBuf,
    pooling: artisan_api::Pooling,
    #[source]
    source: io::Error,
}

pub(crate) fn mark(marker: &Path, pooling: artisan_api::Pooling) -> Result<(), MarkPoolingError> {
    let written = match pooling {
        artisan_api::Pooling::Excluded => marker
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(marker, b"")),
        artisan_api::Pooling::Included => match std::fs::remove_file(marker) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            removed => removed,
        },
    };
    written.map_err(|source| MarkPoolingError {
        marker: marker.to_owned(),
        pooling,
        source,
    })
}

#[must_use]
pub(crate) const fn pools(engine: EngineId) -> bool {
    engine.pools_accounts()
}

#[derive(Debug, thiserror::Error)]
pub enum ListAccountsError {
    #[error("list the pooled accounts in {}", folder.display())]
    Read {
        folder: PathBuf,
        #[source]
        source: io::Error,
    },
}

pub(crate) fn list(folder: &Path) -> Result<Vec<AccountId>, ListAccountsError> {
    let entries = match std::fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(source) => {
            return Err(ListAccountsError::Read {
                folder: folder.to_owned(),
                source,
            });
        }
    };
    let mut ids = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|source| ListAccountsError::Read {
            folder: folder.to_owned(),
            source,
        })?;
        let path = entry.path();
        if path.is_dir() && !path.join(RETIRED_MARKER).exists() {
            ids.push(AccountId::new(
                entry.file_name().to_string_lossy().into_owned(),
            ));
        }
    }
    ids.sort();
    Ok(ids)
}

#[derive(Debug, thiserror::Error)]
pub enum CreateAccountError {
    #[error("draw a random id for a new {} account", engine.display_name())]
    Id {
        engine: EngineId,
        #[source]
        source: getrandom::Error,
    },
    #[error("create the {} account folder {}", engine.display_name(), path.display())]
    Folder {
        engine: EngineId,
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("link the new {} account to the shared configuration", engine.display_name())]
    Overlay {
        engine: EngineId,
        #[source]
        source: OverlayError,
    },
}

impl CreateAccountError {
    #[must_use]
    pub const fn engine(&self) -> EngineId {
        match self {
            Self::Id { engine, .. }
            | Self::Folder { engine, .. }
            | Self::Overlay { engine, .. } => *engine,
        }
    }
}

pub(crate) fn create(
    engine: EngineId,
    folder: &Path,
    primary: &Path,
) -> Result<(AccountId, PathBuf), CreateAccountError> {
    let mut bytes = [0_u8; 6];
    getrandom::fill(&mut bytes).map_err(|source| CreateAccountError::Id { engine, source })?;
    let id = AccountId::new(hex::encode(bytes));
    let home = folder.join(id.as_str());
    std::fs::create_dir_all(&home).map_err(|source| CreateAccountError::Folder {
        engine,
        path: home.clone(),
        source,
    })?;
    sync_overlay(engine, primary, &home)
        .map_err(|source| CreateAccountError::Overlay { engine, source })?;
    Ok((id, home))
}

#[derive(Debug, thiserror::Error)]
pub enum RetireAccountError {
    #[error("remove the {} credential {} of account {account}", engine.display_name(), path.display())]
    Credential {
        engine: EngineId,
        account: AccountId,
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("mark the {} account {account} as removed", engine.display_name())]
    Marker {
        engine: EngineId,
        account: AccountId,
        #[source]
        source: artisan_paths::private::PrivateFileError,
    },
}

pub(crate) fn retire(
    engine: EngineId,
    account: &AccountId,
    home: &Path,
) -> Result<(), RetireAccountError> {
    let config = overlay::config_dir(engine, home);
    for name in overlay::private_entries(engine) {
        let path = config.join(name);
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(source) => {
                return Err(RetireAccountError::Credential {
                    engine,
                    account: account.clone(),
                    path,
                    source,
                });
            }
        }
    }
    mark_retired(engine, account, home)
}

pub(crate) fn mark_retired(
    engine: EngineId,
    account: &AccountId,
    home: &Path,
) -> Result<(), RetireAccountError> {
    artisan_paths::private::write_file(&home.join(RETIRED_MARKER), b"").map_err(|source| {
        RetireAccountError::Marker {
            engine,
            account: account.clone(),
            source,
        }
    })
}

#[cfg(test)]
#[cfg(unix)]
#[path = "../tests/pool/unit.rs"]
mod tests;
