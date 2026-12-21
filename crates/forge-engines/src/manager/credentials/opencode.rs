use super::{AccessError, Login, login::valid_key};
use artisan_api::{EngineId, Secret};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::AsyncWriteExt;

const ENGINE: EngineId = EngineId::OpenCode;
const TIMEOUT: Duration = Duration::from_secs(30);

fn identifier(value: &str) -> bool {
    !value.is_empty()
        && !value.starts_with('-')
        && value.len() <= 256
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

#[derive(Deserialize, Serialize, PartialEq, Eq)]
struct Account {
    id: String,
    #[serde(rename = "integrationID")]
    integration: String,
    label: String,
    active: bool,
    value: Value,
}

impl Account {
    fn supported(&self) -> bool {
        identifier(&self.id)
            && identifier(&self.integration)
            && match self.value["type"].as_str() {
                Some("key") => self.value["key"].as_str().is_some_and(valid_key),
                Some("oauth")
                    if matches!(self.integration.as_str(), "opencode" | "opencode-go") =>
                {
                    self.value["access"].as_str().is_some_and(valid_key)
                        && self.value["refresh"].is_string()
                        && self.value["methodID"].is_string()
                        && self.value["expires"].is_u64()
                }
                _ => false,
            }
    }

    fn same_login(&self, other: &Self) -> bool {
        self.id == other.id
            && self.integration == other.integration
            && self.label == other.label
            && self.value == other.value
    }

    async fn command(
        &self,
        binary: &Path,
        home: &Path,
        operation: &'static str,
    ) -> Result<(), AccessError> {
        let (success, _, _) = crate::account::run_short(
            ENGINE,
            binary,
            home,
            &[
                "auth",
                operation,
                "--standalone",
                &self.integration,
                &self.id,
            ],
            TIMEOUT,
        )
        .await
        .map_err(|source| AccessError::Command {
            operation,
            source: Box::new(source),
        })?;
        if !success {
            return Err(AccessError::Refused { operation });
        }
        Ok(())
    }
}

fn decode(raw: &str) -> Result<Vec<Account>, AccessError> {
    let mut values: Vec<Account> =
        serde_json::from_str(raw).map_err(|source| AccessError::Decode {
            engine: ENGINE,
            source,
        })?;
    let mut ids = HashSet::new();
    let mut active = HashSet::new();
    if !values.iter().all(|account| {
        account.supported()
            && ids.insert(&account.id)
            && (!account.active || active.insert(&account.integration))
    }) {
        return Err(AccessError::Unsupported { engine: ENGINE });
    }
    values.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(values)
}

fn encode(values: &impl Serialize) -> Result<Secret, AccessError> {
    serde_json::to_string(values)
        .map(Secret::new)
        .map_err(|source| AccessError::Encode {
            engine: ENGINE,
            source,
        })
}

fn accounts(login: Option<&Login>) -> Result<Vec<Account>, AccessError> {
    match login {
        Some(login) => decode(login.contents().expose()),
        None => Ok(Vec::new()),
    }
}

pub(super) fn normalize(raw: &str) -> Result<Option<Secret>, AccessError> {
    let values = decode(raw)?;
    if values.is_empty() {
        return Ok(None);
    }
    encode(&values).map(Some)
}

pub(super) async fn load(binary: &Path, home: &Path) -> Result<Option<Login>, AccessError> {
    let (success, output, _) = crate::account::run_short(
        ENGINE,
        binary,
        home,
        &["auth", "export", "--standalone"],
        TIMEOUT,
    )
    .await
    .map_err(|source| AccessError::Command {
        operation: "export",
        source: Box::new(source),
    })?;
    if !success {
        return Err(AccessError::Refused {
            operation: "export",
        });
    }
    normalize(&output)?
        .map(|raw| Login::parse(ENGINE, raw))
        .transpose()
}

async fn import(binary: &Path, home: &Path, encoded: &Secret) -> Result<(), AccessError> {
    let mut command = crate::account::engine_command(ENGINE, binary, home);
    command
        .args(["auth", "import", "--standalone"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = crate::process::owned_command(
        command,
        forge_isolation::Containment::Shared,
        crate::process::WindowsPrograms::for_checks(),
    )
    .map_err(AccessError::Start)?;
    let mut stdin = child
        .stdin()
        .take()
        .expect("invariant: OpenCode import has piped stdin");
    let send = async {
        stdin
            .write_all(encoded.expose().as_bytes())
            .await
            .map_err(AccessError::Import)?;
        drop(stdin);
        let status = child.wait().await.map_err(AccessError::Import)?;
        if !status.success() {
            return Err(AccessError::Refused {
                operation: "import",
            });
        }
        Ok(())
    };
    let result = tokio::time::timeout(TIMEOUT, send).await;
    child.end().await;
    result.map_err(AccessError::Timeout)?
}

async fn update(
    binary: &Path,
    home: &Path,
    before: &[Account],
    after: &[Account],
) -> Result<(), AccessError> {
    for old in before {
        if after
            .iter()
            .any(|new| old.id == new.id && !new.same_login(old))
        {
            old.command(binary, home, "logout").await?;
        }
    }
    let added: Vec<_> = after
        .iter()
        .filter(|new| !before.iter().any(|old| new.same_login(old)))
        .collect();
    if !added.is_empty() {
        import(binary, home, &encode(&added)?).await?;
    }
    for new in after {
        if new.active && !before.iter().any(|old| old.active && new.same_login(old)) {
            new.command(binary, home, "switch").await?;
        }
    }
    for old in before {
        if !after.iter().any(|new| old.id == new.id) {
            old.command(binary, home, "logout").await?;
        }
    }
    Ok(())
}

pub(super) async fn replace(
    binary: &Path,
    home: &Path,
    expected: Option<&Login>,
    next: Option<&Login>,
) -> Result<(), AccessError> {
    let before = accounts(expected)?;
    let after = accounts(next)?;
    let result = update(binary, home, &before, &after).await;
    let actual = load(binary, home).await?;
    if actual.as_ref() == next {
        return Ok(());
    }
    let current = accounts(actual.as_ref())?;
    if current.iter().all(|account| {
        before
            .iter()
            .chain(&after)
            .any(|known| known.same_login(account))
    }) {
        update(binary, home, &current, &before).await?;
    }
    result?;
    Err(AccessError::Rejected { engine: ENGINE })
}

pub(super) fn api_key(previous: Option<&Login>, key: &Secret) -> Result<Login, AccessError> {
    let mut entries = accounts(previous)?;
    let same_key = entries.iter().position(|entry| {
        entry.integration == "opencode"
            && entry.value["type"] == "key"
            && entry.value["key"] == key.expose()
    });
    let current = entries.iter().position(|entry| {
        entry.integration == "opencode"
            && entry.active
            && entry.label == "OpenCode"
            && entry.value["type"] == "key"
    });
    for entry in entries
        .iter_mut()
        .filter(|entry| entry.integration == "opencode")
    {
        entry.active = false;
    }
    if let Some(index) = same_key {
        entries[index].active = true;
    } else {
        if let Some(index) = current {
            entries.remove(index);
        }
        let mut bytes = [0_u8; 16];
        getrandom::fill(&mut bytes).map_err(AccessError::Generate)?;
        entries.push(Account {
            id: format!("cred_{}", hex::encode(bytes)),
            integration: "opencode".to_owned(),
            label: "OpenCode".to_owned(),
            active: true,
            value: serde_json::json!({ "type": "key", "key": key }),
        });
    }
    Login::parse(ENGINE, encode(&entries)?)
}

pub(super) async fn set_key(binary: &Path, home: &Path, key: &Secret) -> Result<(), AccessError> {
    let previous = load(binary, home).await?;
    let next = api_key(previous.as_ref(), key)?;
    if previous.as_ref() != Some(&next) {
        replace(binary, home, previous.as_ref(), Some(&next)).await?;
    }
    Ok(())
}
