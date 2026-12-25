use crate::ipc::{Access, Account};
use serde::{Deserialize, Serialize};
use std::{io::Write as _, path::Path, path::PathBuf};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    pub owner: Account,
    pub access: Access,
}

#[derive(Debug, thiserror::Error)]
pub enum LoadSettingsError {
    #[error("read remote desktop settings at {path}")]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("understand remote desktop settings at {path}")]
    Decode {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum SaveSettingsError {
    #[error("write remote desktop settings")]
    Encode(#[source] serde_json::Error),
    #[error("save remote desktop settings at {path}")]
    Write {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

impl Settings {
    pub fn load(path: &Path) -> Result<Self, LoadSettingsError> {
        let bytes = std::fs::read(path).map_err(|source| LoadSettingsError::Read {
            path: path.to_owned(),
            source,
        })?;
        serde_json::from_slice(&bytes).map_err(|source| LoadSettingsError::Decode {
            path: path.to_owned(),
            source,
        })
    }

    pub fn save(&self, path: &Path) -> Result<(), SaveSettingsError> {
        let bytes = serde_json::to_vec_pretty(self).map_err(SaveSettingsError::Encode)?;
        let next = path.with_extension("next");
        let write = || {
            let mut file = std::fs::File::create(&next)?;
            file.write_all(&bytes)?;
            file.sync_all()?;
            std::fs::rename(&next, path)
        };
        write().map_err(|source| SaveSettingsError::Write {
            path: path.to_owned(),
            source,
        })
    }
}
