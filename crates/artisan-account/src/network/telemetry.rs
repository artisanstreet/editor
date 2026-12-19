use super::{CoreSessionClient, NetworkError};
use artisan_api::{EngineId, Run, RunOutcome, RunState, Timestamp};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

const PATH: &str = "/v1/telemetry";
pub const LARGEST_BATCH: usize = 100;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct InstallId(String);

impl InstallId {
    #[must_use]
    pub fn random() -> Self {
        Self(random_id())
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

fn random_id() -> String {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).expect("invariant: the system supplies random bytes");
    uuid::Builder::from_random_bytes(bytes)
        .into_uuid()
        .to_string()
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PublicName(String);

impl PublicName {
    #[must_use]
    pub fn model(name: Option<&str>) -> Self {
        const PUBLISHED: [&str; 6] = ["claude-", "gpt-", "codex-", "gemini-", "o3", "o4"];
        Self(match name {
            None => "default".to_owned(),
            Some(name)
                if name.len() <= 64
                    && PUBLISHED.iter().any(|prefix| name.starts_with(prefix))
                    && name.bytes().all(|byte| {
                        byte.is_ascii_lowercase()
                            || byte.is_ascii_digit()
                            || matches!(byte, b'.' | b'-' | b'_')
                    }) =>
            {
                name.to_owned()
            }
            Some(_) => "other".to_owned(),
        })
    }

    #[must_use]
    pub fn effort(name: &str) -> Self {
        const KNOWN: [&str; 8] = [
            "none", "minimal", "low", "medium", "high", "xhigh", "max", "ultra",
        ];
        Self(
            KNOWN
                .into_iter()
                .find(|known| *known == name)
                .unwrap_or("other")
                .to_owned(),
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Done,
    Failed,
    Cancelled,
    Interrupted,
    Refused,
}

impl From<RunOutcome> for Outcome {
    fn from(outcome: RunOutcome) -> Self {
        match outcome {
            RunOutcome::Done => Self::Done,
            RunOutcome::Failed => Self::Failed,
            RunOutcome::Cancelled => Self::Cancelled,
            RunOutcome::Interrupted => Self::Interrupted,
            RunOutcome::Refused => Self::Refused,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CrashFrame {
    pub module: String,
    pub offset: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TelemetryEvent {
    Opened,
    Updated {
        from: String,
    },
    SetupFinished,
    RunStarted {
        engine: EngineId,
        model: PublicName,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        effort: Option<PublicName>,
        new_thread: bool,
    },
    RunFinished {
        engine: EngineId,
        model: PublicName,
        outcome: Outcome,
        seconds: u64,
        input_tokens: u64,
        output_tokens: u64,
    },
    SettingSwitched {
        setting: String,
        on: bool,
    },
    Crashed {
        location: String,
        version: String,
        commit: String,
        frames: Vec<CrashFrame>,
    },
    UncleanExit {
        version: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Purpose {
    Usage,
    Crashes,
}

impl TelemetryEvent {
    #[must_use]
    pub const fn purpose(&self) -> Purpose {
        match self {
            Self::Opened
            | Self::Updated { .. }
            | Self::SetupFinished
            | Self::RunStarted { .. }
            | Self::RunFinished { .. }
            | Self::SettingSwitched { .. } => Purpose::Usage,
            Self::Crashed { .. } | Self::UncleanExit { .. } => Purpose::Crashes,
        }
    }

    #[must_use]
    pub fn run_started(run: &Run, new_thread: bool) -> Self {
        Self::RunStarted {
            engine: run.engine,
            model: PublicName::model(run.model.as_deref()),
            effort: run
                .config
                .as_ref()
                .and_then(|config| config.effort.as_deref())
                .map(PublicName::effort),
            new_thread,
        }
    }

    #[must_use]
    pub fn run_finished(run: &Run) -> Option<Self> {
        match &run.state {
            RunState::Running => None,
            RunState::Finished {
                outcome, ended_at, ..
            } => Some(Self::RunFinished {
                engine: run.engine,
                model: PublicName::model(run.model.as_deref()),
                outcome: (*outcome).into(),
                seconds: ended_at
                    .saturating_sub(run.started_at)
                    .max(0)
                    .unsigned_abs()
                    / 1000,
                input_tokens: run.usage.input,
                output_tokens: run.usage.output,
            }),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Recorded {
    id: String,
    at: DateTime<Utc>,
    event: TelemetryEvent,
}

impl Recorded {
    #[must_use]
    pub fn new(event: TelemetryEvent, at: Timestamp) -> Self {
        Self {
            id: random_id(),
            at: DateTime::from_timestamp_millis(at)
                .expect("invariant: the clock reads a date chrono can represent"),
            event,
        }
    }

    #[must_use]
    pub fn id(&self) -> &str {
        &self.id
    }

    #[must_use]
    pub const fn event(&self) -> &TelemetryEvent {
        &self.event
    }
}

#[derive(Serialize)]
struct Batch<'a> {
    install_id: &'a InstallId,
    version: &'static str,
    os: &'static str,
    arch: &'static str,
    events: &'a [Recorded],
}

impl CoreSessionClient {
    pub async fn send_telemetry(
        &self,
        install: &InstallId,
        events: &[Recorded],
    ) -> Result<(), NetworkError> {
        let batch = Batch {
            install_id: install,
            version: env!("CARGO_PKG_VERSION"),
            os: if cfg!(target_arch = "wasm32") {
                "web"
            } else {
                std::env::consts::OS
            },
            arch: std::env::consts::ARCH,
            events,
        };
        Self::send(
            self.http.post(self.url(PATH)).json(&batch),
            "send telemetry",
        )
        .await
        .map(drop)
    }
}
