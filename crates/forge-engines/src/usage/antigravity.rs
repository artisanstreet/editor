use crate::account::engine_command;
use artisan_api::{EngineId, PlanReading, Timestamp, UsageCadence, UsageWindow};
use std::path::{Path, PathBuf};
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(30);
const OUTPUT_LIMIT: usize = 1024 * 1024;
const LOAD_CODE_ASSIST: &str = "https://cloudcode-pa.googleapis.com/v1internal:loadCodeAssist";
const PLAN_TIMEOUT: Duration = Duration::from_secs(15);
const USER_AGENT: &str = "antigravity";

#[derive(Debug, thiserror::Error)]
pub(crate) enum ReadAntigravityUsageError {
    #[error("open the usage lock of Antigravity in {}", home.display())]
    UsageLock {
        home: PathBuf,
        #[source]
        source: crate::install::UsageLockError,
    },
    #[error("share the usage lock of Antigravity in {}", home.display())]
    Share {
        home: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("run agy usage")]
    Probe(#[source] crate::process::ProbeError),
    #[error("agy usage exited with {status}")]
    Exit { status: std::process::ExitStatus },
    #[error("decode agy usage --json")]
    Decode(#[source] serde_json::Error),
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum ReadAntigravityPlanError {
    #[error("read the Antigravity token file {}", path.display())]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("parse the Antigravity token file {}", path.display())]
    Parse {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error("build the HTTP client for Antigravity's plan")]
    Client(#[source] reqwest::Error),
    #[error("ask Antigravity at {LOAD_CODE_ASSIST}")]
    Request(#[source] reqwest::Error),
    #[error("Antigravity answered {LOAD_CODE_ASSIST} with {status}")]
    Status { status: reqwest::StatusCode },
    #[error("read Antigravity's answer from {LOAD_CODE_ASSIST}")]
    Body(#[source] reqwest::Error),
    #[error("decode Antigravity's answer from {LOAD_CODE_ASSIST}")]
    Decode(#[source] serde_json::Error),
}

pub(crate) async fn read(
    binary: &Path,
    home: &Path,
) -> Result<(Vec<UsageWindow>, Option<PlanReading>), ReadAntigravityUsageError> {
    let lock = crate::install::usage_lock(home).map_err(|source| {
        ReadAntigravityUsageError::UsageLock {
            home: home.to_owned(),
            source,
        }
    })?;
    fs2::FileExt::lock_shared(&lock).map_err(|source| ReadAntigravityUsageError::Share {
        home: home.to_owned(),
        source,
    })?;
    let mut command = engine_command(EngineId::Antigravity, binary, home);
    command
        .args(["usage", "--json"])
        .env("HOME", home)
        .env("USERPROFILE", home);
    let output = crate::process::probe(command, TIMEOUT, OUTPUT_LIMIT)
        .await
        .map_err(ReadAntigravityUsageError::Probe)?;
    if !output.status.success() {
        return Err(ReadAntigravityUsageError::Exit {
            status: output.status,
        });
    }
    let windows = parse_usage(&output.stdout).map_err(ReadAntigravityUsageError::Decode)?;
    let plan = read_plan(home).await.unwrap_or_else(|error| {
        tracing::warn!(
            home = %home.display(),
            error = %diagnostics::chain(&error),
            "couldn't read the Antigravity plan"
        );
        None
    });
    Ok((windows, plan))
}

#[derive(serde::Deserialize)]
struct TokenFile {
    token: Token,
}

#[derive(serde::Deserialize)]
struct Token {
    access_token: String,
}

async fn read_plan(home: &Path) -> Result<Option<PlanReading>, ReadAntigravityPlanError> {
    let path = crate::antigravity::token_path(home);
    let text = std::fs::read(&path).map_err(|source| ReadAntigravityPlanError::Read {
        path: path.clone(),
        source,
    })?;
    let file: TokenFile = serde_json::from_slice(&text)
        .map_err(|source| ReadAntigravityPlanError::Parse { path, source })?;
    let client = reqwest::Client::builder()
        .timeout(PLAN_TIMEOUT)
        .user_agent(USER_AGENT)
        .build()
        .map_err(ReadAntigravityPlanError::Client)?;
    let response = client
        .post(LOAD_CODE_ASSIST)
        .bearer_auth(&file.token.access_token)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .body(r#"{"metadata":{"ideType":"ANTIGRAVITY"}}"#)
        .send()
        .await
        .map_err(ReadAntigravityPlanError::Request)?;
    let status = response.status();
    if !status.is_success() {
        return Err(ReadAntigravityPlanError::Status { status });
    }
    let body = response
        .bytes()
        .await
        .map_err(ReadAntigravityPlanError::Body)?;
    parse_plan(&body).map_err(ReadAntigravityPlanError::Decode)
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct CodeAssist {
    current_tier: Option<Tier>,
    paid_tier: Option<Tier>,
}

#[derive(serde::Deserialize)]
struct Tier {
    id: String,
}

pub(crate) fn parse_plan(body: &[u8]) -> Result<Option<PlanReading>, serde_json::Error> {
    let assist: CodeAssist = serde_json::from_slice(body)?;
    Ok(assist
        .paid_tier
        .or(assist.current_tier)
        .map(|tier| crate::plan::google(&tier.id)))
}

#[derive(serde::Deserialize)]
struct Printed {
    command: Command,
}

#[derive(serde::Deserialize)]
struct Command {
    data: Data,
}

#[derive(serde::Deserialize)]
struct Data {
    #[serde(default)]
    groups: Vec<Group>,
}

#[derive(serde::Deserialize)]
struct Group {
    name: Option<String>,
    #[serde(default)]
    buckets: Vec<Bucket>,
}

#[derive(serde::Deserialize)]
struct Bucket {
    window: Option<String>,
    remaining_fraction: Option<f64>,
    #[serde(default, deserialize_with = "reset_time")]
    reset_time: Option<Timestamp>,
}

fn reset_time<'de, D: serde::Deserializer<'de>>(at: D) -> Result<Option<Timestamp>, D::Error> {
    let Some(text) = <Option<String> as serde::Deserialize>::deserialize(at)? else {
        return Ok(None);
    };
    chrono::DateTime::parse_from_rfc3339(&text)
        .map(|at| Some(at.timestamp_millis()).filter(|&millis| millis > 0))
        .map_err(serde::de::Error::custom)
}

pub(crate) fn parse_usage(stdout: &[u8]) -> Result<Vec<UsageWindow>, serde_json::Error> {
    let printed: Printed = serde_json::from_slice(stdout)?;
    Ok(printed
        .command
        .data
        .groups
        .into_iter()
        .flat_map(|group| {
            let scope = group.name.filter(|name| !name.is_empty());
            group.buckets.into_iter().map(move |bucket| {
                let (label, cadence) = match bucket.window.as_deref() {
                    Some("5h") => ("5 hours".to_owned(), UsageCadence::Session),
                    Some("weekly") => ("Weekly".to_owned(), UsageCadence::Week),
                    Some("monthly") => ("Monthly".to_owned(), UsageCadence::Month),
                    Some(other) => (other.to_owned(), UsageCadence::Other),
                    None => ("Usage".to_owned(), UsageCadence::Other),
                };
                UsageWindow {
                    label,
                    cadence,
                    scope: scope.clone(),
                    used_percent: ((1.0 - bucket.remaining_fraction.unwrap_or(0.0)) * 100.0)
                        .clamp(0.0, 100.0),
                    resets_at: bucket.reset_time,
                    forecast: None,
                }
            })
        })
        .collect())
}
