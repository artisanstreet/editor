use std::{
    fs::{DirBuilder, File, OpenOptions},
    io::{self, Write as _},
    os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _},
    path::{Path, PathBuf},
};

const LIMIT: u64 = 64 * 1024;

#[derive(Debug, thiserror::Error)]
pub(crate) enum StoreError {
    #[error("read the remembered screen sharing approval at {path}")]
    Read {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("remember the screen sharing approval at {path}")]
    Write {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("forget the screen sharing approval at {path}")]
    Forget {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct RestoreToken(String);

impl std::fmt::Debug for RestoreToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RestoreToken")
    }
}

impl RestoreToken {
    pub(crate) fn new(token: &str) -> Option<Self> {
        let token = token.trim();
        (!token.is_empty()).then(|| Self(token.to_owned()))
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Store {
    path: PathBuf,
}

impl Store {
    pub(crate) fn new(directory: &Path) -> Self {
        Self {
            path: directory.join("screen-sharing-approval"),
        }
    }

    pub(crate) fn for_account() -> Option<Self> {
        let state = std::env::var_os("XDG_STATE_HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .or_else(|| {
                std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/state"))
            })?;
        Some(Self::new(&state.join("artisan-street/remote-desktop")))
    }

    pub(crate) fn load(&self) -> Result<Option<RestoreToken>, StoreError> {
        let read = || {
            let file = File::open(&self.path)?;
            if file.metadata()?.len() > LIMIT {
                return Err(io::Error::from(io::ErrorKind::InvalidData));
            }
            io::read_to_string(file)
        };
        match read() {
            Ok(token) => Ok(RestoreToken::new(&token)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(source) => Err(StoreError::Read {
                path: self.path.clone(),
                source,
            }),
        }
    }

    pub(crate) fn save(&self, token: &RestoreToken) -> Result<(), StoreError> {
        let fresh = self.path.with_extension("new");
        let write = || {
            if let Some(directory) = self.path.parent() {
                DirBuilder::new()
                    .recursive(true)
                    .mode(0o700)
                    .create(directory)?;
            }
            match std::fs::remove_file(&fresh) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&fresh)?;
            file.write_all(token.as_str().as_bytes())?;
            file.sync_all()?;
            std::fs::rename(&fresh, &self.path)
        };
        write().map_err(|source| StoreError::Write {
            path: self.path.clone(),
            source,
        })
    }

    pub(crate) fn forget(&self) -> Result<(), StoreError> {
        match std::fs::remove_file(&self.path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(source) => Err(StoreError::Forget {
                path: self.path.clone(),
                source,
            }),
        }
    }
}

#[cfg(test)]
#[path = "../../../../../tests/shared/platform/linux/portal/store.rs"]
mod tests;
