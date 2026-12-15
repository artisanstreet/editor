use artisan_api::{EngineId, Secret};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Credential {
    Openai { secret: Secret },
    Anthropic { secret: Secret },
    ClaudeToken { secret: Secret },
    Opencode { secret: Secret },
    Gemini { secret: Secret },
}

impl Credential {
    #[must_use]
    pub fn from_key(engine: EngineId, secret: Secret, setup_token: bool) -> Option<Self> {
        let credential = match (engine, setup_token) {
            (EngineId::Codex, false) => Self::Openai { secret },
            (EngineId::Claude, true) => Self::ClaudeToken { secret },
            (EngineId::Claude, false) => Self::Anthropic { secret },
            (EngineId::OpenCode, false) => Self::Opencode { secret },
            (EngineId::Antigravity, false) => Self::Gemini { secret },
            (_, true) => return None,
        };
        credential.valid().then_some(credential)
    }

    #[must_use]
    pub const fn engine(&self) -> EngineId {
        match self {
            Self::Openai { .. } => EngineId::Codex,
            Self::Anthropic { .. } | Self::ClaudeToken { .. } => EngineId::Claude,
            Self::Opencode { .. } => EngineId::OpenCode,
            Self::Gemini { .. } => EngineId::Antigravity,
        }
    }

    #[must_use]
    pub const fn secret(&self) -> &Secret {
        match self {
            Self::Openai { secret }
            | Self::Anthropic { secret }
            | Self::ClaudeToken { secret }
            | Self::Opencode { secret }
            | Self::Gemini { secret } => secret,
        }
    }

    #[must_use]
    pub fn valid(&self) -> bool {
        let value = self.secret().expose();
        (1..=16384).contains(&value.len()) && value.bytes().all(|byte| byte.is_ascii_graphic())
    }
}

impl Credential {
    pub(crate) fn configure(&self, command: &mut tokio::process::Command) {
        match self {
            Self::Openai { .. } => {
                command.args(["-c", "cli_auth_credentials_store=\"ephemeral\""]);
            }
            Self::Anthropic { secret } => {
                command
                    .env_remove("CLAUDE_CODE_OAUTH_TOKEN")
                    .env_remove("ANTHROPIC_AUTH_TOKEN")
                    .env("ANTHROPIC_API_KEY", secret.expose());
            }
            Self::ClaudeToken { secret } => {
                command
                    .env_remove("ANTHROPIC_API_KEY")
                    .env_remove("ANTHROPIC_AUTH_TOKEN")
                    .env("CLAUDE_CODE_OAUTH_TOKEN", secret.expose());
            }
            Self::Opencode { secret } => {
                command.env("OPENCODE_API_KEY", secret.expose());
            }
            Self::Gemini { secret } => {
                command.env("GEMINI_API_KEY", secret.expose());
            }
        }
    }
}

pub(crate) fn profile(
    home: &std::path::Path,
    credential: Option<&Credential>,
) -> std::path::PathBuf {
    match credential {
        Some(Credential::Gemini { .. }) => crate::home::forge_records(home).join("vault"),
        _ => home.to_owned(),
    }
}

#[derive(Debug, thiserror::Error)]
pub enum AuthenticateError {
    #[error("send the Codex vault sign-in")]
    Send(#[source] crate::process::SendError),
    #[error("read the Codex vault sign-in")]
    Read(#[source] crate::process::ReadError),
    #[error("Codex declined the saved API key")]
    Refused,
    #[error("Codex stopped during vault sign-in")]
    Exited,
}

pub(crate) async fn authenticate(
    process: &mut crate::process::EngineProcess,
    credential: Option<&Credential>,
) -> Result<(), AuthenticateError> {
    let Some(Credential::Openai { secret }) = credential else {
        return Ok(());
    };
    let id = "artisan-vault";
    let request = serde_json::json!({
        "method": "account/login/start",
        "id": id,
        "params": { "type": "apiKey", "apiKey": secret.expose() },
    });
    process
        .send(&request)
        .await
        .map_err(AuthenticateError::Send)?;
    while let Some(line) = process.next_line().await.map_err(AuthenticateError::Read)? {
        let Ok(message) = serde_json::from_str::<serde_json::Value>(&line) else {
            continue;
        };
        if message["id"] == id && message.get("method").is_none() {
            if message.get("error").is_some() || message["result"]["type"] != "apiKey" {
                return Err(AuthenticateError::Refused);
            }
            return Ok(());
        }
    }
    Err(AuthenticateError::Exited)
}
