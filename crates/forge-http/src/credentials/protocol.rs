use crate::core::{BuildCoreClientError, CoreCallError, CoreClient};
use crate::envelope::{Envelope, EnvelopeError};
use crate::sync::MachineIdentity;
use artisan_api::Secret;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as BASE64};
use forge_engines::credentials::{AccessError, Login, Slot};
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
    #[error("protect the engine credential")]
    Envelope(#[from] EnvelopeError),
    #[error("the protected engine credential is too large")]
    TooLarge,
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

#[derive(Deserialize)]
struct Lease {
    granted: bool,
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
    envelope: Envelope,
    account: String,
}

impl Cipher {
    fn new(unlock: &Unlock) -> Result<Self, RequestError> {
        let key = Zeroizing::new(
            BASE64
                .decode(unlock.key.expose())
                .map_err(EnvelopeError::Decode)?,
        );
        Ok(Self {
            envelope: Envelope::new(&key)?,
            account: unlock.account_id.clone(),
        })
    }

    fn context(&self, slot: &Slot, revision: u32) -> Result<Vec<u8>, RequestError> {
        serde_json::to_vec(&(VERSION, &self.account, slot, revision)).map_err(RequestError::Context)
    }

    fn seal(&self, slot: &Slot, revision: u32, login: &Login) -> Result<Secret, RequestError> {
        Ok(self.envelope.seal(
            &self.context(slot, revision)?,
            login.contents().expose().as_bytes(),
        )?)
    }

    fn open(&self, slot: &Slot, revision: u32, envelope: &Secret) -> Result<Login, RequestError> {
        if envelope.expose().len() > 349_526 {
            return Err(RequestError::TooLarge);
        }
        let opened = self
            .envelope
            .open(&self.context(slot, revision)?, envelope)?;
        let text = std::str::from_utf8(&opened).map_err(RequestError::Text)?;
        Ok(Login::parse(slot.engine(), Secret::from(text))?)
    }
}

pub(super) struct Endpoint<'a> {
    url: &'a str,
    core: Option<CoreClient>,
}

impl<'a> Endpoint<'a> {
    pub(super) const fn new(url: &'a str) -> Self {
        Self { url, core: None }
    }

    pub(super) fn client(&mut self, machine: MachineIdentity) -> Result<Client<'_>, RequestError> {
        let core = match &mut self.core {
            Some(core) => core,
            vacant @ None => {
                if !crate::core::protects_secrets(self.url) {
                    return Err(RequestError::Transport);
                }
                vacant.insert(CoreClient::new(self.url)?)
            }
        };
        Ok(Client {
            core,
            machine,
            cipher: OnceCell::new(),
        })
    }
}

pub(super) struct Client<'a> {
    core: &'a CoreClient,
    machine: MachineIdentity,
    cipher: OnceCell<Cipher>,
}

impl Client<'_> {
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

    pub(super) async fn renew(&self, slot: &Slot, revision: u32) -> Result<bool, RequestError> {
        let body = Read { slot, revision };
        match self
            .post::<Lease>("/v1/editor/credentials/renew", &body)
            .await
        {
            Ok(lease) => Ok(lease.granted),
            Err(RequestError::Refused {
                status: reqwest::StatusCode::NOT_FOUND,
            }) => Ok(false),
            Err(error) => Err(error),
        }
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
