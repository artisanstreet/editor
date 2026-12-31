use artisan_account::network::SessionToken;
use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const RENEW_STEP: Duration = Duration::from_hours(1);

#[derive(Clone)]
pub(crate) struct Session {
    pub(crate) account: String,
    pub(crate) token: SessionToken,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Stored {
    account: String,
    token: String,
    expires_at: u64,
}

#[derive(Debug, thiserror::Error)]
pub enum LoadSessionsError {
    #[error("read the browser sessions file {path}")]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("decode the browser sessions file {path}")]
    Decode {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum SaveSessionsError {
    #[error("encode the browser sessions for {path}")]
    Encode {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error("write the browser sessions file")]
    Write(#[source] artisan_paths::private::PrivateFileError),
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum OpenSessionError {
    #[error("the Editor has reached its local sign-in limit")]
    Capacity,
    #[error("remember the browser session")]
    Save(#[source] SaveSessionsError),
}

type Entries = HashMap<String, (SystemTime, Session)>;

pub(crate) struct Sessions {
    path: PathBuf,
    capacity: usize,
    entries: Mutex<Entries>,
}

impl Sessions {
    pub(crate) fn load(path: PathBuf, capacity: usize) -> Result<Self, LoadSessionsError> {
        let stored: BTreeMap<String, Stored> = match std::fs::read(&path) {
            Ok(bytes) => {
                serde_json::from_slice(&bytes).map_err(|source| LoadSessionsError::Decode {
                    path: path.clone(),
                    source,
                })?
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
            Err(source) => {
                return Err(LoadSessionsError::Read { path, source });
            }
        };
        let now = SystemTime::now();
        let entries = stored
            .into_iter()
            .map(|(key, stored)| {
                (
                    key,
                    (
                        UNIX_EPOCH + Duration::from_secs(stored.expires_at),
                        Session {
                            account: stored.account,
                            token: SessionToken::new(stored.token),
                        },
                    ),
                )
            })
            .filter(|(_, (expires, _))| *expires > now)
            .collect();
        Ok(Self {
            path,
            capacity,
            entries: Mutex::new(entries),
        })
    }

    pub(crate) fn renew(
        &self,
        key: &str,
        idle: Duration,
    ) -> Result<Option<Session>, SaveSessionsError> {
        let mut entries = self
            .entries
            .lock()
            .expect("invariant: browser sessions are never poisoned");
        let now = SystemTime::now();
        let Some((expires, session)) = entries.get(key).filter(|(expires, _)| *expires > now)
        else {
            return Ok(None);
        };
        let session = session.clone();
        let renewed = now + idle;
        if renewed
            .duration_since(*expires)
            .is_ok_and(|gained| gained >= RENEW_STEP)
        {
            self.put(&mut entries, key.to_owned(), renewed, session.clone())?;
        }
        Ok(Some(session))
    }

    pub(crate) fn insert(
        &self,
        key: String,
        session: Session,
        ttl: Duration,
    ) -> Result<(), OpenSessionError> {
        let mut entries = self
            .entries
            .lock()
            .expect("invariant: browser sessions are never poisoned");
        let now = SystemTime::now();
        entries.retain(|_, (expires, _)| *expires > now);
        if entries.len() >= self.capacity {
            return Err(OpenSessionError::Capacity);
        }
        self.put(&mut entries, key, now + ttl, session)
            .map_err(OpenSessionError::Save)
    }

    fn put(
        &self,
        entries: &mut Entries,
        key: String,
        expires: SystemTime,
        session: Session,
    ) -> Result<(), SaveSessionsError> {
        let mut next = entries.clone();
        next.insert(key, (expires, session));
        save(&self.path, &next)?;
        *entries = next;
        Ok(())
    }

    pub(crate) fn remove(&self, key: &str) -> Result<(), SaveSessionsError> {
        let mut entries = self
            .entries
            .lock()
            .expect("invariant: browser sessions are never poisoned");
        if entries.remove(key).is_none() {
            return Ok(());
        }
        save(&self.path, &entries)
    }
}

fn save(path: &Path, entries: &Entries) -> Result<(), SaveSessionsError> {
    let stored: BTreeMap<&str, Stored> = entries
        .iter()
        .map(|(key, (expires, session))| {
            (
                key.as_str(),
                Stored {
                    account: session.account.clone(),
                    token: session.token.as_str().to_owned(),
                    expires_at: expires
                        .duration_since(UNIX_EPOCH)
                        .expect("invariant: session expiry is after the Unix epoch")
                        .as_secs(),
                },
            )
        })
        .collect();
    let bytes = serde_json::to_vec(&stored).map_err(|source| SaveSessionsError::Encode {
        path: path.to_owned(),
        source,
    })?;
    artisan_paths::private::write_file(path, &bytes).map_err(SaveSessionsError::Write)
}
