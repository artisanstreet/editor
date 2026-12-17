use super::{AccountFile, SessionToken, config_file};
use keyring::{Entry, Error};
use sha2::{Digest as _, Sha256};
use std::{path::Path, sync::Arc};

#[derive(Clone)]
pub(crate) enum Vault {
    System,
    Isolated(Arc<Entry>),
}

impl std::fmt::Debug for Vault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Vault")
    }
}

#[derive(Debug, thiserror::Error)]
pub(super) enum SessionError {
    #[cfg(target_os = "macos")]
    #[error("suppress Keychain prompts while restoring the Editor session for {path}")]
    Interaction {
        path: std::path::PathBuf,
        #[source]
        source: security_framework::base::Error,
    },
    #[error("open the Editor session credential for {path}")]
    Open {
        path: std::path::PathBuf,
        #[source]
        source: Error,
    },
    #[error("read the Editor session credential for {path}")]
    Read {
        path: std::path::PathBuf,
        #[source]
        source: Error,
    },
    #[error("save the Editor session credential for {path}")]
    Save {
        path: std::path::PathBuf,
        #[source]
        source: Error,
    },
    #[error("delete the Editor session credential for {path}")]
    Delete {
        path: std::path::PathBuf,
        #[source]
        source: Error,
    },
    #[error("remove the legacy session from the Editor account file")]
    Migrate(#[source] config_file::WriteConfigError),
}

#[cfg(not(target_os = "ios"))]
fn installation(dir: &Path) -> &[u8] {
    dir.as_os_str().as_encoded_bytes()
}

#[cfg(target_os = "ios")]
const fn installation(_dir: &Path) -> &'static [u8] {
    b"application"
}

impl Vault {
    fn entry(&self, dir: &Path, server: &str) -> Result<Arc<Entry>, SessionError> {
        match self {
            Self::System => {
                let scope = Sha256::new()
                    .chain_update(installation(dir))
                    .chain_update([0])
                    .chain_update(server.as_bytes())
                    .finalize();
                Entry::new("st.artisan.editor.session", &hex::encode(scope))
                    .map(Arc::new)
                    .map_err(|source| SessionError::Open {
                        path: dir.to_owned(),
                        source,
                    })
            }
            Self::Isolated(entry) => Ok(Arc::clone(entry)),
        }
    }

    pub(super) fn restore(
        &self,
        dir: &Path,
        server: &str,
        file: &mut AccountFile,
    ) -> Result<Option<SessionToken>, SessionError> {
        if file.session_token.is_none() && !file.in_keychain {
            return Ok(None);
        }
        #[cfg(target_os = "macos")]
        let _interaction = match self {
            Self::System => Some(silent_keychain(dir)?),
            Self::Isolated(_) => None,
        };
        if let Some(legacy) = file.session_token.take() {
            let session = SessionToken::new(legacy);
            self.save(dir, server, &session)?;
            file.in_keychain = true;
            file.base_url = Some(server.to_owned());
            config_file::write(&dir.join("account.json"), file).map_err(SessionError::Migrate)?;
            return Ok(Some(session));
        }
        match self.entry(dir, server)?.get_password() {
            Ok(token) => Ok(Some(SessionToken::new(token))),
            Err(Error::NoEntry) => Ok(None),
            Err(source) => Err(SessionError::Read {
                path: dir.to_owned(),
                source,
            }),
        }
    }

    pub(super) fn save(
        &self,
        dir: &Path,
        server: &str,
        token: &SessionToken,
    ) -> Result<(), SessionError> {
        self.entry(dir, server)?
            .set_password(token.as_str())
            .map_err(|source| SessionError::Save {
                path: dir.to_owned(),
                source,
            })
    }

    pub(super) fn delete(&self, dir: &Path, server: &str) -> Result<(), SessionError> {
        match self.entry(dir, server)?.delete_credential() {
            Ok(()) | Err(Error::NoEntry) => Ok(()),
            Err(source) => Err(SessionError::Delete {
                path: dir.to_owned(),
                source,
            }),
        }
    }
}

#[cfg(target_os = "macos")]
fn silent_keychain(
    dir: &Path,
) -> Result<
    (
        Option<security_framework::os::macos::keychain::KeychainUserInteractionLock>,
        std::sync::MutexGuard<'static, ()>,
    ),
    SessionError,
> {
    use security_framework::os::macos::keychain::SecKeychain;
    use std::sync::Mutex;

    static RESTORE: Mutex<()> = Mutex::new(());
    let lock = RESTORE
        .lock()
        .expect("invariant: Keychain restore never panics");
    let failure = |source| SessionError::Interaction {
        path: dir.to_owned(),
        source,
    };
    let guard = SecKeychain::user_interaction_allowed()
        .map_err(failure)?
        .then(SecKeychain::disable_user_interaction)
        .transpose()
        .map_err(failure)?;
    Ok((guard, lock))
}
