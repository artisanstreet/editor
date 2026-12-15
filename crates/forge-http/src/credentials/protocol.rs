use crate::core::{BuildCoreClientError, CoreCallError, CoreClient};
use crate::sync::MachineIdentity;
use artisan_api::Secret;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as BASE64};
use forge_engines::credentials::{AccessError, Login, Slot};
use ring::aead::{self, Aad, LessSafeKey, Nonce, UnboundKey};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tokio::sync::OnceCell;
use zeroize::Zeroizing;

#[derive(Debug, thiserror::Error)]
pub enum RequestError {
    #[error("engine credentials require a secure Core connection")]
    Transport,
    #[error(transparent)]
    Client(#[from] BuildCoreClientError),
    #[error("Core refused engine credential sync with HTTP {status}")]
    Refused { status: reqwest::StatusCode },
    #[error(transparent)]
    Request(CoreCallError),
    #[error("this computer's account has changed")]
    Account,
    #[error("invalid engine credential revision")]
    Revision,
    #[error("encode the engine credential context")]
    Context(#[source] serde_json::Error),
    #[error("decode the protected engine credential")]
    Decode(#[from] base64::DecodeError),
    #[error("generate an engine credential nonce")]
    Nonce(#[source] getrandom::Error),
    #[error("authenticate the protected engine credential")]
    Cipher,
    #[error("read the engine credential")]
    Text(#[source] std::str::Utf8Error),
    #[error(transparent)]
    Invalid(#[from] AccessError),
}

impl From<CoreCallError> for RequestError {
    fn from(error: CoreCallError) -> Self {
        match error {
            CoreCallError::Refused { status, .. } => Self::Refused { status },
            other @ (CoreCallError::Proof { .. }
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

#[derive(Deserialize)]
struct Catalog {
    account_id: String,
    entries: Vec<Entry>,
}

#[derive(Clone, Debug, Deserialize)]
pub(super) struct Entry {
    #[serde(flatten)]
    pub slot: Slot,
    pub revision: u32,
    pub available: bool,
}

#[derive(Serialize)]
struct Read<'a> {
    #[serde(flatten)]
    slot: &'a Slot,
    revision: u32,
}

#[derive(Deserialize)]
struct Released {
    credential: Secret,
}

#[derive(Serialize)]
struct Write<'a> {
    #[serde(flatten)]
    slot: &'a Slot,
    previous: u32,
    credential: Option<Secret>,
}

#[derive(Deserialize)]
struct Receipt {
    revision: u32,
}

#[derive(Serialize)]
struct Version {
    version: u8,
}

const VERSION: Version = Version { version: 1 };

struct Cipher {
    key: LessSafeKey,
    account: String,
}

impl Cipher {
    fn new(unlock: &Unlock) -> Result<Self, RequestError> {
        let bytes = Zeroizing::new(BASE64.decode(unlock.key.expose())?);
        let key =
            UnboundKey::new(&aead::AES_256_GCM, &bytes).map_err(|_invalid| RequestError::Cipher)?;
        Ok(Self {
            key: LessSafeKey::new(key),
            account: unlock.account_id.clone(),
        })
    }

    fn context(&self, slot: &Slot, revision: u32) -> Result<Aad<Vec<u8>>, RequestError> {
        serde_json::to_vec(&(VERSION, &self.account, slot, revision))
            .map(Aad::from)
            .map_err(RequestError::Context)
    }

    fn seal(&self, slot: &Slot, revision: u32, login: &Login) -> Result<Secret, RequestError> {
        let mut nonce = [0_u8; aead::NONCE_LEN];
        getrandom::fill(&mut nonce).map_err(RequestError::Nonce)?;
        let mut bytes = Zeroizing::new(login.contents().expose().as_bytes().to_vec());
        self.key
            .seal_in_place_append_tag(
                Nonce::assume_unique_for_key(nonce),
                self.context(slot, revision)?,
                &mut *bytes,
            )
            .map_err(|_failed| RequestError::Cipher)?;
        let mut envelope = nonce.to_vec();
        envelope.extend_from_slice(&bytes);
        Ok(Secret::new(BASE64.encode(envelope)))
    }

    fn open(&self, slot: &Slot, revision: u32, envelope: &Secret) -> Result<Login, RequestError> {
        if envelope.expose().len() > 349_526 {
            return Err(RequestError::Cipher);
        }
        let mut bytes = Zeroizing::new(BASE64.decode(envelope.expose())?);
        let (nonce, ciphertext) = bytes
            .split_at_mut_checked(aead::NONCE_LEN)
            .ok_or(RequestError::Cipher)?;
        let nonce =
            Nonce::try_assume_unique_for_key(nonce).map_err(|_invalid| RequestError::Cipher)?;
        let opened = self
            .key
            .open_in_place(nonce, self.context(slot, revision)?, ciphertext)
            .map_err(|_invalid| RequestError::Cipher)?;
        let text = std::str::from_utf8(opened).map_err(RequestError::Text)?;
        Ok(Login::parse(slot.engine(), Secret::from(text))?)
    }
}

pub(super) struct Client {
    core: CoreClient,
    machine: MachineIdentity,
    cipher: OnceCell<Cipher>,
}

impl Client {
    pub(super) fn new(machine: MachineIdentity, url: &str) -> Result<Self, RequestError> {
        if !reqwest::Url::parse(url).is_ok_and(|parsed| {
            parsed.username().is_empty()
                && parsed.password().is_none()
                && (parsed.scheme() == "https"
                    || (parsed.scheme() == "http"
                        && matches!(parsed.host_str(), Some("127.0.0.1" | "[::1]" | "localhost"))))
        }) {
            return Err(RequestError::Transport);
        }
        Ok(Self {
            core: CoreClient::new(url)?,
            machine,
            cipher: OnceCell::new(),
        })
    }

    pub(super) fn matches(&self, machine: &MachineIdentity) -> bool {
        self.machine.machine_id == machine.machine_id
            && self.machine.account_id == machine.account_id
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
                "engine credential sync",
                path,
                &self.machine.machine_id,
                &self.machine.secret,
                request,
            )
            .await
            .map_err(RequestError::from)
    }

    async fn unlock(&self) -> Result<&Cipher, RequestError> {
        self.cipher
            .get_or_try_init(|| async {
                let unlocked: Unlock = self.post("/v1/editor/credentials/key", &VERSION).await?;
                if unlocked.account_id != self.machine.account_id {
                    return Err(RequestError::Account);
                }
                Cipher::new(&unlocked)
            })
            .await
    }

    pub(super) async fn list(&self) -> Result<Vec<Entry>, RequestError> {
        let catalog: Catalog = self.post("/v1/editor/credentials/list", &VERSION).await?;
        if catalog.account_id != self.machine.account_id {
            return Err(RequestError::Account);
        }
        if catalog
            .entries
            .iter()
            .any(|entry| entry.revision == 0 || entry.revision > i32::MAX as u32)
        {
            return Err(RequestError::Revision);
        }
        Ok(catalog.entries)
    }

    pub(super) async fn read(&self, slot: &Slot, revision: u32) -> Result<Login, RequestError> {
        let body = Read { slot, revision };
        let sealed: Released = self.post("/v1/editor/credentials/read", &body).await?;
        self.unlock()
            .await?
            .open(slot, revision, &sealed.credential)
    }

    pub(super) async fn write(
        &self,
        slot: &Slot,
        previous: u32,
        next: Option<&Login>,
    ) -> Result<u32, RequestError> {
        let revision = previous.checked_add(1).ok_or(RequestError::Revision)?;
        let credential = match next {
            Some(login) => Some(self.unlock().await?.seal(slot, revision, login)?),
            None => None,
        };
        let receipt: Receipt = self
            .post(
                "/v1/editor/credentials/write",
                &Write {
                    slot,
                    previous,
                    credential,
                },
            )
            .await?;
        if receipt.revision != revision {
            return Err(RequestError::Revision);
        }
        Ok(revision)
    }
}

#[cfg(test)]
#[path = "../../tests/credentials/protocol.rs"]
mod tests;
