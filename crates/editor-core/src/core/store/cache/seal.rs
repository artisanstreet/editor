use super::super::{Core, EntryGate};
use crate::core::config_file;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chacha20poly1305::{AeadInOut as _, ChaCha20Poly1305, KeyInit as _, Nonce};
use serde::{Serialize, de::DeserializeOwned};
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use zeroize::Zeroizing;

const PLAIN_LIMIT: usize = 2 * 1024 * 1024;
const PACKED_LIMIT: usize = 512 * 1024;
const VERSION: &[u8] = b"com.artisanstreet.editor.workspace.v1";

#[derive(Debug, thiserror::Error)]
pub(super) enum OpenError {
    #[cfg(not(target_arch = "wasm32"))]
    #[error("the signed-in Editor lost its cached session")]
    NoSession,
    #[cfg(target_arch = "wasm32")]
    #[error("open the browser tab's session storage")]
    NoStorage,
    #[cfg(target_arch = "wasm32")]
    #[error("the browser denied {step} in session storage: {reason}")]
    Storage { step: &'static str, reason: String },
    #[cfg(target_arch = "wasm32")]
    #[error("generate the browser tab's cache key")]
    Random(#[source] getrandom::Error),
}

#[derive(Debug, thiserror::Error)]
pub(super) enum LoadError {
    #[error("read the saved workspace")]
    Read(#[source] config_file::ReadConfigError),
    #[error("the saved workspace exceeds the cache limit")]
    TooLarge,
    #[error("decode the saved workspace")]
    Base64(#[source] base64::DecodeError),
    #[error("the saved workspace ended before its nonce")]
    Truncated,
    #[error("verify the saved workspace for this session")]
    Verify(#[source] chacha20poly1305::Error),
    #[error("decompress the saved workspace")]
    Unpack(#[source] std::io::Error),
    #[error("read the saved workspace data")]
    Data(#[source] serde_json::Error),
}

#[derive(Debug, thiserror::Error)]
pub(super) enum SaveError {
    #[error("encode the workspace")]
    Encode(#[source] serde_json::Error),
    #[error("the workspace exceeds the cache limit")]
    TooLarge,
    #[error("compress the workspace")]
    Pack(#[source] std::io::Error),
    #[error("generate a nonce for the saved workspace")]
    Random(#[source] getrandom::Error),
    #[error("encrypt the workspace")]
    Encrypt(#[source] chacha20poly1305::Error),
    #[error("write the saved workspace")]
    Write(#[source] config_file::WriteConfigError),
}

#[derive(Clone)]
pub(super) struct Seal(Arc<ChaCha20Poly1305>);

impl Seal {
    fn from_secret(secret: &[u8], account: &str) -> Self {
        let derived = hkdf::Hkdf::<sha2::Sha256>::new(Some(VERSION), secret);
        let mut key = Zeroizing::new([0_u8; 32]);
        derived
            .expand(account.as_bytes(), key.as_mut())
            .expect("invariant: HKDF supports a 32-byte workspace key");
        Self(Arc::new(ChaCha20Poly1305::new((&*key).into())))
    }

    pub(super) fn open(core: &Core) -> Result<Option<Self>, OpenError> {
        match &core.gate {
            EntryGate::Ready { account_id } => {
                #[cfg(not(target_arch = "wasm32"))]
                let secret = core.account.session().ok_or(OpenError::NoSession)?;
                #[cfg(target_arch = "wasm32")]
                let secret = browser_secret()?;
                Ok(Some(Self::from_secret(
                    secret.as_str().as_bytes(),
                    account_id,
                )))
            }
            #[cfg(not(target_arch = "wasm32"))]
            EntryGate::Local => Ok(core
                .identities
                .as_ref()
                .map(|own| Self::from_secret(own.classical.key.expose().as_bytes(), "local"))),
            #[cfg(target_arch = "wasm32")]
            EntryGate::Local => Ok(None),
            EntryGate::Restoring | EntryGate::SignedOut => Ok(None),
        }
    }

    pub(super) fn slot(&self, path: PathBuf, binding: String) -> Slot {
        Slot {
            path,
            seal: self.clone(),
            binding,
        }
    }
}

#[cfg(target_arch = "wasm32")]
fn browser_secret() -> Result<String, OpenError> {
    const KEY: &str = "com.artisanstreet.editor.workspace.v1";
    let storage_error = |step| {
        move |reason| OpenError::Storage {
            step,
            reason: format!("{reason:?}"),
        }
    };
    let storage = web_sys::window()
        .ok_or(OpenError::NoStorage)?
        .session_storage()
        .map_err(storage_error("opening the cache"))?
        .ok_or(OpenError::NoStorage)?;
    if let Some(key) = storage
        .get_item(KEY)
        .map_err(storage_error("loading the workspace key"))?
    {
        return Ok(key);
    }
    let mut bytes = [0_u8; 32];
    getrandom::fill(&mut bytes).map_err(OpenError::Random)?;
    let key = URL_SAFE_NO_PAD.encode(bytes);
    storage
        .set_item(KEY, &key)
        .map_err(storage_error("saving the workspace key"))?;
    Ok(key)
}

#[derive(Clone)]
pub(super) struct Slot {
    pub(super) path: PathBuf,
    seal: Seal,
    binding: String,
}

impl Slot {
    pub(super) fn read<T: DeserializeOwned>(&self) -> Result<Option<T>, LoadError> {
        let Some(bytes) =
            config_file::read::<Option<String>>(&self.path).map_err(LoadError::Read)?
        else {
            return Ok(None);
        };
        if bytes.len() > 2 * PACKED_LIMIT {
            return Err(LoadError::TooLarge);
        }
        let blob = URL_SAFE_NO_PAD.decode(bytes).map_err(LoadError::Base64)?;
        let (nonce, data) = blob.split_first_chunk::<12>().ok_or(LoadError::Truncated)?;
        let mut plain = data.to_vec();
        self.seal
            .0
            .decrypt_in_place(nonce.into(), self.binding.as_bytes(), &mut plain)
            .map_err(LoadError::Verify)?;
        let mut content = Vec::new();
        zstd::stream::read::Decoder::new(plain.as_slice())
            .map_err(LoadError::Unpack)?
            .take((PLAIN_LIMIT + 1) as u64)
            .read_to_end(&mut content)
            .map_err(LoadError::Unpack)?;
        if content.len() > PLAIN_LIMIT {
            return Err(LoadError::TooLarge);
        }
        serde_json::from_slice(&content)
            .map(Some)
            .map_err(LoadError::Data)
    }

    pub(super) fn write(&self, value: &impl Serialize) -> Result<(), SaveError> {
        let content = serde_json::to_vec(value).map_err(SaveError::Encode)?;
        if content.len() > PLAIN_LIMIT {
            return Err(SaveError::TooLarge);
        }
        let mut sealed =
            zstd::stream::encode_all(content.as_slice(), 1).map_err(SaveError::Pack)?;
        if sealed.len() > PACKED_LIMIT {
            return Err(SaveError::TooLarge);
        }
        let mut nonce = Nonce::default();
        getrandom::fill(&mut nonce).map_err(SaveError::Random)?;
        self.seal
            .0
            .encrypt_in_place(&nonce, self.binding.as_bytes(), &mut sealed)
            .map_err(SaveError::Encrypt)?;
        let mut blob = nonce.to_vec();
        blob.append(&mut sealed);
        config_file::write(&self.path, &URL_SAFE_NO_PAD.encode(blob)).map_err(SaveError::Write)
    }
}

pub(super) fn erase(path: &Path) -> Result<(), SaveError> {
    config_file::write(path, &()).map_err(SaveError::Write)
}
