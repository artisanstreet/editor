use super::{AccessError, Login, login::valid_key};
use artisan_api::{EngineId, Secret};
use serde_json::Value;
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

fn supported(entry: &Value) -> bool {
    let data = &entry["value"];
    let integration = entry["integrationID"].as_str();
    entry["id"].as_str().is_some_and(identifier)
        && integration.is_some_and(identifier)
        && entry["label"].is_string()
        && entry["active"].is_boolean()
        && match data["type"].as_str() {
            Some("key") => data["key"].as_str().is_some_and(valid_key),
            Some("oauth") if matches!(integration, Some("opencode" | "opencode-go")) => {
                data["access"].as_str().is_some_and(valid_key)
                    && data["refresh"].is_string()
                    && data["methodID"].is_string()
                    && data["expires"].is_u64()
            }
            _ => false,
        }
}

pub(super) fn normalize(raw: &str) -> Result<Option<Secret>, AccessError> {
    let mut values: Vec<Value> =
        serde_json::from_str(raw).map_err(|source| AccessError::Decode {
            engine: ENGINE,
            source,
        })?;
    if values.is_empty() {
        return Ok(None);
    }
    if !values.iter().all(supported) {
        return Err(AccessError::Unsupported { engine: ENGINE });
    }
    values.sort_by(|a, b| a["id"].as_str().cmp(&b["id"].as_str()));
    serde_json::to_string(&values)
        .map(Secret::new)
        .map(Some)
        .map_err(|source| AccessError::Encode {
            engine: ENGINE,
            source,
        })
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
    .map_err(|source| AccessError::Export(Box::new(source)))?;
    if !success {
        return Err(AccessError::Refused {
            operation: "export",
        });
    }
    normalize(&output)?
        .map(|raw| Login::parse(ENGINE, raw))
        .transpose()
}

pub(super) async fn import(binary: &Path, home: &Path, login: &Login) -> Result<(), AccessError> {
    let mut command = crate::account::engine_command(ENGINE, binary, home);
    command
        .args(["auth", "import", "--standalone"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = crate::process::owned_command(command, forge_isolation::Containment::Shared)
        .map_err(AccessError::Start)?;
    let mut stdin = child
        .stdin()
        .take()
        .expect("invariant: OpenCode import has piped stdin");
    let send = async {
        stdin
            .write_all(login.contents().expose().as_bytes())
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

pub(super) async fn replace(
    binary: &Path,
    home: &Path,
    expected: Option<&Login>,
    next: Option<&Login>,
) -> Result<(), AccessError> {
    if expected.is_some() {
        crate::account::opencode_logout(binary, home)
            .await
            .map_err(|source| AccessError::Export(Box::new(source)))?;
    }
    if let Some(login) = next
        && let Err(error) = import(binary, home, login).await
    {
        if let Some(old) = expected {
            import(binary, home, old).await?;
        }
        return Err(error);
    }
    Ok(())
}

pub(super) fn api_key(key: &Secret) -> Result<Login, AccessError> {
    let mut bytes = [0_u8; 16];
    getrandom::fill(&mut bytes).map_err(AccessError::Generate)?;
    let value = serde_json::json!([{
        "id": format!("cred_{}", hex::encode(bytes)),
        "integrationID": "opencode",
        "label": "OpenCode", "active": true,
        "value": { "type": "key", "key": key }
    }]);
    Login::parse(ENGINE, Secret::new(value.to_string()))
}
