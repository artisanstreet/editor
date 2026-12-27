use super::item::{EntryError, Upload, compress, decompress};
use crate::core::{BuildCoreClientError, CoreCallError, CoreClient};
use crate::envelope::{Envelope, EnvelopeError};
use crate::sync::MachineIdentity;
use artisan_api::Secret;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as BASE64};
use ring::hmac;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::collections::BTreeMap;
use tokio::sync::OnceCell;
use zeroize::Zeroizing;

const MAX_VALUE_CHARS: usize = 2_796_203;
const MAX_BATCH: usize = 64;
const MAX_BATCH_CHARS: usize = 8 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub(crate) enum RequestError {
    #[error("account settings require a secure Core connection")]
    Transport,
    #[error(transparent)]
    Client(#[from] BuildCoreClientError),
    #[error("this Core doesn't keep account settings yet")]
    Unsupported,
    #[error(transparent)]
    Request(CoreCallError),
    #[error("this computer's account has changed")]
    Account,
    #[error("decode the account settings key")]
    Key(#[source] base64::DecodeError),
    #[error("protect an account setting")]
    Envelope(#[from] EnvelopeError),
    #[error(transparent)]
    Entry(#[from] EntryError),
    #[error("Core answered a push of {sent} settings with {answered} results")]
    Results { sent: usize, answered: usize },
    #[error("Core answered for a setting that wasn't pushed: {key}")]
    UnknownResult { key: String },
}

impl From<CoreCallError> for RequestError {
    fn from(error: CoreCallError) -> Self {
        match error {
            CoreCallError::Refused {
                status: reqwest::StatusCode::NOT_FOUND,
                ..
            } => Self::Unsupported,
            other @ (CoreCallError::Refused { .. }
            | CoreCallError::Proof { .. }
            | CoreCallError::Encode { .. }
            | CoreCallError::Reach { .. }
            | CoreCallError::ReadRefusal { .. }
            | CoreCallError::Decode { .. }) => Self::Request(other),
        }
    }
}

#[derive(Deserialize)]
struct Unlock {
    account_id: String,
    key: Secret,
}

#[derive(Serialize)]
struct Version {
    version: u8,
}

#[derive(Serialize)]
struct Pull {
    after: u32,
}

#[derive(Deserialize)]
struct Changes {
    account_id: String,
    head: u32,
    entries: Vec<Changed>,
}

#[derive(Deserialize)]
struct Changed {
    key: String,
    revision: u32,
    value: Option<Secret>,
}

#[derive(Serialize)]
struct Push<'a> {
    entries: &'a [Edit],
}

#[derive(Serialize)]
pub(super) struct Edit {
    key: String,
    previous: u32,
    value: Option<Secret>,
}

#[derive(Deserialize)]
struct Pushed {
    results: Vec<Outcome>,
}

#[derive(Deserialize)]
pub(super) struct Outcome {
    pub key: String,
    pub revision: Option<u32>,
}

#[derive(Debug)]
pub(super) struct Incoming {
    pub revision: u32,
    pub entry: Option<String>,
}

#[derive(Debug)]
pub(super) struct Pulled {
    pub reached: u32,
    pub entries: BTreeMap<String, Incoming>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Oversized;

pub(super) struct Cipher {
    names: hmac::Key,
    values: Envelope,
    account: String,
}

impl Cipher {
    fn new(account: &str, key: &Secret) -> Result<Self, RequestError> {
        let key = Zeroizing::new(BASE64.decode(key.expose()).map_err(RequestError::Key)?);
        let root = hmac::Key::new(hmac::HMAC_SHA256, &key);
        let names = hmac::sign(&root, b"artisan:editor:settings:names");
        let values = hmac::sign(&root, b"artisan:editor:settings:values");
        Ok(Self {
            names: hmac::Key::new(hmac::HMAC_SHA256, names.as_ref()),
            values: Envelope::new(values.as_ref())?,
            account: account.to_owned(),
        })
    }

    pub(super) fn key(&self, name: &str) -> String {
        BASE64.encode(hmac::sign(&self.names, name.as_bytes()))
    }

    fn context(&self, key: &str) -> String {
        format!("artisan:editor:settings:1:{}:{key}", self.account)
    }

    fn open(&self, key: &str, value: &Secret) -> Result<String, RequestError> {
        let opened = self.values.open(self.context(key).as_bytes(), value)?;
        Ok(decompress(&opened)?)
    }

    pub(super) fn edit(
        &self,
        key: String,
        previous: u32,
        entry: Option<&Upload<'_>>,
    ) -> Result<Result<Edit, Oversized>, RequestError> {
        let value = match entry {
            Some(entry) => Some(
                self.values
                    .seal(self.context(&key).as_bytes(), &compress(entry)?)?,
            ),
            None => None,
        };
        if value
            .as_ref()
            .is_some_and(|value| value.expose().len() > MAX_VALUE_CHARS)
        {
            return Ok(Err(Oversized));
        }
        Ok(Ok(Edit {
            key,
            previous,
            value,
        }))
    }
}

fn batches(edits: &[Edit]) -> Vec<&[Edit]> {
    let mut batches = Vec::new();
    let (mut start, mut chars) = (0, 0);
    for (index, edit) in edits.iter().enumerate() {
        let size = edit.value.as_ref().map_or(0, |value| value.expose().len());
        if index > start && (index - start == MAX_BATCH || chars + size > MAX_BATCH_CHARS) {
            batches.push(&edits[start..index]);
            (start, chars) = (index, 0);
        }
        chars += size;
    }
    if start < edits.len() {
        batches.push(&edits[start..]);
    }
    batches
}

pub(super) struct Client {
    core: CoreClient,
    machine: MachineIdentity,
    cipher: OnceCell<Cipher>,
}

impl Client {
    pub(super) fn new(machine: MachineIdentity, url: &str) -> Result<Self, RequestError> {
        if !crate::core::protects_secrets(url) {
            return Err(RequestError::Transport);
        }
        Ok(Self {
            core: CoreClient::new(url)?,
            machine,
            cipher: OnceCell::new(),
        })
    }

    pub(super) fn account(&self) -> &str {
        &self.machine.account_id
    }

    async fn post<T: DeserializeOwned>(
        &self,
        path: &'static str,
        request: &(impl Serialize + Sync),
    ) -> Result<T, RequestError> {
        self.core
            .machine_post(
                "account settings sync",
                path,
                &self.machine.machine_id,
                &self.machine.secret,
                request,
            )
            .await
            .map_err(RequestError::from)
    }

    pub(super) async fn cipher(&self) -> Result<&Cipher, RequestError> {
        self.cipher
            .get_or_try_init(|| async {
                let unlocked: Unlock = self
                    .post("/v1/editor/settings/key", &Version { version: 1 })
                    .await?;
                if unlocked.account_id != self.machine.account_id {
                    return Err(RequestError::Account);
                }
                Cipher::new(&unlocked.account_id, &unlocked.key)
            })
            .await
    }

    pub(super) async fn pull(&self, mut after: u32) -> Result<Pulled, RequestError> {
        let cipher = self.cipher().await?;
        let mut entries = BTreeMap::new();
        loop {
            let page: Changes = self
                .post("/v1/editor/settings/pull", &Pull { after })
                .await?;
            if page.account_id != self.machine.account_id {
                return Err(RequestError::Account);
            }
            let Some(last) = page.entries.last().map(|entry| entry.revision) else {
                after = after.max(page.head);
                break;
            };
            for Changed {
                key,
                revision,
                value,
            } in page.entries
            {
                let entry = value.map(|value| cipher.open(&key, &value)).transpose()?;
                entries.insert(key, Incoming { revision, entry });
            }
            after = last;
            if after == page.head {
                break;
            }
        }
        Ok(Pulled {
            reached: after,
            entries,
        })
    }

    pub(super) async fn push(&self, edits: &[Edit]) -> Result<Vec<Outcome>, RequestError> {
        let mut outcomes = Vec::with_capacity(edits.len());
        for entries in batches(edits) {
            let pushed: Pushed = self
                .post("/v1/editor/settings/push", &Push { entries })
                .await?;
            if pushed.results.len() != entries.len() {
                return Err(RequestError::Results {
                    sent: entries.len(),
                    answered: pushed.results.len(),
                });
            }
            outcomes.extend(pushed.results);
        }
        Ok(outcomes)
    }
}
