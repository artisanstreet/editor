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

#[derive(Serialize, Deserialize)]
pub(super) struct ClaudeOAuth {
    #[serde(rename = "accessToken")]
    access_token: Secret,
    #[serde(rename = "refreshToken")]
    refresh_token: Secret,
    #[serde(rename = "expiresAt", skip_serializing_if = "Option::is_none")]
    expires_at: Option<u64>,
    #[serde(
        rename = "refreshTokenExpiresAt",
        skip_serializing_if = "Option::is_none"
    )]
    refresh_token_expires_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    scopes: Vec<String>,
    #[serde(rename = "subscriptionType", skip_serializing_if = "Option::is_none")]
    subscription_type: Option<String>,
    #[serde(
        rename = "subscriptionTypeSource",
        skip_serializing_if = "Option::is_none"
    )]
    subscription_type_source: Option<String>,
    #[serde(rename = "rateLimitTier", skip_serializing_if = "Option::is_none")]
    rate_limit_tier: Option<String>,
    #[serde(rename = "accountUuid", skip_serializing_if = "Option::is_none")]
    account_uuid: Option<String>,
    #[serde(rename = "organizationUuid", skip_serializing_if = "Option::is_none")]
    organization_uuid: Option<String>,
}

#[derive(Serialize, Deserialize)]
pub(super) struct ClaudeAccount {
    #[serde(rename = "accountUuid", skip_serializing_if = "Option::is_none")]
    account_uuid: Option<String>,
    #[serde(rename = "emailAddress", skip_serializing_if = "Option::is_none")]
    email_address: Option<String>,
    #[serde(rename = "organizationUuid", skip_serializing_if = "Option::is_none")]
    organization_uuid: Option<String>,
    #[serde(rename = "organizationName", skip_serializing_if = "Option::is_none")]
    organization_name: Option<String>,
    #[serde(rename = "displayName", skip_serializing_if = "Option::is_none")]
    display_name: Option<String>,
    #[serde(rename = "fullName", skip_serializing_if = "Option::is_none")]
    full_name: Option<String>,
    #[serde(rename = "billingType", skip_serializing_if = "Option::is_none")]
    billing_type: Option<String>,
    #[serde(rename = "organizationRole", skip_serializing_if = "Option::is_none")]
    organization_role: Option<String>,
    #[serde(rename = "organizationType", skip_serializing_if = "Option::is_none")]
    organization_type: Option<String>,
    #[serde(
        rename = "organizationRateLimitTier",
        skip_serializing_if = "Option::is_none"
    )]
    organization_rate_limit_tier: Option<String>,
    #[serde(rename = "planDisplayName", skip_serializing_if = "Option::is_none")]
    plan_display_name: Option<String>,
    #[serde(
        rename = "hasExtraUsageEnabled",
        skip_serializing_if = "Option::is_none"
    )]
    has_extra_usage_enabled: Option<bool>,
}

#[derive(Serialize, Deserialize)]
pub(super) struct ClaudeSession {
    #[serde(rename = "claudeAiOauth")]
    pub(super) oauth: ClaudeOAuth,
    #[serde(rename = "oauthAccount", skip_serializing_if = "Option::is_none")]
    pub(super) account: Option<ClaudeAccount>,
}

pub(super) enum ClaudeLogin {
    ApiKey,
    OAuth(Box<ClaudeSession>),
}

#[derive(Serialize, Deserialize)]
struct AntigravityToken {
    access_token: Secret,
    #[serde(skip_serializing_if = "Option::is_none")]
    token_type: Option<String>,
    refresh_token: Secret,
    #[serde(skip_serializing_if = "Option::is_none")]
    expiry: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    expires_in: Option<u64>,
}

#[derive(Serialize, Deserialize)]
struct AntigravitySession {
    token: AntigravityToken,
    #[serde(skip_serializing_if = "Option::is_none")]
    auth_method: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    id_token_email: Option<String>,
}

pub(super) enum AntigravityLogin {
    ApiKey,
    OAuth,
}

pub(super) fn valid_key(key: &str) -> bool {
    !key.is_empty()
        && !key.starts_with('{')
        && key.len() <= 16_384
        && key.bytes().all(|b| b.is_ascii_graphic())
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

fn validate_claude_oauth(oauth: &ClaudeOAuth) -> Result<(), AccessError> {
    if oauth.access_token.expose().trim().is_empty()
        || oauth.refresh_token.expose().trim().is_empty()
    {
        return Err(AccessError::Unsupported {
            engine: EngineId::Claude,
        });
    }
    Ok(())
}

fn encode_claude_session(session: &ClaudeSession) -> Result<Secret, AccessError> {
    validate_claude_oauth(&session.oauth)?;
    serde_json::to_string(session)
        .map(Secret::new)
        .map_err(|source| AccessError::Encode {
            engine: EngineId::Claude,
            source,
        })
}

fn claude(raw: Secret) -> Result<Secret, AccessError> {
    let engine = EngineId::Claude;
    if raw.expose().starts_with('{') {
        let session: ClaudeSession = serde_json::from_str(raw.expose())
            .map_err(|source| AccessError::Decode { engine, source })?;
        encode_claude_session(&session)
    } else if valid_key(raw.expose()) {
        Ok(raw)
    } else {
        Err(AccessError::Unsupported { engine })
    }
}

fn antigravity(raw: Secret) -> Result<Secret, AccessError> {
    let engine = EngineId::Antigravity;
    if raw.expose().starts_with('{') {
        let session: AntigravitySession = serde_json::from_str(raw.expose())
            .map_err(|source| AccessError::Decode { engine, source })?;
        if session.token.access_token.expose().trim().is_empty()
            || session.token.refresh_token.expose().trim().is_empty()
        {
            return Err(AccessError::Unsupported { engine });
        }
        serde_json::to_string(&session)
            .map(Secret::new)
            .map_err(|source| AccessError::Encode { engine, source })
    } else if valid_key(raw.expose()) {
        Ok(raw)
    } else {
        Err(AccessError::Unsupported { engine })
    }
}

pub(super) const MAX_BYTES: usize = 262_144 - 28;

impl Login {
    pub fn parse(engine: EngineId, raw: Secret) -> Result<Self, AccessError> {
        if raw.expose().len() > MAX_BYTES {
            return Err(AccessError::TooLarge { engine });
        }
        let encoded = match engine {
            EngineId::Codex => codex(raw.expose())?,
            EngineId::Claude => claude(raw)?,
            EngineId::Antigravity => antigravity(raw)?,
            EngineId::OpenCode => super::opencode::normalize(raw.expose())?
                .ok_or(AccessError::Unsupported { engine })?,
        };
        if encoded.expose().len() > MAX_BYTES {
            return Err(AccessError::TooLarge { engine });
        }
        Ok(Self { engine, encoded })
    }

    pub(super) fn api_key(engine: EngineId, raw: Secret) -> Result<Self, AccessError> {
        if raw.expose().len() > MAX_BYTES {
            return Err(AccessError::TooLarge { engine });
        }
        if !valid_key(raw.expose()) {
            return Err(AccessError::Unsupported { engine });
        }
        Ok(Self {
            engine,
            encoded: raw,
        })
    }

    pub(super) fn claude_session(
        oauth: ClaudeOAuth,
        account: Option<ClaudeAccount>,
    ) -> Result<Self, AccessError> {
        let encoded = encode_claude_session(&ClaudeSession { oauth, account })?;
        if encoded.expose().len() > MAX_BYTES {
            return Err(AccessError::TooLarge {
                engine: EngineId::Claude,
            });
        }
        Ok(Self {
            engine: EngineId::Claude,
            encoded,
        })
    }

    pub(super) fn claude(&self) -> Result<ClaudeLogin, AccessError> {
        if !self.encoded.expose().starts_with('{') {
            return Ok(ClaudeLogin::ApiKey);
        }
        let session: ClaudeSession =
            serde_json::from_str(self.encoded.expose()).map_err(|source| AccessError::Decode {
                engine: EngineId::Claude,
                source,
            })?;
        Ok(ClaudeLogin::OAuth(Box::new(session)))
    }

    pub(super) fn antigravity(&self) -> AntigravityLogin {
        if self.encoded.expose().starts_with('{') {
            AntigravityLogin::OAuth
        } else {
            AntigravityLogin::ApiKey
        }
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
