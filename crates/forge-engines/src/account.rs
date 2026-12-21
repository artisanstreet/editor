use artisan_api::{EngineId, Plan, PlanReading, SignInState};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::{ChildStdin, Command};
use tokio::sync::{mpsc, watch};
use tokio_util::sync::CancellationToken;

const CHECK_TIMEOUT: Duration = Duration::from_secs(30);
const LOGIN_TIMEOUT: Duration = Duration::from_mins(15);
const LOGIN_OUTPUT_CAP: usize = 64 * 1024;

pub(crate) fn engine_command(engine: EngineId, binary: &Path, home: &Path) -> Command {
    if let Err(error) = std::fs::create_dir_all(home) {
        tracing::warn!(home = %home.display(), error = %error, "couldn't create the engine home");
    }
    let mut command = Command::new(binary);
    command
        .envs(crate::engines::environment(engine, Some(binary), home))
        .env_remove("CLAUDECODE")
        .env_remove("CLAUDE_CODE_ENTRYPOINT")
        .current_dir(home)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if let Some((directory, _)) = crate::engines::host_spec(engine).config
        && let Err(error) = std::fs::create_dir_all(home.join(directory))
    {
        tracing::warn!(home = %home.display(), %error, "couldn't create engine configuration directory");
    }
    crate::credentials::attach(&mut command, engine, home);
    command
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum RunShortError {
    #[error("open the usage lock of {}", engine.display_name())]
    UsageLock {
        engine: EngineId,
        #[source]
        source: crate::install::UsageLockError,
    },
    #[error("share the usage lock of {}", engine.display_name())]
    Share {
        engine: EngineId,
        #[source]
        source: std::io::Error,
    },
    #[error("run {} {args}", engine.display_name())]
    Probe {
        engine: EngineId,
        args: String,
        #[source]
        source: Box<crate::process::ProbeError>,
    },
}

pub(crate) async fn run_short(
    engine: EngineId,
    binary: &Path,
    home: &Path,
    args: &[&str],
    timeout: Duration,
) -> Result<(bool, String, String), RunShortError> {
    let usage = crate::install::usage_lock(home)
        .map_err(|source| RunShortError::UsageLock { engine, source })?;
    fs2::FileExt::lock_shared(&usage).map_err(|source| RunShortError::Share { engine, source })?;
    let mut command = engine_command(engine, binary, home);
    command.args(args);
    let output = crate::process::probe(command, timeout, 1024 * 1024)
        .await
        .map_err(|source| RunShortError::Probe {
            engine,
            args: args.join(" "),
            source: Box::new(source),
        })?;
    Ok((
        output.status.success(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    ))
}

async fn check(engine: EngineId, binary: &Path, home: &Path) -> SignInState {
    if crate::credentials::key(engine, home).is_some() {
        return crate::credentials::key_status();
    }
    let args: &[&str] = match engine {
        EngineId::Claude => &["auth", "status"],
        EngineId::Codex => &["login", "status"],
        EngineId::OpenCode => return opencode_sign_in(binary, home).await,
        EngineId::Antigravity => return antigravity_sign_in(binary, home).await,
    };
    match run_short(engine, binary, home, args, CHECK_TIMEOUT).await {
        Ok((success, stdout, stderr)) => {
            let tier = match engine {
                EngineId::Claude => claude_tier(home).await,
                EngineId::Codex | EngineId::OpenCode | EngineId::Antigravity => None,
            };
            let state = parse_status(engine, success, &stdout, &stderr, tier.as_deref());
            if engine == EngineId::Codex
                && matches!(state, SignInState::SignedIn { account: None, .. })
            {
                codex_account(home)
            } else {
                state
            }
        }
        Err(error) => {
            let error = diagnostics::chain(&error);
            tracing::warn!(engine = %engine, home = %home.display(), error, "sign-in check failed");
            SignInState::Failed {
                message: format!(
                    "Couldn't check the {} sign-in: {error}",
                    engine.display_name()
                ),
            }
        }
    }
}

#[derive(Debug, thiserror::Error)]
enum CodexAccountError {
    #[error("read {}", path.display())]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("parse {}", path.display())]
    Parse {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error("{} holds no ChatGPT identity token", path.display())]
    NoIdentity { path: PathBuf },
    #[error("decode the identity token in {}", path.display())]
    Decode {
        path: PathBuf,
        #[source]
        source: CodexClaimsError,
    },
}

#[derive(Debug, thiserror::Error)]
enum CodexClaimsError {
    #[error("the token has no claims segment")]
    Shape,
    #[error("the claims are not base64url")]
    Base64(#[source] base64::DecodeError),
    #[error("the claims are not JSON")]
    Json(#[source] serde_json::Error),
    #[error("the claims carry no email")]
    NoEmail,
}

struct Identity {
    email: String,
    plan: Option<PlanReading>,
}

fn identity(id_token: &str) -> Result<Identity, CodexClaimsError> {
    use base64::Engine as _;
    let claims = id_token.split('.').nth(1).ok_or(CodexClaimsError::Shape)?;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(claims.trim_end_matches('='))
        .map_err(CodexClaimsError::Base64)?;
    let claims: serde_json::Value =
        serde_json::from_slice(&bytes).map_err(CodexClaimsError::Json)?;
    let email = claims["email"]
        .as_str()
        .map(str::trim)
        .filter(|email| !email.is_empty())
        .map(str::to_owned)
        .ok_or(CodexClaimsError::NoEmail)?;
    let plan = claims["https://api.openai.com/auth"]["chatgpt_plan_type"]
        .as_str()
        .map(crate::plan::chatgpt);
    Ok(Identity { email, plan })
}

fn read_codex_identity(home: &Path) -> Result<Identity, CodexAccountError> {
    let path = home.join(".codex").join("auth.json");
    let text = std::fs::read_to_string(&path).map_err(|source| CodexAccountError::Read {
        path: path.clone(),
        source,
    })?;
    let auth: serde_json::Value =
        serde_json::from_str(&text).map_err(|source| CodexAccountError::Parse {
            path: path.clone(),
            source,
        })?;
    let token = auth["tokens"]["id_token"]
        .as_str()
        .ok_or_else(|| CodexAccountError::NoIdentity { path: path.clone() })?;
    identity(token).map_err(|source| CodexAccountError::Decode { path, source })
}

fn codex_account(home: &Path) -> SignInState {
    match read_codex_identity(home) {
        Ok(Identity { email, plan }) => SignInState::SignedIn {
            account: Some(email),
            plan,
        },
        Err(error) => {
            tracing::warn!(
                home = %home.display(),
                error = %diagnostics::chain(&error),
                "couldn't read the ChatGPT account email"
            );
            SignInState::SignedIn {
                account: None,
                plan: None,
            }
        }
    }
}

#[derive(Debug, thiserror::Error)]
enum ClaudeTierError {
    #[error("read {}", path.display())]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("parse {}", path.display())]
    Parse {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[cfg_attr(
        not(target_os = "macos"),
        expect(dead_code, reason = "only macOS keeps Claude's login in the Keychain")
    )]
    #[error("read the Keychain item {service}")]
    Keychain {
        service: String,
        #[source]
        source: std::io::Error,
    },
    #[cfg_attr(
        not(target_os = "macos"),
        expect(dead_code, reason = "only macOS keeps Claude's login in the Keychain")
    )]
    #[error("the Keychain refused the item {service} with {status}")]
    KeychainRefused {
        service: String,
        status: std::process::ExitStatus,
    },
    #[cfg_attr(
        not(target_os = "macos"),
        expect(dead_code, reason = "only macOS keeps Claude's login in the Keychain")
    )]
    #[error("parse the Keychain item {service}")]
    KeychainParse {
        service: String,
        #[source]
        source: serde_json::Error,
    },
}

fn rate_limit_tier(credentials: &serde_json::Value) -> Option<String> {
    credentials["claudeAiOauth"]["rateLimitTier"]
        .as_str()
        .map(str::to_owned)
}

#[cfg_attr(
    all(not(target_os = "macos"), not(test)),
    expect(dead_code, reason = "only macOS keeps Claude's login in the Keychain")
)]
pub(crate) fn keychain_service(config_dir: &str) -> String {
    use sha2::Digest as _;
    let digest = sha2::Sha256::digest(config_dir.as_bytes());
    format!("Claude Code-credentials-{}", hex::encode(&digest[..4]))
}

#[cfg(target_os = "macos")]
const KEYCHAIN_ITEM_NOT_FOUND: i32 = 44;

#[cfg(target_os = "macos")]
async fn keychain_tier(home: &Path) -> Result<Option<String>, ClaudeTierError> {
    let service = keychain_service(&home.join(".claude").display().to_string());
    let user = std::env::var("USER").unwrap_or_else(|_| "claude-code-user".to_owned());
    let output = Command::new("/usr/bin/security")
        .args(["find-generic-password", "-a", &user, "-w", "-s", &service])
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output()
        .await
        .map_err(|source| ClaudeTierError::Keychain {
            service: service.clone(),
            source,
        })?;
    match output.status.code() {
        Some(0) => {}
        Some(KEYCHAIN_ITEM_NOT_FOUND) => return Ok(None),
        Some(_) | None => {
            return Err(ClaudeTierError::KeychainRefused {
                service,
                status: output.status,
            });
        }
    }
    let credentials: serde_json::Value = serde_json::from_slice(&output.stdout)
        .map_err(|source| ClaudeTierError::KeychainParse { service, source })?;
    Ok(rate_limit_tier(&credentials))
}

#[cfg(not(target_os = "macos"))]
#[expect(
    clippy::unused_async,
    reason = "matches the macOS reader, which waits on the Keychain"
)]
async fn keychain_tier(_home: &Path) -> Result<Option<String>, ClaudeTierError> {
    Ok(None)
}

async fn read_claude_tier(home: &Path) -> Result<Option<String>, ClaudeTierError> {
    let path = home.join(".claude").join(".credentials.json");
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => {
            return keychain_tier(home).await;
        }
        Err(source) => return Err(ClaudeTierError::Read { path, source }),
    };
    let credentials: serde_json::Value =
        serde_json::from_str(&text).map_err(|source| ClaudeTierError::Parse { path, source })?;
    Ok(rate_limit_tier(&credentials))
}

async fn claude_tier(home: &Path) -> Option<String> {
    read_claude_tier(home).await.unwrap_or_else(|error| {
        tracing::warn!(
            home = %home.display(),
            error = %diagnostics::chain(&error),
            "couldn't read the Claude rate-limit tier"
        );
        None
    })
}

fn parse_status(
    engine: EngineId,
    success: bool,
    stdout: &str,
    stderr: &str,
    claude_tier: Option<&str>,
) -> SignInState {
    let text = strip_ansi(&format!("{stdout}\n{stderr}"));
    let lower = text.to_lowercase();
    if engine == EngineId::Claude {
        let json = stdout
            .find('{')
            .zip(stdout.rfind('}'))
            .and_then(|(start, end)| stdout.get(start..=end))
            .and_then(|span| serde_json::from_str::<serde_json::Value>(span).ok());
        if let Some(json) = json {
            if json["loggedIn"].as_bool() != Some(true) {
                return SignInState::SignedOut;
            }
            if json["authMethod"] == "api_key" {
                return crate::credentials::key_status();
            }
            let account = json["email"].as_str().map(str::to_owned);
            let plan = json["subscriptionType"]
                .as_str()
                .map(|kind| crate::plan::claude(kind, claude_tier));
            return SignInState::SignedIn { account, plan };
        }
    } else if lower.contains("not logged in") || lower.contains("not authenticated") {
        return SignInState::SignedOut;
    } else if success {
        if engine == EngineId::Codex
            && (lower.contains("logged in using an api key")
                || lower
                    .lines()
                    .any(|line| line.trim_start().starts_with("api key configured")))
        {
            return crate::credentials::key_status();
        }
        let account = text.lines().find_map(|line| {
            let line = line.trim();
            let at = line.to_ascii_lowercase().find("logged in as ")?;
            let (_, account) = line.split_at(at + "logged in as ".len());
            Some(account.trim().to_owned()).filter(|account| !account.is_empty())
        });
        return SignInState::SignedIn {
            account,
            plan: None,
        };
    }
    let detail = last_line(&text);
    SignInState::Failed {
        message: format!(
            "{} sign-in status is unavailable: {detail}",
            engine.display_name()
        ),
    }
}

async fn antigravity_sign_in(binary: &Path, home: &Path) -> SignInState {
    let engine = EngineId::Antigravity;
    let usage = match crate::install::usage_lock(home) {
        Ok(usage) => usage,
        Err(error) => {
            return SignInState::Failed {
                message: format!(
                    "Couldn't check the Antigravity sign-in: {}",
                    diagnostics::chain(&RunShortError::UsageLock {
                        engine,
                        source: error
                    })
                ),
            };
        }
    };
    if let Err(source) = fs2::FileExt::lock_shared(&usage) {
        return SignInState::Failed {
            message: format!(
                "Couldn't check the Antigravity sign-in: {}",
                diagnostics::chain(&RunShortError::Share { engine, source })
            ),
        };
    }
    crate::antigravity::sign_in(binary, home).await
}

async fn opencode_sign_in(binary: &Path, home: &Path) -> SignInState {
    match opencode_sign_in_state(binary, home).await {
        Ok(state) => state,
        Err(error) => {
            let error = diagnostics::chain(&error);
            tracing::warn!(home = %home.display(), error, "OpenCode sign-in check failed");
            SignInState::Failed {
                message: format!("Couldn't check the OpenCode sign-in: {error}"),
            }
        }
    }
}

async fn opencode_sign_in_state(
    binary: &Path,
    home: &Path,
) -> Result<SignInState, OpenCodeListError> {
    let credentials = opencode_credentials(binary, home).await?;
    if credentials.is_empty() {
        return Ok(SignInState::SignedOut);
    }
    if let Some(email) = credentials
        .iter()
        .find_map(|credential| match &credential.login {
            Login::Account { email } => Some(email.clone()),
            Login::Key | Login::Other => None,
        })
    {
        return Ok(SignInState::SignedIn {
            account: Some(email),
            plan: None,
        });
    }
    let integrations = opencode_list(binary, home, "integration.list")
        .await
        .and_then(|stdout| {
            serde_json::from_str::<IntegrationListing>(&stdout).map_err(|source| {
                OpenCodeListError::Decode {
                    operation: "integration.list",
                    source,
                }
            })
        })?;
    Ok(provider_sign_in(&credentials, &integrations.data))
}

#[derive(Debug, PartialEq, Eq)]
struct Credential {
    integration: String,
    id: String,
    login: Login,
}

#[derive(Debug, PartialEq, Eq)]
enum Login {
    Account { email: String },
    Key,
    Other,
}

#[derive(serde::Deserialize)]
struct CredentialListing {
    data: Vec<ListedCredential>,
}

#[derive(serde::Deserialize)]
struct ListedCredential {
    id: String,
    #[serde(rename = "integrationID")]
    integration: String,
    value: CredentialValue,
}

#[derive(serde::Deserialize)]
struct CredentialValue {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    metadata: CredentialMetadata,
}

#[derive(Default, serde::Deserialize)]
struct CredentialMetadata {
    email: Option<String>,
}

#[derive(serde::Deserialize)]
struct IntegrationListing {
    data: Vec<Integration>,
}

#[derive(serde::Deserialize)]
struct Integration {
    id: String,
    name: Option<String>,
}

fn credential(listed: ListedCredential) -> Credential {
    let email = listed
        .value
        .metadata
        .email
        .map(|email| email.trim().to_owned())
        .filter(|email| !email.is_empty());
    let login = match (listed.value.kind.as_str(), email) {
        (_, Some(email)) => Login::Account { email },
        ("key", None) => Login::Key,
        (_, None) => Login::Other,
    };
    Credential {
        integration: listed.integration,
        id: listed.id,
        login,
    }
}

fn provider_sign_in(credentials: &[Credential], integrations: &[Integration]) -> SignInState {
    let mut names: Vec<&str> = Vec::new();
    for credential in credentials {
        let name = integrations
            .iter()
            .find(|integration| integration.id == credential.integration)
            .and_then(|integration| integration.name.as_deref())
            .unwrap_or(&credential.integration);
        if !names.contains(&name) {
            names.push(name);
        }
    }
    let keys_only = credentials
        .iter()
        .all(|credential| credential.login == Login::Key);
    SignInState::SignedIn {
        account: Some(names.join(", ")),
        plan: keys_only.then_some(PlanReading::Known { plan: Plan::ApiKey }),
    }
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum OpenCodeListError {
    #[error("run OpenCode's {operation}")]
    Run {
        operation: &'static str,
        #[source]
        source: RunShortError,
    },
    #[error("OpenCode refused {operation} ({stderr_bytes} bytes on stderr)")]
    Refused {
        operation: &'static str,
        stderr_bytes: usize,
    },
    #[error("decode OpenCode's {operation}")]
    Decode {
        operation: &'static str,
        #[source]
        source: serde_json::Error,
    },
}

async fn opencode_list(
    binary: &Path,
    home: &Path,
    operation: &'static str,
) -> Result<String, OpenCodeListError> {
    let (success, stdout, stderr) = run_short(
        EngineId::OpenCode,
        binary,
        home,
        &["api", "--standalone", operation],
        CHECK_TIMEOUT,
    )
    .await
    .map_err(|source| OpenCodeListError::Run { operation, source })?;
    if !success {
        return Err(OpenCodeListError::Refused {
            operation,
            stderr_bytes: stderr.len(),
        });
    }
    Ok(stdout)
}

async fn opencode_credentials(
    binary: &Path,
    home: &Path,
) -> Result<Vec<Credential>, OpenCodeListError> {
    let operation = "credential.list";
    let stdout = opencode_list(binary, home, operation).await?;
    let listing: CredentialListing = serde_json::from_str(&stdout)
        .map_err(|source| OpenCodeListError::Decode { operation, source })?;
    Ok(listing.data.into_iter().map(credential).collect())
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum OpenCodeLogoutError {
    #[error("find OpenCode's logins")]
    Credentials(#[source] OpenCodeListError),
    #[error("sign out of {integration} credential {credential}")]
    Run {
        integration: String,
        credential: String,
        #[source]
        source: Box<RunShortError>,
    },
    #[error(
        "OpenCode refused to sign out of {integration} credential {credential} ({stderr_bytes} bytes on stderr)"
    )]
    Refused {
        integration: String,
        credential: String,
        stderr_bytes: usize,
    },
}

async fn opencode_logout(binary: &Path, home: &Path) -> Result<(), OpenCodeLogoutError> {
    for credential in opencode_credentials(binary, home)
        .await
        .map_err(OpenCodeLogoutError::Credentials)?
    {
        let (success, _, stderr) = run_short(
            EngineId::OpenCode,
            binary,
            home,
            &[
                "auth",
                "logout",
                "--standalone",
                &credential.integration,
                &credential.id,
            ],
            CHECK_TIMEOUT,
        )
        .await
        .map_err(|source| OpenCodeLogoutError::Run {
            integration: credential.integration.clone(),
            credential: credential.id.clone(),
            source: Box::new(source),
        })?;
        if !success {
            return Err(OpenCodeLogoutError::Refused {
                integration: credential.integration,
                credential: credential.id,
                stderr_bytes: stderr.len(),
            });
        }
    }
    Ok(())
}

#[derive(Debug, thiserror::Error)]
#[error("{} signs in per provider; use its interactive CLI sign-in", engine.display_name())]
pub(crate) struct NoDeviceLogin {
    pub engine: EngineId,
}

#[derive(Debug, thiserror::Error)]
#[error("{} signs out per provider; use its interactive CLI", engine.display_name())]
pub(crate) struct NoLogout {
    pub engine: EngineId,
}

fn login_args(engine: EngineId) -> Result<&'static [&'static str], NoDeviceLogin> {
    crate::engines::host_spec(engine)
        .device_login
        .ok_or(NoDeviceLogin { engine })
}

fn logout_args(engine: EngineId) -> Result<&'static [&'static str], NoLogout> {
    crate::engines::host_spec(engine)
        .logout
        .ok_or(NoLogout { engine })
}

fn parse_login_output(text: &str) -> (Option<String>, Option<String>) {
    let text = strip_ansi(text);
    let url = text
        .split_whitespace()
        .find(|word| word.starts_with("https://"))
        .map(|word| word.trim_end_matches(['.', ',', ')']).to_owned());
    let code = text
        .lines()
        .filter_map(|line| line.split_whitespace().last())
        .find(|word| is_device_code(word))
        .map(str::to_owned);
    (url, code)
}

fn is_device_code(line: &str) -> bool {
    let Some((left, right)) = line.split_once('-') else {
        return false;
    };
    let part = |part: &str| {
        (4..=8).contains(&part.len())
            && part
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
    };
    part(left) && part(right)
}

#[derive(Default)]
struct TerminalText {
    text: String,
}
impl vte::Perform for TerminalText {
    fn print(&mut self, character: char) {
        self.text.push(character);
    }
    fn execute(&mut self, byte: u8) {
        if matches!(byte, b'\n' | b'\r' | b'\t') {
            self.text.push(char::from(byte));
        }
    }
}

fn strip_ansi(text: &str) -> String {
    let mut parser = vte::Parser::new();
    let mut plain = TerminalText::default();
    parser.advance(&mut plain, text.as_bytes());
    plain.text
}

#[derive(Debug)]
enum Event {
    Checked(SignInState),
    Login,
    LoginApiKey(artisan_api::Secret),
    Prompt {
        url: Option<String>,
        code: Option<String>,
    },
    LoginEnded {
        error: Option<String>,
    },
    Cancel,
    Logout,
}

#[derive(Debug, PartialEq, Eq)]
enum Effect {
    Check,
    StartLogin,
    StartApiKey(artisan_api::Secret),
    StopLogin,
    Logout,
}

#[derive(Debug, Clone)]
enum State {
    Unknown {},
    SignedOut {},
    SignedIn {
        account: Option<String>,
        plan: Option<PlanReading>,
    },
    Failed {
        message: String,
    },
    LoggingIn {
        url: Option<String>,
        code: Option<String>,
    },
    SavingApiKey,
}

#[derive(Debug)]
struct Machine {
    state: State,
}

impl Default for Machine {
    fn default() -> Self {
        Self {
            state: State::Unknown {},
        }
    }
}

impl Machine {
    const fn state(&self) -> &State {
        &self.state
    }

    fn handle_with_context(&mut self, event: &Event, effects: &mut Vec<Effect>) {
        let next = match (&mut self.state, event) {
            (
                State::LoggingIn { url, code },
                Event::Prompt {
                    url: new_url,
                    code: new_code,
                },
            ) => {
                if new_url.is_some() {
                    url.clone_from(new_url);
                }
                if new_code.is_some() {
                    code.clone_from(new_code);
                }
                None
            }
            (State::LoggingIn { .. } | State::SavingApiKey, Event::LoginEnded { error: None }) => {
                effects.push(Effect::Check);
                Some(State::Unknown {})
            }
            (
                State::LoggingIn { .. } | State::SavingApiKey,
                Event::LoginEnded {
                    error: Some(message),
                },
            ) => Some(State::Failed {
                message: message.clone(),
            }),
            (State::LoggingIn { .. }, Event::Checked(SignInState::SignedIn { account, plan })) => {
                effects.push(Effect::StopLogin);
                Some(State::SignedIn {
                    account: account.clone(),
                    plan: plan.clone(),
                })
            }
            (State::LoggingIn { .. } | State::SavingApiKey, Event::Cancel) => {
                effects.push(Effect::StopLogin);
                effects.push(Effect::Check);
                Some(State::Unknown {})
            }
            (State::LoggingIn { .. } | State::SavingApiKey, _) => None,
            (State::SignedIn { .. }, Event::Logout) => {
                effects.push(Effect::Logout);
                Some(State::Unknown {})
            }
            (_, Event::Checked(probe)) => Some(match probe {
                SignInState::SignedIn { account, plan } => State::SignedIn {
                    account: account.clone(),
                    plan: plan.clone(),
                },
                SignInState::SignedOut => State::SignedOut {},
                SignInState::Failed { message } => State::Failed {
                    message: message.clone(),
                },
                SignInState::Unknown | SignInState::LoggingIn { .. } => State::Unknown {},
            }),
            (_, Event::LoginApiKey(key)) => {
                effects.push(Effect::StartApiKey(key.clone()));
                Some(State::SavingApiKey)
            }
            (_, Event::Login) => {
                effects.push(Effect::StartLogin);
                Some(State::LoggingIn {
                    url: None,
                    code: None,
                })
            }
            _ => None,
        };
        if let Some(next) = next {
            self.state = next;
        }
    }
}

fn public_state(state: &State, engine: EngineId) -> SignInState {
    match state {
        State::Unknown {} => SignInState::Unknown,
        State::SignedOut {} => SignInState::SignedOut,
        State::SignedIn { account, plan } => SignInState::SignedIn {
            account: account.clone(),
            plan: plan.clone(),
        },
        State::Failed { message } => SignInState::Failed {
            message: message.clone(),
        },
        State::LoggingIn { url, code } => SignInState::LoggingIn {
            accepts_code: crate::engines::host_spec(engine).accepts_login_code,
            url: url.clone(),
            code: code.clone(),
        },
        State::SavingApiKey => SignInState::LoggingIn {
            accepts_code: false,
            url: None,
            code: None,
        },
    }
}

#[derive(Debug)]
struct LiveLogin {
    stdin: Arc<tokio::sync::Mutex<Option<ChildStdin>>>,
    cancel: CancellationToken,
}

#[derive(Debug)]
struct Inner {
    machine: Machine,
    generation: u64,
    binary: Option<PathBuf>,
    lease: Option<Arc<crate::BinaryLease>>,
    probe: Option<tokio_util::task::AbortOnDropHandle<()>>,
    login: Option<LiveLogin>,
}

#[derive(Debug)]
pub struct SignIn {
    engine: EngineId,
    home: PathBuf,
    state: watch::Sender<SignInState>,
    inner: Mutex<Inner>,
}

impl SignIn {
    #[must_use]
    pub(crate) fn new(engine: EngineId, home: PathBuf) -> Arc<Self> {
        Arc::new(Self {
            engine,
            home,
            state: watch::Sender::new(SignInState::Unknown),
            inner: Mutex::new(Inner {
                machine: Machine::default(),
                generation: 0,
                binary: None,
                lease: None,
                probe: None,
                login: None,
            }),
        })
    }

    #[must_use]
    pub(crate) fn state(&self) -> SignInState {
        self.state.borrow().clone()
    }

    #[must_use]
    pub(crate) fn signed_out_claude_on_wsl(&self, host: crate::wsl::Host) -> bool {
        host == crate::wsl::Host::Wsl
            && self.engine == EngineId::Claude
            && matches!(*self.state.borrow(), SignInState::SignedOut)
    }

    #[must_use]
    pub(crate) fn subscribe(&self) -> watch::Receiver<SignInState> {
        self.state.subscribe()
    }

    pub(crate) fn context_generation(&self) -> u64 {
        self.lock().generation
    }

    pub(crate) fn with_context<R>(&self, generation: u64, commit: impl FnOnce() -> R) -> Option<R> {
        let inner = self.lock();
        (inner.generation == generation).then(commit)
    }

    pub(crate) fn login_leased(self: &Arc<Self>, lease: crate::BinaryLease) {
        let binary = lease.path().to_owned();
        self.lock().lease = Some(Arc::new(lease));
        self.login(&binary);
    }

    pub(crate) fn api_key_leased(
        self: &Arc<Self>,
        lease: crate::BinaryLease,
        key: artisan_api::Secret,
    ) {
        let binary = lease.path().to_owned();
        {
            let mut inner = self.lock();
            inner.binary = Some(binary);
            inner.lease = Some(Arc::new(lease));
        }
        self.handle(&Event::LoginApiKey(key));
    }

    pub(crate) fn logout_leased(self: &Arc<Self>, lease: crate::BinaryLease) {
        let binary = lease.path().to_owned();
        self.lock().lease = Some(Arc::new(lease));
        self.logout(&binary);
    }

    pub(crate) fn stop_owner(&self) {
        let mut inner = self.lock();
        inner.generation = inner.generation.wrapping_add(1);
        inner.lease = None;
        inner.probe = None;
        if let Some(login) = inner.login.take() {
            login.cancel.cancel();
        }
    }

    pub(crate) async fn check(self: &Arc<Self>, binary: &Path) {
        {
            let mut inner = self.lock();
            inner.binary = Some(binary.to_owned());
            inner.generation = inner.generation.wrapping_add(1);
        }
        self.recheck().await;
    }

    async fn recheck(self: &Arc<Self>) {
        let (binary, generation, lease) = {
            let mut inner = self.lock();
            let Some(binary) = inner.binary.clone() else {
                return;
            };
            inner.generation = inner.generation.wrapping_add(1);
            (binary, inner.generation, inner.lease.clone())
        };
        self.probe_snapshot(binary, generation, lease).await;
    }

    async fn probe_snapshot(
        self: &Arc<Self>,
        binary: PathBuf,
        generation: u64,
        _lease: Option<Arc<crate::BinaryLease>>,
    ) {
        if self.context_generation() != generation {
            return;
        }
        let probe = check(self.engine, &binary, &self.home).await;
        self.handle_if_generation(&Event::Checked(probe), Some(generation));
    }

    fn login(self: &Arc<Self>, binary: &Path) {
        self.lock().binary = Some(binary.to_owned());
        self.handle(&Event::Login);
    }

    #[expect(
        clippy::significant_drop_tightening,
        reason = "`stdin` borrows from the guard and is written until the end"
    )]
    pub(crate) async fn submit_code(&self, code: &str) -> Result<(), SubmitCodeError> {
        let engine = self.engine;
        let stdin = self
            .lock()
            .login
            .as_ref()
            .map(|login| Arc::clone(&login.stdin))
            .ok_or(SubmitCodeError::NoSignIn { engine })?;
        let mut guard = stdin.lock().await;
        let stdin = guard.as_mut().ok_or(SubmitCodeError::Closed { engine })?;
        let write = |source| SubmitCodeError::Write { engine, source };
        stdin
            .write_all(format!("{}\n", code.trim()).as_bytes())
            .await
            .map_err(write)?;
        stdin.flush().await.map_err(write)?;
        Ok(())
    }

    pub(crate) fn cancel_login(self: &Arc<Self>) {
        self.handle(&Event::Cancel);
    }

    fn logout(self: &Arc<Self>, binary: &Path) {
        self.lock().binary = Some(binary.to_owned());
        self.handle(&Event::Logout);
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn handle(self: &Arc<Self>, event: &Event) {
        self.handle_if_generation(event, None);
    }

    fn handle_if_generation(self: &Arc<Self>, event: &Event, generation: Option<u64>) {
        self.handle_guarded(event, generation, None);
    }

    fn handle_login(self: &Arc<Self>, event: &Event, token: &CancellationToken) {
        self.handle_guarded(event, None, Some(token));
    }

    #[expect(
        clippy::significant_drop_tightening,
        reason = "the state is published under the lock so concurrent events publish in order"
    )]
    fn handle_guarded(
        self: &Arc<Self>,
        event: &Event,
        generation: Option<u64>,
        token: Option<&CancellationToken>,
    ) {
        let mut effects = Vec::new();
        let (binary, lease, current_generation);
        {
            let mut inner = self.lock();
            if token.is_some_and(|token| {
                inner
                    .login
                    .as_ref()
                    .is_none_or(|login| &login.cancel != token)
            }) {
                return;
            }
            if generation.is_some_and(|generation| generation != inner.generation) {
                return;
            }
            if matches!(
                event,
                Event::Login | Event::LoginApiKey(_) | Event::Logout | Event::Cancel
            ) {
                inner.generation = inner.generation.wrapping_add(1);
            }
            if matches!(event, Event::LoginEnded { .. }) {
                if matches!(inner.machine.state(), State::SavingApiKey) {
                    inner.generation = inner.generation.wrapping_add(1);
                }
                inner.login = None;
            }
            inner.machine.handle_with_context(event, &mut effects);
            let state = public_state(inner.machine.state(), self.engine);
            binary = inner.binary.clone();
            lease = inner.lease.clone();
            current_generation = inner.generation;
            if !matches!(state, SignInState::LoggingIn { .. })
                && !effects
                    .iter()
                    .any(|effect| matches!(effect, Effect::Check | Effect::Logout))
            {
                inner.lease = None;
            }
            self.state.send_if_modified(|current| {
                let changed = *current != state;
                *current = state;
                changed
            });
        }
        for effect in &effects {
            self.perform(effect, binary.clone(), lease.clone(), current_generation);
        }
    }

    fn perform(
        self: &Arc<Self>,
        effect: &Effect,
        binary: Option<PathBuf>,
        lease: Option<Arc<crate::BinaryLease>>,
        generation: u64,
    ) {
        let this = Arc::clone(self);
        match effect {
            Effect::Check => {
                if let Some(binary) = binary {
                    let task = tokio::spawn(async move {
                        this.probe_snapshot(binary, generation, lease).await;
                    });
                    self.lock().probe = Some(tokio_util::task::AbortOnDropHandle::new(task));
                }
            }
            Effect::StartLogin => {
                if let Some(binary) = binary {
                    self.start_login(binary, lease, None);
                }
            }
            Effect::StartApiKey(key) => {
                if let Some(binary) = binary {
                    self.start_login(binary, lease, Some(key.clone()));
                }
            }
            Effect::StopLogin => {
                let login = self.lock().login.take();
                if let Some(login) = login {
                    login.cancel.cancel();
                }
            }
            Effect::Logout => {
                let task = tokio::spawn(async move {
                    let Some(binary) = binary else {
                        return;
                    };
                    if this.context_generation() != generation {
                        return;
                    }
                    if crate::credentials::key(this.engine, &this.home).is_some() {
                        if let Err(error) = crate::credentials::remove_key(this.engine, &this.home)
                        {
                            tracing::warn!(engine = %this.engine, %error, "API key removal failed");
                        }
                        this.probe_snapshot(binary, generation, lease).await;
                        return;
                    }
                    if this.engine == EngineId::Antigravity {
                        if let Err(error) = crate::antigravity::logout(&binary, &this.home).await {
                            tracing::warn!(engine = %this.engine, error = diagnostics::chain(&error), "logout failed");
                        }
                        this.probe_snapshot(binary, generation, lease).await;
                        return;
                    }
                    if this.engine == EngineId::OpenCode {
                        if let Err(error) = opencode_logout(&binary, &this.home).await {
                            tracing::warn!(engine = %this.engine, error = diagnostics::chain(&error), "logout failed");
                        }
                        this.probe_snapshot(binary, generation, lease).await;
                        return;
                    }
                    match logout_args(this.engine) {
                        Ok(args) => {
                            if let Err(error) =
                                run_short(this.engine, &binary, &this.home, args, CHECK_TIMEOUT)
                                    .await
                            {
                                tracing::warn!(engine = %this.engine, error = diagnostics::chain(&error), "logout failed");
                            }
                        }
                        Err(error) => {
                            tracing::warn!(engine = %this.engine, error = %error, "logout unavailable");
                        }
                    }
                    this.probe_snapshot(binary, generation, lease).await;
                });
                self.lock().probe = Some(tokio_util::task::AbortOnDropHandle::new(task));
            }
        }
    }

    fn start_login(
        self: &Arc<Self>,
        binary: PathBuf,
        lease: Option<Arc<crate::BinaryLease>>,
        api_key: Option<artisan_api::Secret>,
    ) {
        let cancel = CancellationToken::new();
        let stdin = Arc::new(tokio::sync::Mutex::new(None));
        let previous = self.lock().login.replace(LiveLogin {
            stdin: Arc::clone(&stdin),
            cancel: cancel.clone(),
        });
        if let Some(previous) = previous {
            previous.cancel.cancel();
        }
        let this = Arc::clone(self);
        tokio::spawn(async move {
            let result = match api_key {
                Some(key) => this.run_api_key_login(&binary, lease, key, &cancel).await,
                None => this.run_login(binary, lease, stdin, cancel.clone()).await,
            };
            let error = result.err().map(|error| diagnostics::chain(&error));
            if !cancel.is_cancelled() {
                if let Some(error) = &error {
                    tracing::warn!(engine = %this.engine, error, "sign-in failed");
                }
                this.handle_login(&Event::LoginEnded { error }, &cancel);
            }
        });
    }

    async fn run_api_key_login(
        &self,
        binary: &Path,
        _lease: Option<Arc<crate::BinaryLease>>,
        key: artisan_api::Secret,
        cancel: &CancellationToken,
    ) -> Result<(), LoginError> {
        let engine = self.engine;
        let usage = crate::install::usage_lock(&self.home)
            .map_err(|source| LoginError::UsageLock { engine, source })?;
        fs2::FileExt::lock_shared(&usage).map_err(|source| LoginError::Share { engine, source })?;
        if engine != EngineId::Codex {
            return crate::credentials::set_key(engine, binary, &self.home, key)
                .await
                .map_err(LoginError::SaveKey);
        }
        let mut command = engine_command(engine, binary, &self.home);
        command
            .args(["login", "--with-api-key"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let mut child = crate::process::owned_command(
            command,
            forge_isolation::Containment::Shared,
            crate::process::WindowsPrograms::for_checks(),
        )
        .map_err(|source| LoginError::Start {
            engine,
            args: "login --with-api-key".into(),
            source,
        })?;
        let mut stdin = child
            .stdin()
            .take()
            .expect("invariant: the ChatGPT API key login process has piped stdin");
        let login = async {
            stdin
                .write_all(key.expose().as_bytes())
                .await
                .map_err(|source| LoginError::WriteKey { engine, source })?;
            drop(stdin);
            drop(key);
            child
                .wait()
                .await
                .map_err(|source| LoginError::Wait { engine, source })
        };
        let completion = tokio::select! {
            () = cancel.cancelled() => Ok(None),
            result = tokio::time::timeout(CHECK_TIMEOUT, login) => match result {
                Ok(result) => result.map(Some),
                Err(source) => Err(LoginError::KeyTimedOut { engine, source }),
            },
        };
        child.end().await;
        match completion? {
            Some(status) if !status.success() => Err(LoginError::RejectedKey { engine, status }),
            Some(_) | None => Ok(()),
        }
    }

    async fn run_login(
        self: &Arc<Self>,
        binary: PathBuf,
        _lease: Option<Arc<crate::BinaryLease>>,
        stdin_slot: Arc<tokio::sync::Mutex<Option<ChildStdin>>>,
        cancel: CancellationToken,
    ) -> Result<(), LoginError> {
        let engine = self.engine;
        if cancel.is_cancelled() {
            return Ok(());
        }
        let usage = crate::install::usage_lock(&self.home)
            .map_err(|source| LoginError::UsageLock { engine, source })?;
        fs2::FileExt::lock_shared(&usage).map_err(|source| LoginError::Share { engine, source })?;
        if cancel.is_cancelled() {
            return Ok(());
        }
        let args = login_args(engine).map_err(LoginError::NoDeviceLogin)?;
        let mut command = engine_command(self.engine, &binary, &self.home);
        command
            .args(args)
            .args(crate::engines::profile_args(engine, &self.home))
            .stdin(Stdio::piped())
            .env("NO_OPEN_BROWSER", "1");
        #[cfg(unix)]
        command.env("BROWSER", "true");
        let mut child = crate::process::owned_command(
            command,
            forge_isolation::Containment::Shared,
            crate::process::WindowsPrograms::for_checks(),
        )
        .map_err(|source| LoginError::Start {
            engine,
            args: args.join(" "),
            source,
        })?;
        *stdin_slot.lock().await = child.stdin().take();
        let (chunks, mut received) = mpsc::channel::<String>(16);
        #[expect(
            clippy::collection_is_never_read,
            reason = "holds the pump tasks; dropping it aborts them when the sign-in ends"
        )]
        let mut pumps = Vec::new();
        if let Some(stdout) = child.stdout().take() {
            pumps.push(tokio_util::task::AbortOnDropHandle::new(tokio::spawn(
                forward(stdout, chunks.clone()),
            )));
        }
        if let Some(stderr) = child.stderr().take() {
            pumps.push(tokio_util::task::AbortOnDropHandle::new(tokio::spawn(
                forward(stderr, chunks),
            )));
        }
        let mut output = String::new();
        let mut terminal_parser = vte::Parser::new();
        let mut terminal_text = TerminalText::default();
        let mut scan_start: usize = 0;
        let mut shown = (None, None);
        let deadline = tokio::time::sleep(LOGIN_TIMEOUT);
        tokio::pin!(deadline);
        let status = loop {
            tokio::select! {
                () = cancel.cancelled() => return Ok(()),
                () = &mut deadline => return Err(LoginError::TimedOut { engine }),
                Some(chunk) = received.recv() => {
                    terminal_parser.advance(&mut terminal_text, chunk.as_bytes());
                    let plain = std::mem::take(&mut terminal_text.text);
                    output.push_str(&plain);
                    if output.len() > LOGIN_OUTPUT_CAP {
                        let cut = output.ceil_char_boundary(output.len() - LOGIN_OUTPUT_CAP);
                        output.drain(..cut);
                        scan_start = scan_start.saturating_sub(cut);
                    }
                    let found = parse_login_output(output.split_at(output.floor_char_boundary(scan_start)).1);
                    scan_start = output.rfind('\n').map_or(0, |index| index + 1);
                    let found = (found.0.or_else(|| shown.0.clone()), found.1.or_else(|| shown.1.clone()));
                    if found != shown {
                        shown = found.clone();
                        self.handle_login(&Event::Prompt { url: found.0, code: found.1 }, &cancel);
                    }
                }
                status = child.wait() => break status.map_err(|source| LoginError::Wait { engine, source })?,
            }
        };
        child.end().await;
        if status.success() {
            return Ok(());
        }
        let _drained_or_timed_out = tokio::time::timeout(Duration::from_secs(1), async {
            while let Some(chunk) = received.recv().await {
                terminal_parser.advance(&mut terminal_text, chunk.as_bytes());
                let plain = std::mem::take(&mut terminal_text.text);
                let (kept, _) =
                    plain.split_at(plain.floor_char_boundary(LOGIN_OUTPUT_CAP - output.len()));
                output.push_str(kept);
            }
        })
        .await;
        Err(LoginError::Failed {
            engine,
            detail: last_line(&strip_ansi(&output)).to_owned(),
        })
    }
}

fn last_line(text: &str) -> &str {
    text.lines()
        .map(str::trim)
        .rfind(|line| !line.is_empty())
        .unwrap_or("no output")
}

#[derive(Debug, thiserror::Error)]
pub enum SubmitCodeError {
    #[error("no {} sign-in in progress", engine.display_name())]
    NoSignIn { engine: EngineId },
    #[error("the {} sign-in no longer accepts input", engine.display_name())]
    Closed { engine: EngineId },
    #[error("send the code to the {} sign-in", engine.display_name())]
    Write {
        engine: EngineId,
        #[source]
        source: std::io::Error,
    },
}

#[derive(Debug, thiserror::Error)]
enum LoginError {
    #[error("save the engine API key")]
    SaveKey(#[source] crate::credentials::AccessError),
    #[error("open the usage lock of {}", engine.display_name())]
    UsageLock {
        engine: EngineId,
        #[source]
        source: crate::install::UsageLockError,
    },
    #[error("share the usage lock of {}", engine.display_name())]
    Share {
        engine: EngineId,
        #[source]
        source: std::io::Error,
    },
    #[error(transparent)]
    NoDeviceLogin(NoDeviceLogin),
    #[error("start {} {args}", engine.display_name())]
    Start {
        engine: EngineId,
        args: String,
        #[source]
        source: crate::process::SpawnError,
    },
    #[error("{} sign-in timed out", engine.display_name())]
    TimedOut { engine: EngineId },
    #[error("wait for the {} sign-in", engine.display_name())]
    Wait {
        engine: EngineId,
        #[source]
        source: std::io::Error,
    },
    #[error("{engine} API key sign-in timed out")]
    KeyTimedOut {
        engine: EngineId,
        #[source]
        source: tokio::time::error::Elapsed,
    },
    #[error("send the API key to the {engine} sign-in")]
    WriteKey {
        engine: EngineId,
        #[source]
        source: std::io::Error,
    },
    #[error("{engine} did not accept the API key ({status})")]
    RejectedKey {
        engine: EngineId,
        status: std::process::ExitStatus,
    },
    #[error("{} sign-in failed: {detail}", engine.display_name())]
    Failed { engine: EngineId, detail: String },
}

async fn forward(mut stream: impl AsyncRead + Unpin, chunks: mpsc::Sender<String>) {
    let mut buffer = vec![0_u8; 4096];
    loop {
        let read = match stream.read(&mut buffer).await {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) => {
                tracing::warn!(%error, "the sign-in output stopped being read");
                break;
            }
        };
        if chunks
            .send(String::from_utf8_lossy(&buffer[..read]).into_owned())
            .await
            .is_err()
        {
            break;
        }
    }
}

#[cfg(test)]
#[path = "../tests/account/unit.rs"]
mod tests;

#[cfg(test)]
#[path = "../tests/account/lifecycle.rs"]
mod lifecycle_tests;
