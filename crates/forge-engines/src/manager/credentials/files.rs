use super::{
    AccessError, Login, Stored,
    login::{AntigravityLogin, ClaudeAccount, ClaudeLogin, ClaudeOAuth, ClaudeSession, MAX_BYTES},
};
use artisan_api::{EngineId, Secret};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

const API_KEY: &str = ".artisan/api-key";
const CODEX: &str = ".codex/auth.json";
const CLAUDE_CREDENTIALS: &str = ".claude/.credentials.json";
const CLAUDE_STATE: &str = ".claude/.claude.json";
const ANTIGRAVITY_TOKEN: &str = ".gemini/antigravity-cli/antigravity-oauth-token";
const SETTINGS: &str = ".gemini/antigravity-cli/settings.json";
const CLAUDE_STATE_MAX_BYTES: usize = 16 * 1024 * 1024;

#[cfg(target_os = "macos")]
const KEYCHAIN_ITEM_NOT_FOUND: i32 = 44;

fn linked(metadata: &std::fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if metadata.is_file() && metadata.nlink() != 1 {
            return true;
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    metadata.is_symlink()
}

pub(super) fn check(home: &Path, relative: &str) -> Result<PathBuf, AccessError> {
    let target = home.join(relative);
    let root = home
        .ancestors()
        .find(|path| path.ends_with("engines"))
        .unwrap_or(home);
    for path in target.ancestors() {
        match std::fs::symlink_metadata(path) {
            Ok(meta) if linked(&meta) || !(meta.is_file() || meta.is_dir()) => {
                return Err(AccessError::Linked {
                    path: path.to_owned(),
                });
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(source) => {
                return Err(AccessError::Read {
                    path: path.to_owned(),
                    source,
                });
            }
        }
        if path == root {
            break;
        }
    }
    Ok(target)
}

fn read_capped(
    home: &Path,
    relative: &str,
    engine: EngineId,
    max_bytes: usize,
) -> Result<Option<Secret>, AccessError> {
    let path = check(home, relative)?;
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(rustix::fs::OFlags::NOFOLLOW.bits().cast_signed());
    }
    let file = match options.open(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(source) => return Err(AccessError::Read { path, source }),
    };
    let mut text = String::new();
    file.take((max_bytes + 1) as u64)
        .read_to_string(&mut text)
        .map_err(|source| AccessError::Read { path, source })?;
    if text.len() > max_bytes {
        return Err(AccessError::TooLarge { engine });
    }
    Ok(Some(Secret::new(text)))
}

fn read(home: &Path, relative: &str, engine: EngineId) -> Result<Option<Secret>, AccessError> {
    read_capped(home, relative, engine, MAX_BYTES)
}

#[cfg(target_os = "macos")]
fn claude_keychain_target(home: &Path) -> (String, String) {
    let service = crate::account::keychain_service(&home.join(".claude").display().to_string());
    let user = std::env::var("USER").unwrap_or_else(|_| "claude-code-user".to_owned());
    (service, user)
}

#[cfg(target_os = "macos")]
fn read_claude_keychain(home: &Path) -> Result<Option<Secret>, AccessError> {
    let (service, user) = claude_keychain_target(home);
    let output = std::process::Command::new("/usr/bin/security")
        .args(["find-generic-password", "-a", &user, "-w", "-s", &service])
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|source| AccessError::Keychain {
            service: service.clone(),
            source,
        })?;
    match output.status.code() {
        Some(0) => {
            let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
            if text.len() > MAX_BYTES {
                return Err(AccessError::TooLarge {
                    engine: EngineId::Claude,
                });
            }
            Ok((!text.is_empty()).then(|| Secret::new(text)))
        }
        Some(KEYCHAIN_ITEM_NOT_FOUND) => Ok(None),
        Some(_) | None => Err(AccessError::KeychainRefused {
            service,
            status: output.status,
        }),
    }
}

#[cfg(not(target_os = "macos"))]
#[expect(
    clippy::unnecessary_wraps,
    reason = "matches the macOS Keychain reader"
)]
fn read_claude_keychain(_home: &Path) -> Result<Option<Secret>, AccessError> {
    Ok(None)
}

#[cfg(target_os = "macos")]
fn remove_claude_keychain(home: &Path) -> Result<(), AccessError> {
    let (service, user) = claude_keychain_target(home);
    let output = std::process::Command::new("/usr/bin/security")
        .args(["delete-generic-password", "-a", &user, "-s", &service])
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|source| AccessError::Keychain {
            service: service.clone(),
            source,
        })?;
    match output.status.code() {
        Some(0 | KEYCHAIN_ITEM_NOT_FOUND) => Ok(()),
        Some(_) | None => Err(AccessError::KeychainRefused {
            service,
            status: output.status,
        }),
    }
}

#[cfg(not(target_os = "macos"))]
#[expect(
    clippy::unnecessary_wraps,
    reason = "matches the macOS Keychain remover"
)]
fn remove_claude_keychain(_home: &Path) -> Result<(), AccessError> {
    Ok(())
}

fn parse_object(
    raw: &Secret,
    engine: EngineId,
) -> Result<serde_json::Map<String, serde_json::Value>, AccessError> {
    serde_json::from_str(raw.expose()).map_err(|source| AccessError::Decode { engine, source })
}

fn claude_oauth_from_json(raw: &Secret) -> Result<Option<ClaudeOAuth>, AccessError> {
    let engine = EngineId::Claude;
    let mut map = parse_object(raw, engine)?;
    let Some(value) = map.remove("claudeAiOauth") else {
        return Ok(None);
    };
    if value.is_null() {
        return Ok(None);
    }
    serde_json::from_value(value)
        .map(Some)
        .map_err(|source| AccessError::Decode { engine, source })
}

fn load_claude_account(home: &Path) -> Result<Option<ClaudeAccount>, AccessError> {
    let engine = EngineId::Claude;
    let Some(raw) = read_capped(home, CLAUDE_STATE, engine, CLAUDE_STATE_MAX_BYTES)? else {
        return Ok(None);
    };
    let mut map = parse_object(&raw, engine)?;
    let Some(value) = map.remove("oauthAccount") else {
        return Ok(None);
    };
    if value.is_null() {
        return Ok(None);
    }
    serde_json::from_value(value)
        .map(Some)
        .map_err(|source| AccessError::Decode { engine, source })
}

fn claude_oauth(home: &Path) -> Result<Option<ClaudeOAuth>, AccessError> {
    if let Some(raw) = read_claude_keychain(home)?
        && let Some(oauth) = claude_oauth_from_json(&raw)?
    {
        return Ok(Some(oauth));
    }
    match read(home, CLAUDE_CREDENTIALS, EngineId::Claude)? {
        Some(file) => claude_oauth_from_json(&file),
        None => Ok(None),
    }
}

fn load_claude(home: &Path) -> Result<Stored, AccessError> {
    if let Some(key) = load_key(EngineId::Claude, home)? {
        return Ok(Stored::Present(key));
    }
    match claude_oauth(home)? {
        None => Ok(Stored::Absent),
        Some(oauth) if oauth.revoked() => Ok(Stored::Revoked),
        Some(oauth) => {
            Login::claude_session(oauth, load_claude_account(home)?).map(Stored::Present)
        }
    }
}

fn save_claude_account(home: &Path, account: Option<&ClaudeAccount>) -> Result<(), AccessError> {
    let engine = EngineId::Claude;
    let existing = read_capped(home, CLAUDE_STATE, engine, CLAUDE_STATE_MAX_BYTES)?;
    match (existing, account) {
        (None, None) => Ok(()),
        (existing, Some(account)) => {
            let mut map = match existing {
                Some(raw) => parse_object(&raw, engine)?,
                None => serde_json::Map::new(),
            };
            let value = serde_json::to_value(account)
                .map_err(|source| AccessError::Encode { engine, source })?;
            map.insert("oauthAccount".into(), value);
            let bytes = serde_json::to_vec(&map)
                .map_err(|source| AccessError::Encode { engine, source })?;
            artisan_paths::private::write_file(&check(home, CLAUDE_STATE)?, &bytes)?;
            Ok(())
        }
        (Some(raw), None) => {
            let mut map = parse_object(&raw, engine)?;
            if map.remove("oauthAccount").is_some() {
                let bytes = serde_json::to_vec(&map)
                    .map_err(|source| AccessError::Encode { engine, source })?;
                artisan_paths::private::write_file(&check(home, CLAUDE_STATE)?, &bytes)?;
            }
            Ok(())
        }
    }
}

fn save_claude_oauth(home: &Path, session: &ClaudeSession) -> Result<(), AccessError> {
    let engine = EngineId::Claude;
    remove_file(check(home, API_KEY)?)?;
    remove_claude_keychain(home)?;
    let mut map = match read(home, CLAUDE_CREDENTIALS, engine)? {
        Some(raw) => parse_object(&raw, engine)?,
        None => serde_json::Map::new(),
    };
    let oauth = serde_json::to_value(&session.oauth)
        .map_err(|source| AccessError::Encode { engine, source })?;
    map.insert("claudeAiOauth".into(), oauth);
    let bytes =
        serde_json::to_vec(&map).map_err(|source| AccessError::Encode { engine, source })?;
    artisan_paths::private::write_file(&check(home, CLAUDE_CREDENTIALS)?, &bytes)?;
    save_claude_account(home, session.account.as_ref())
}

fn remove_claude_oauth(home: &Path) -> Result<(), AccessError> {
    let engine = EngineId::Claude;
    remove_claude_keychain(home)?;
    if let Some(raw) = read(home, CLAUDE_CREDENTIALS, engine)? {
        let mut map = parse_object(&raw, engine)?;
        if map.remove("claudeAiOauth").is_some() {
            if map.is_empty() {
                remove_file(check(home, CLAUDE_CREDENTIALS)?)?;
            } else {
                let bytes = serde_json::to_vec(&map)
                    .map_err(|source| AccessError::Encode { engine, source })?;
                artisan_paths::private::write_file(&check(home, CLAUDE_CREDENTIALS)?, &bytes)?;
            }
        }
    }
    save_claude_account(home, None)
}

fn load_antigravity(home: &Path) -> Result<Option<Login>, AccessError> {
    if let Some(key) = load_key(EngineId::Antigravity, home)? {
        return Ok(Some(key));
    }
    read(home, ANTIGRAVITY_TOKEN, EngineId::Antigravity)?
        .map(|raw| Login::parse(EngineId::Antigravity, raw))
        .transpose()
}

pub(super) fn load_key(engine: EngineId, home: &Path) -> Result<Option<Login>, AccessError> {
    read(home, API_KEY, engine)?
        .map(|raw| Login::api_key(engine, raw))
        .transpose()
}

pub(super) fn remove_key(home: &Path, engine: EngineId) -> Result<(), AccessError> {
    let path = check(home, API_KEY)?;
    if engine == EngineId::Antigravity {
        gemini(home, false)?;
    }
    remove_file(path)
}

pub(super) fn load(engine: EngineId, home: &Path) -> Result<Stored, AccessError> {
    match engine {
        EngineId::Codex => read(home, CODEX, engine)?
            .map(|raw| Login::parse(engine, raw))
            .transpose()
            .map(Stored::from),
        EngineId::Claude => load_claude(home),
        EngineId::Antigravity => load_antigravity(home).map(Stored::from),
        EngineId::OpenCode => unreachable!("OpenCode uses its own credential service"),
    }
}

fn gemini(home: &Path, enable: bool) -> Result<(), AccessError> {
    let engine = EngineId::Antigravity;
    let mut settings = match read(home, SETTINGS, engine)? {
        Some(raw) => parse_object(&raw, engine)?,
        None => serde_json::Map::new(),
    };
    match settings
        .get("modelProvider")
        .and_then(serde_json::Value::as_str)
    {
        Some("gemini") if !enable => {
            settings.remove("modelProvider");
        }
        None if enable => {
            settings.insert("modelProvider".into(), "gemini".into());
        }
        Some("gemini") | None => return Ok(()),
        Some(_) if !enable => return Ok(()),
        Some(_) => return Err(AccessError::Unsupported { engine }),
    }
    let bytes = serde_json::to_vec_pretty(&settings)
        .map_err(|source| AccessError::Encode { engine, source })?;
    artisan_paths::private::write_file(&check(home, SETTINGS)?, &bytes)?;
    Ok(())
}

pub(super) fn save(home: &Path, login: &Login) -> Result<(), AccessError> {
    match login.engine() {
        EngineId::Codex => {
            let path = check(home, CODEX)?;
            artisan_paths::private::write_file(&path, login.contents().expose().as_bytes())?;
            Ok(())
        }
        EngineId::Claude => match login.claude()? {
            ClaudeLogin::ApiKey => {
                let path = check(home, API_KEY)?;
                artisan_paths::private::write_file(&path, login.contents().expose().as_bytes())?;
                remove_claude_oauth(home)
            }
            ClaudeLogin::OAuth(session) => save_claude_oauth(home, &session),
        },
        EngineId::Antigravity => match login.antigravity() {
            AntigravityLogin::ApiKey => {
                let path = check(home, API_KEY)?;
                gemini(home, true)?;
                artisan_paths::private::write_file(&path, login.contents().expose().as_bytes())?;
                remove_file(check(home, ANTIGRAVITY_TOKEN)?)
            }
            AntigravityLogin::OAuth => {
                let path = check(home, ANTIGRAVITY_TOKEN)?;
                gemini(home, false)?;
                remove_file(check(home, API_KEY)?)?;
                artisan_paths::private::write_file(&path, login.contents().expose().as_bytes())?;
                Ok(())
            }
        },
        EngineId::OpenCode => unreachable!("OpenCode uses its own credential service"),
    }
}

pub(super) fn remove(home: &Path, engine: EngineId) -> Result<(), AccessError> {
    match engine {
        EngineId::Codex => remove_file(check(home, CODEX)?),
        EngineId::Claude => {
            remove_file(check(home, API_KEY)?)?;
            remove_claude_oauth(home)
        }
        EngineId::Antigravity => {
            gemini(home, false)?;
            remove_file(check(home, API_KEY)?)?;
            remove_file(check(home, ANTIGRAVITY_TOKEN)?)
        }
        EngineId::OpenCode => unreachable!("OpenCode uses its own credential service"),
    }
}

pub(super) fn remove_file(path: PathBuf) -> Result<(), AccessError> {
    match std::fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(AccessError::Remove { path, source }),
    }
}
