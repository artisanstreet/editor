use super::AccessError;
use artisan_api::{EngineId, Secret};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Login {
    engine: EngineId,
    encoded: Secret,
}

#[derive(Deserialize)]
struct Cache {
    auth_mode: Option<String>,
    #[serde(rename = "OPENAI_API_KEY")]
    key: Option<Secret>,
    tokens: Option<Tokens>,
    last_refresh: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct Tokens {
    id_token: Secret,
    access_token: Secret,
    refresh_token: Secret,
    account_id: Option<String>,
}

#[derive(Serialize)]
#[serde(tag = "auth_mode")]
enum Codex {
    #[serde(rename = "apikey")]
    Key {
        #[serde(rename = "OPENAI_API_KEY")]
        key: Secret,
    },
    #[serde(rename = "chatgpt")]
    ChatGpt {
        tokens: Tokens,
        last_refresh: Option<String>,
    },
}

pub(super) fn valid_key(key: &str) -> bool {
    !key.is_empty() && key.len() <= 16_384 && key.bytes().all(|b| b.is_ascii_graphic())
}

fn codex(raw: &str) -> Result<Secret, AccessError> {
    let engine = EngineId::Codex;
    let cache: Cache =
        serde_json::from_str(raw).map_err(|source| AccessError::Decode { engine, source })?;
    let login = match (cache.auth_mode.as_deref(), cache.key, cache.tokens) {
        (None | Some("apikey"), Some(key), None) if valid_key(key.expose()) => Codex::Key { key },
        (None | Some("chatgpt"), None, Some(tokens))
            if [
                &tokens.id_token,
                &tokens.access_token,
                &tokens.refresh_token,
            ]
            .iter()
            .all(|value| !value.expose().trim().is_empty()) =>
        {
            Codex::ChatGpt {
                tokens,
                last_refresh: cache.last_refresh,
            }
        }
        _ => return Err(AccessError::Unsupported { engine }),
    };
    serde_json::to_string(&login)
        .map(Secret::new)
        .map_err(|source| AccessError::Encode { engine, source })
}

pub(super) const MAX_BYTES: usize = 262_144 - 28;

impl Login {
    pub fn parse(engine: EngineId, raw: Secret) -> Result<Self, AccessError> {
        if raw.expose().len() > MAX_BYTES {
            return Err(AccessError::TooLarge { engine });
        }
        let encoded = match engine {
            EngineId::Codex => codex(raw.expose())?,
            EngineId::Claude | EngineId::Antigravity => {
                if !valid_key(raw.expose()) {
                    return Err(AccessError::Unsupported { engine });
                }
                raw
            }
            EngineId::OpenCode => super::opencode::normalize(raw.expose())?
                .ok_or(AccessError::Unsupported { engine })?,
        };
        if encoded.expose().len() > MAX_BYTES {
            return Err(AccessError::TooLarge { engine });
        }
        Ok(Self { engine, encoded })
    }

    #[must_use]
    pub fn contents(&self) -> &Secret {
        &self.encoded
    }

    #[must_use]
    pub fn fingerprint(&self) -> String {
        hex::encode(Sha256::digest(self.encoded.expose().as_bytes()))
    }

    pub(super) const fn engine(&self) -> EngineId {
        self.engine
    }
}
