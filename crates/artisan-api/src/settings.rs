use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SettingOwner {
    Forge,
    Editor,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SettingScope {
    Account,
    Device,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SettingKind {
    SubagentLimit,
    Bool,
    SystemSwitch,
    ModelCustomizations,
    RemoteDesktops,
    Daemon,
    Choice { values: &'static [Option<u32>] },
    Options { values: &'static [&'static str] },
    Text { hint: &'static str },
}

#[derive(Debug, thiserror::Error)]
pub enum SettingValueError {
    #[error("{key} takes a positive whole number up to 4294967295 or null for unlimited")]
    InvalidSubagentLimit {
        key: &'static str,
        #[source]
        source: serde_json::Error,
    },
    #[error("{key} takes true or false")]
    NotBool { key: &'static str },
    #[error("{key} takes true, false or null to follow the system")]
    NotSystemSwitch { key: &'static str },
    #[error("{key} takes {hint}")]
    NotText {
        key: &'static str,
        hint: &'static str,
    },
    #[error("{key} takes one of {}", listed(values))]
    NotAChoice {
        key: &'static str,
        values: &'static [Option<u32>],
    },
    #[error("{key} takes one of {}", values.join(", "))]
    NotAnOption {
        key: &'static str,
        values: &'static [&'static str],
    },
    #[error("{key} takes remote desktop preferences")]
    RemoteDesktops {
        key: &'static str,
        #[source]
        source: serde_json::Error,
    },
    #[error("{key} takes an assistant profile")]
    Daemon {
        key: &'static str,
        #[source]
        source: crate::daemon::InvalidProfile,
    },
    #[error("{key} takes a model customization set")]
    ModelCustomizations {
        key: &'static str,
        #[source]
        source: crate::ModelCustomizationsError,
    },
}

fn listed(values: &[Option<u32>]) -> String {
    values
        .iter()
        .map(|value| value.map_or_else(|| "null".to_owned(), |n| n.to_string()))
        .collect::<Vec<_>>()
        .join(", ")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct SettingDecl {
    pub key: &'static str,
    pub owner: SettingOwner,
    pub scope: SettingScope,
    pub kind: SettingKind,
    pub default: &'static str,
    pub label: &'static str,
    pub description: &'static str,
    pub needs_approval: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Switch {
    Stored(bool),
    Unset(bool),
    Damaged(bool),
}

impl Switch {
    #[must_use]
    pub const fn on(self) -> bool {
        match self {
            Self::Stored(on) | Self::Unset(on) | Self::Damaged(on) => on,
        }
    }
}

impl SettingDecl {
    #[must_use]
    pub fn switch(&self, stored: Option<&Value>) -> Switch {
        match stored {
            Some(Value::Bool(on)) => Switch::Stored(*on),
            None => Switch::Unset(self.declared_switch()),
            Some(_) => Switch::Damaged(self.declared_switch()),
        }
    }

    fn declared_switch(&self) -> bool {
        self.default_value().as_bool().unwrap_or_else(|| {
            unreachable!(
                "invariant: setting {} is read as a switch, so it declares an on or off default",
                self.key
            )
        })
    }

    #[must_use]
    pub fn default_value(&self) -> Value {
        serde_json::from_str(self.default).unwrap_or_else(|error| {
            unreachable!(
                "invariant: setting {} declares a JSON default: {error}",
                self.key
            )
        })
    }

    pub fn check(&self, value: &Value) -> Result<(), SettingValueError> {
        let key = self.key;
        match self.kind {
            SettingKind::SubagentLimit => serde_json::from_value::<SubagentLimit>(value.clone())
                .map(drop)
                .map_err(|source| SettingValueError::InvalidSubagentLimit { key, source }),
            SettingKind::RemoteDesktops => crate::desktop::Preferences::deserialize(value)
                .map(drop)
                .map_err(|source| SettingValueError::RemoteDesktops { key, source }),
            SettingKind::Daemon => crate::daemon::Profile::read(Some(value))
                .map(drop)
                .map_err(|source| SettingValueError::Daemon { key, source }),
            SettingKind::ModelCustomizations => crate::model_customizations(value)
                .map(|_| ())
                .map_err(|source| SettingValueError::ModelCustomizations { key, source }),
            SettingKind::Bool if value.is_boolean() => Ok(()),
            SettingKind::Bool => Err(SettingValueError::NotBool { key }),
            SettingKind::SystemSwitch if value.is_boolean() || value.is_null() => Ok(()),
            SettingKind::SystemSwitch => Err(SettingValueError::NotSystemSwitch { key }),
            SettingKind::Text { .. } if value.is_string() => Ok(()),
            SettingKind::Text { hint } => Err(SettingValueError::NotText { key, hint }),
            SettingKind::Options { values } => match value.as_str() {
                Some(given) if values.contains(&given) => Ok(()),
                Some(_) | None => Err(SettingValueError::NotAnOption { key, values }),
            },
            SettingKind::Choice { values } => {
                let given = match value {
                    Value::Null => Some(None),
                    Value::Number(number) => number
                        .as_u64()
                        .and_then(|number| u32::try_from(number).ok())
                        .map(Some),
                    Value::Bool(_) | Value::String(_) | Value::Array(_) | Value::Object(_) => None,
                };
                if given.is_some_and(|given| values.contains(&given)) {
                    Ok(())
                } else {
                    Err(SettingValueError::NotAChoice { key, values })
                }
            }
        }
    }
}

pub type SubagentLimit = Option<std::num::NonZeroU32>;

pub const SUBAGENT_LIMIT_KEY: &str = "subagent_limit";

pub const THREAD_RETENTION_DAYS_KEY: &str = "thread_retention_days";

pub const CURATED_MODELS_KEY: &str = "curated_models";

pub const SHOW_ALL_MODELS_KEY: &str = "show_all_models";

pub const ZOOM_KEY: &str = "zoom";

const ZOOM_PERCENTS: &[Option<u32>] = &[
    Some(67),
    Some(75),
    Some(80),
    Some(90),
    Some(100),
    Some(110),
    Some(125),
    Some(150),
    Some(175),
    Some(200),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EngineBehaviour {
    ClaudeCodeMode,
    CodexCodeMode,
    CodexBackgroundCompaction,
    OpenCodeCodeMode,
}

impl crate::EngineId {
    #[must_use]
    pub const fn behaviours(self) -> &'static [EngineBehaviour] {
        use EngineBehaviour as B;
        match self {
            Self::Claude => &[B::ClaudeCodeMode],
            Self::Codex => &[B::CodexCodeMode, B::CodexBackgroundCompaction],
            Self::OpenCode => &[B::OpenCodeCodeMode],
            Self::Antigravity => &[],
        }
    }
}

impl EngineBehaviour {
    #[must_use]
    pub const fn declaration(self) -> SettingDecl {
        let (key, label, default, description) = match self {
            Self::ClaudeCodeMode => (
                "claude_code_mode",
                "Code mode",
                "false",
                "Request experimental Code Mode in Claude Code.",
            ),
            Self::CodexCodeMode => (
                "codex_code_mode",
                "Code mode",
                "false",
                "Let ChatGPT call tools from JavaScript.",
            ),
            Self::CodexBackgroundCompaction => (
                "codex_background_compaction",
                "Background compaction",
                "false",
                "Let ChatGPT summarise context while it works.",
            ),
            Self::OpenCodeCodeMode => (
                "opencode_code_mode",
                "Code mode",
                "true",
                "Use Code Mode for MCP servers provided by Forge.",
            ),
        };
        SettingDecl {
            key,
            owner: SettingOwner::Forge,
            scope: SettingScope::Account,
            kind: SettingKind::Bool,
            default,
            label,
            description,
            needs_approval: false,
        }
    }
}

const fn engine_setting(engine: crate::EngineId) -> SettingDecl {
    SettingDecl {
        key: engine.enabled_setting(),
        owner: SettingOwner::Forge,
        scope: SettingScope::Account,
        kind: SettingKind::Bool,
        default: "true",
        label: engine.display_name(),
        description: "Allow this engine to start new turns.",
        needs_approval: false,
    }
}

pub const SETTINGS: &[SettingDecl] = &[
    SettingDecl {
        key: crate::daemon::ENABLED,
        owner: SettingOwner::Forge,
        scope: SettingScope::Account,
        kind: SettingKind::Bool,
        default: "false",
        label: "Daemon",
        description: "One assistant, one conversation per project and a briefing on Home. Your existing threads stay available.",
        needs_approval: true,
    },
    SettingDecl {
        key: crate::daemon::PROFILE,
        owner: SettingOwner::Forge,
        scope: SettingScope::Account,
        kind: SettingKind::Daemon,
        default: "{}",
        label: "Assistant",
        description: "Configure the shared voice, initiative and models in Daemon settings.",
        needs_approval: true,
    },
    engine_setting(crate::EngineId::Claude),
    engine_setting(crate::EngineId::Codex),
    engine_setting(crate::EngineId::OpenCode),
    engine_setting(crate::EngineId::Antigravity),
    EngineBehaviour::ClaudeCodeMode.declaration(),
    EngineBehaviour::CodexCodeMode.declaration(),
    EngineBehaviour::CodexBackgroundCompaction.declaration(),
    EngineBehaviour::OpenCodeCodeMode.declaration(),
    SettingDecl {
        key: crate::HIDE_BAD_MODEL_OPTIONS_KEY,
        owner: SettingOwner::Editor,
        scope: SettingScope::Account,
        kind: SettingKind::Bool,
        default: "true",
        label: "Hide bad model options",
        description: "Hide Max and Ultra for Claude and ChatGPT, plus Light and Extra High for Opus 5.5. Existing selections remain visible. An explicit curated_models value takes priority.",
        needs_approval: false,
    },
    SettingDecl {
        key: crate::MODEL_CUSTOMIZATIONS_KEY,
        owner: SettingOwner::Forge,
        scope: SettingScope::Account,
        kind: SettingKind::ModelCustomizations,
        default: "{\"version\":1,\"rules\":[]}",
        label: "Model customizations",
        description: "Scoped labels, normalized semantics and visibility for discovered native model options.",
        needs_approval: false,
    },
    SettingDecl {
        key: "suggestions",
        owner: SettingOwner::Forge,
        scope: SettingScope::Account,
        kind: SettingKind::Bool,
        default: "true",
        label: "Suggest the next message",
        description: "After each turn, guess the user's next message and offer it in the composer.",
        needs_approval: false,
    },
    SettingDecl {
        key: "you_should_know",
        owner: SettingOwner::Forge,
        scope: SettingScope::Account,
        kind: SettingKind::Bool,
        default: "true",
        label: "You should know",
        description: "Once a thread has done enough work, look for something the user might miss and note it.",
        needs_approval: false,
    },
    SettingDecl {
        key: "summary_titles",
        owner: SettingOwner::Forge,
        scope: SettingScope::Account,
        kind: SettingKind::Bool,
        default: "true",
        label: "Summary titles",
        description: "Name threads with the engine's generated summary. Off, a thread keeps the title from its first message.",
        needs_approval: false,
    },
    SettingDecl {
        key: "continue_after_restart",
        owner: SettingOwner::Forge,
        scope: SettingScope::Account,
        kind: SettingKind::Bool,
        default: "true",
        label: "Continue after a restart",
        description: "When Forge restarts (an update, a crash) while threads are working, carry on their turns where they stopped.",
        needs_approval: false,
    },
    SettingDecl {
        key: "retry_when_overloaded",
        owner: SettingOwner::Forge,
        scope: SettingScope::Account,
        kind: SettingKind::Bool,
        default: "true",
        label: "Keep retrying when the provider is overloaded",
        description: "When a turn fails because the provider is at capacity or briefly unavailable (overloaded, 5xx), park the thread and keep retrying it, waiting longer each time, until it goes through.",
        needs_approval: false,
    },
    SettingDecl {
        key: "continue_after_usage_limit",
        owner: SettingOwner::Forge,
        scope: SettingScope::Account,
        kind: SettingKind::Bool,
        default: "true",
        label: "Continue when the usage limit resets",
        description: "When a turn stops because the account ran out of usage, park the thread and carry its turn on once the limit resets.",
        needs_approval: false,
    },
    SettingDecl {
        key: SUBAGENT_LIMIT_KEY,
        owner: SettingOwner::Forge,
        scope: SettingScope::Account,
        kind: SettingKind::SubagentLimit,
        default: "null",
        label: "Concurrent subagents",
        description: "Maximum number of subagents a thread can run at once across engines. Null means unlimited.",
        needs_approval: true,
    },
    SettingDecl {
        key: THREAD_RETENTION_DAYS_KEY,
        owner: SettingOwner::Forge,
        scope: SettingScope::Account,
        kind: SettingKind::Choice {
            values: &[None, Some(7), Some(14), Some(30), Some(90), Some(365)],
        },
        default: "30",
        label: "Delete inactive threads",
        description: "Delete a thread, its messages and its images once nothing has happened in it for this many days; null keeps every thread. Working, waiting and parked threads, and threads whose agents or handoffs are still active, are kept.",
        needs_approval: true,
    },
    SettingDecl {
        key: CURATED_MODELS_KEY,
        owner: SettingOwner::Editor,
        scope: SettingScope::Account,
        kind: SettingKind::SystemSwitch,
        default: "null",
        label: "Curated models",
        description: "Turn on to show recommended models and options, or off to show all. Set to null to resume the separate show_all_models and hide_bad_model_options choices. Reads reflect the switch in Settings.",
        needs_approval: false,
    },
    SettingDecl {
        key: SHOW_ALL_MODELS_KEY,
        owner: SettingOwner::Editor,
        scope: SettingScope::Account,
        kind: SettingKind::Bool,
        default: "false",
        label: "Show all models",
        description: "List every Claude and ChatGPT model in the picker. An explicit curated_models value takes priority.",
        needs_approval: false,
    },
    SettingDecl {
        key: "notifications",
        owner: SettingOwner::Editor,
        scope: SettingScope::Device,
        kind: SettingKind::Bool,
        default: "true",
        label: "Notifications",
        description: "Notify when a thread finishes or needs the user while the Editor is in the background.",
        needs_approval: false,
    },
    SettingDecl {
        key: "daemon_groove",
        owner: SettingOwner::Editor,
        scope: SettingScope::Device,
        kind: SettingKind::Bool,
        default: "false",
        label: "Groove",
        description: "Move the assistant to audio playing on this computer.",
        needs_approval: true,
    },
    SettingDecl {
        key: "cache_warnings",
        owner: SettingOwner::Editor,
        scope: SettingScope::Account,
        kind: SettingKind::Bool,
        default: "true",
        label: "Token cache warnings",
        description: "Warn above a thread when its token cache has expired and the next message may cost more.",
        needs_approval: false,
    },
    SettingDecl {
        key: crate::desktop::SETTINGS_KEY,
        owner: SettingOwner::Editor,
        scope: SettingScope::Device,
        kind: SettingKind::RemoteDesktops,
        default: "{}",
        label: "Remote Desktops",
        description: "Picture quality, bandwidth, display size and keyboard shortcuts for all remote desktops.",
        needs_approval: false,
    },
    SettingDecl {
        key: "lower_refresh_rate",
        owner: SettingOwner::Editor,
        scope: SettingScope::Device,
        kind: SettingKind::Bool,
        default: "false",
        label: "Lower refresh rate",
        description: "Cap the Editor's redraws at 60 frames per second; off, it matches the monitor's refresh rate.",
        needs_approval: false,
    },
    SettingDecl {
        key: "theme",
        owner: SettingOwner::Editor,
        scope: SettingScope::Account,
        kind: SettingKind::Options {
            values: &["system", "light", "dark"],
        },
        default: "\"system\"",
        label: "Theme",
        description: "Use a dark or light theme, or follow the system theme.",
        needs_approval: false,
    },
    SettingDecl {
        key: "voice_enabled",
        owner: SettingOwner::Editor,
        scope: SettingScope::Device,
        kind: SettingKind::Bool,
        default: "false",
        label: "Voice",
        description: "Transcribe speech on this computer.",
        needs_approval: false,
    },
    SettingDecl {
        key: "speech_model",
        owner: SettingOwner::Editor,
        scope: SettingScope::Device,
        kind: SettingKind::Options {
            values: &[
                "auto",
                "cohere-transcribe-2.0-nano",
                "parakeet-ultra",
                "whisper-large-v3-turbo",
            ],
        },
        default: "\"auto\"",
        label: "Speech model",
        description: "Which model to use for local transcription.",
        needs_approval: false,
    },
    SettingDecl {
        key: "microphone",
        owner: SettingOwner::Editor,
        scope: SettingScope::Device,
        kind: SettingKind::Text {
            hint: "Input device on this computer",
        },
        default: "\"\"",
        label: "Microphone",
        description: "Use this input for speech on this computer.",
        needs_approval: false,
    },
    SettingDecl {
        key: "share_usage",
        owner: SettingOwner::Editor,
        scope: SettingScope::Account,
        kind: SettingKind::Bool,
        default: "false",
        label: "Usage analytics",
        description: "Share which engines, models and settings you use. Never your prompts, code or file names.",
        needs_approval: false,
    },
    SettingDecl {
        key: "share_crashes",
        owner: SettingOwner::Editor,
        scope: SettingScope::Account,
        kind: SettingKind::Bool,
        default: "false",
        label: "Crash reports",
        description: "Share where in the Editor's own code a crash happened. Never your prompts, code or file names.",
        needs_approval: false,
    },
    SettingDecl {
        key: "speech_language",
        owner: SettingOwner::Editor,
        scope: SettingScope::Account,
        kind: SettingKind::Text {
            hint: "Language code or auto",
        },
        default: "\"auto\"",
        label: "Speech language",
        description: "Use this language for speech model recommendations.",
        needs_approval: false,
    },
    SettingDecl {
        key: "artisan_system_prompt",
        owner: SettingOwner::Forge,
        scope: SettingScope::Account,
        kind: SettingKind::Bool,
        default: "true",
        label: "System prompt for Artisan Editor",
        description: "Include the built-in Artisan Editor instructions when starting an engine.",
        needs_approval: false,
    },
    SettingDecl {
        key: "dark_mode",
        owner: SettingOwner::Editor,
        scope: SettingScope::Account,
        kind: SettingKind::Bool,
        default: "true",
        label: "Dark mode",
        description: "Draw the Editor in its dark theme; off draws the light theme.",
        needs_approval: false,
    },
    SettingDecl {
        key: "font_set",
        owner: SettingOwner::Editor,
        scope: SettingScope::Account,
        kind: SettingKind::Options {
            values: &["spline", "system", "artisan"],
        },
        default: "\"spline\"",
        label: "Fonts",
        description: "Choose \"artisan\" for Artisan Neo and Artisan Neo Mono, \"spline\" for Spline Sans and Spline Sans Mono, or \"system\" for the platform's UI and monospace fonts.",
        needs_approval: false,
    },
    SettingDecl {
        key: "streaming_mode",
        owner: SettingOwner::Editor,
        scope: SettingScope::Account,
        kind: SettingKind::Options {
            values: &["smooth", "swift"],
        },
        default: "\"smooth\"",
        label: "Text Streaming",
        description: "How a reply appears while it streams: \"smooth\" fades new text in briefly as it arrives, \"swift\" shows it immediately without reveal animation.",
        needs_approval: false,
    },
    SettingDecl {
        key: "displayed_artwork",
        owner: SettingOwner::Editor,
        scope: SettingScope::Account,
        kind: SettingKind::Options {
            values: &[
                "none",
                "cherry_blossom",
                "swallows",
                "koi",
                "heron",
                "jellyfish",
            ],
        },
        default: "\"none\"",
        label: "Artwork",
        description: "Show a grayscale watercolor along the edges of the conversation panel.",
        needs_approval: false,
    },
    SettingDecl {
        key: "graphics_vsync",
        owner: SettingOwner::Editor,
        scope: SettingScope::Device,
        kind: SettingKind::Bool,
        default: "true",
        label: "Match monitor refresh rate",
        description: "Synchronize presentation to the current monitor; with this and the lower refresh rate both off, rendering is uncapped.",
        needs_approval: false,
    },
    SettingDecl {
        key: "reduced_motion",
        owner: SettingOwner::Editor,
        scope: SettingScope::Account,
        kind: SettingKind::SystemSwitch,
        default: "null",
        label: "Reduce motion",
        description: "Turn off nonessential animation in the Editor; null follows the system's reduced motion setting.",
        needs_approval: false,
    },
    SettingDecl {
        key: "high_contrast",
        owner: SettingOwner::Editor,
        scope: SettingScope::Account,
        kind: SettingKind::Bool,
        default: "false",
        label: "Higher contrast",
        description: "Draw text, borders and focus rings with stronger contrast.",
        needs_approval: false,
    },
    SettingDecl {
        key: ZOOM_KEY,
        owner: SettingOwner::Editor,
        scope: SettingScope::Device,
        kind: SettingKind::Choice {
            values: ZOOM_PERCENTS,
        },
        default: "100",
        label: "Scaling",
        description: "How large the Editor draws everything, in percent of the display's own scale: text, spacing, icons and images grow together, like zooming a page in a browser.",
        needs_approval: false,
    },
];

#[must_use]
pub fn switch_decl(key: &str) -> &'static SettingDecl {
    setting_decl(key)
        .filter(|decl| matches!(decl.kind, SettingKind::Bool))
        .unwrap_or_else(|| unreachable!("invariant: {key} is a declared on or off setting"))
}

#[must_use]
pub fn choice_values(key: &str) -> &'static [Option<u32>] {
    match setting_decl(key).map(|decl| decl.kind) {
        Some(SettingKind::Choice { values }) => values,
        Some(
            SettingKind::Bool
            | SettingKind::SubagentLimit
            | SettingKind::SystemSwitch
            | SettingKind::RemoteDesktops
            | SettingKind::Daemon
            | SettingKind::ModelCustomizations
            | SettingKind::Options { .. }
            | SettingKind::Text { .. },
        )
        | None => unreachable!("invariant: {key} is a declared choice setting"),
    }
}

#[must_use]
pub fn setting_decl(key: &str) -> Option<&'static SettingDecl> {
    SETTINGS.iter().find(|decl| decl.key == key)
}

#[must_use]
pub fn superseded_setting(key: &str) -> Option<&'static str> {
    (key == "dark_mode").then_some("theme")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SettingSaved {
    pub revision: crate::Seq,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "call", rename_all = "snake_case")]
pub enum EditorCall {
    HostsList,
    HostAdd {
        kind: String,
        #[serde(default)]
        distro: Option<String>,
        #[serde(default)]
        address: Option<String>,
        #[serde(default)]
        code: Option<String>,
        #[serde(default)]
        fingerprint: Option<String>,
    },
    HostRemove {
        host: String,
    },
    HostSwitch {
        host: String,
    },
    SettingGet {
        key: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        also: Vec<String>,
    },
    SettingSet {
        key: String,
        value: Value,
    },
    OpenThread {
        thread: crate::ThreadId,
    },
    OpenSettings {
        page: String,
    },
    McpSignIn {
        server: String,
        #[serde(default)]
        navigate_user: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EditorReply {
    Ok(Value),
    Error(String),
}
