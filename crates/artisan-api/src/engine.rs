use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EngineId {
    Claude,
    Codex,
    #[serde(rename = "opencode")]
    OpenCode,
    Antigravity,
}

impl EngineId {
    pub const ALL: [Self; 4] = [Self::Claude, Self::Codex, Self::OpenCode, Self::Antigravity];

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::OpenCode => "opencode",
            Self::Antigravity => "antigravity",
        }
    }

    #[must_use]
    pub const fn enabled_setting(self) -> &'static str {
        match self {
            Self::Claude => "claude_enabled",
            Self::Codex => "codex_enabled",
            Self::OpenCode => "opencode_enabled",
            Self::Antigravity => "antigravity_enabled",
        }
    }

    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Claude => "Claude Code",
            Self::Codex => "ChatGPT",
            Self::OpenCode => "OpenCode",
            Self::Antigravity => "Antigravity",
        }
    }

    #[must_use]
    pub const fn pools_accounts(self) -> bool {
        matches!(self, Self::Claude | Self::Codex)
    }

    #[must_use]
    pub const fn signs_in_per_computer(self) -> bool {
        match self {
            Self::Claude | Self::Antigravity => true,
            Self::Codex | Self::OpenCode => false,
        }
    }
}

impl fmt::Display for EngineId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for EngineId {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|engine| {
                engine.as_str() == value || (value == "opencode2" && *engine == Self::OpenCode)
            })
            .ok_or_else(|| format!("unknown engine {value:?}"))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(into = "SentEngineConfig")]
pub struct EngineConfig {
    pub engine: EngineId,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub effort: Option<String>,
    #[serde(default)]
    pub speed: Option<String>,
    #[serde(default)]
    pub variant: Option<String>,
    #[serde(default)]
    pub options: serde_json::Map<String, serde_json::Value>,
}

#[derive(Serialize)]
struct SentEngineConfig {
    engine: EngineId,
    #[serde(skip_serializing_if = "Option::is_none")]
    model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    effort: Option<String>,
    permissions: FullAccess,
    #[serde(skip_serializing_if = "Option::is_none")]
    speed: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    variant: Option<String>,
    #[serde(skip_serializing_if = "serde_json::Map::is_empty")]
    options: serde_json::Map<String, serde_json::Value>,
}

impl From<EngineConfig> for SentEngineConfig {
    fn from(config: EngineConfig) -> Self {
        let EngineConfig {
            engine,
            model,
            effort,
            speed,
            variant,
            options,
        } = config;
        Self {
            engine,
            model,
            effort,
            permissions: FullAccess::Full,
            speed,
            variant,
            options,
        }
    }
}

impl EngineConfig {
    pub(crate) const CUSTOM_COMPACTION: &str = "custom_compaction_window";
    pub(crate) const LEGACY_COMPACTION: &str = "compaction_window";

    pub(crate) fn compaction_window_key(&self) -> &'static str {
        if self.options.contains_key(Self::CUSTOM_COMPACTION) {
            Self::CUSTOM_COMPACTION
        } else {
            Self::LEGACY_COMPACTION
        }
    }

    pub fn compaction_window_override(&self) -> Option<u64> {
        self.window_override(self.compaction_window_key())
    }

    fn window_override(&self, key: &str) -> Option<u64> {
        self.options
            .get(key)
            .and_then(serde_json::Value::as_u64)
            .filter(|tokens| (1..=100_000_000).contains(tokens))
    }

    #[must_use]
    pub fn new(engine: EngineId) -> Self {
        Self {
            engine,
            model: None,
            effort: None,
            speed: None,
            variant: None,
            options: serde_json::Map::new(),
        }
    }

    #[must_use]
    pub fn context_window_override(&self) -> Option<u64> {
        self.window_override("context_window")
    }
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FullAccess {
    Full,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Model {
    #[serde(default, skip_serializing_if = "crate::ModelEvidence::is_empty")]
    pub evidence: crate::ModelEvidence,
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub efforts: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_effort: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub effort_notes: Vec<EffortNote>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub context_windows: Vec<ContextWindow>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub supports_images: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub speeds: Vec<Speed>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub variants: Vec<Variant>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_variant: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lab: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub section: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EffortNote {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub special: bool,
    pub effort: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub advisory: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Speed {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub default: bool,
}

impl Model {
    pub fn variant_for(&self, chosen: Option<&str>) -> Option<String> {
        chosen
            .filter(|chosen| self.variants.iter().any(|variant| variant.id == *chosen))
            .map(str::to_owned)
            .or_else(|| self.default_variant.clone())
    }

    pub fn fit(&self, config: &mut EngineConfig) {
        *config = self.resolve_config(config, &[]).effective;
    }
}

pub const MODEL_CONFIGS_KEY: &str = "model_engine_configs";

pub const HARNESS_CONFIGS_KEY: &str = "harness_engine_configs";

pub const LAST_PROJECT_KEY: &str = "last_project";

pub const MODEL_GROUPS_KEY: &str = "model_groups";

#[must_use]
pub fn model_config_key(engine: EngineId, model: &str) -> String {
    format!("{engine}/{model}")
}

#[must_use]
pub fn saved_model_config<'a>(
    configs: &'a std::collections::BTreeMap<String, EngineConfig>,
    engine: EngineId,
    model: &str,
) -> Option<&'a EngineConfig> {
    configs
        .get(&model_config_key(engine, model))
        .into_iter()
        .chain(configs.values())
        .find(|config| config.engine == engine && config.model.as_deref() == Some(model))
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Variant {
    pub id: String,
    pub label: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EngineStatus {
    #[serde(default, skip_serializing_if = "crate::DiscoveryState::is_unknown")]
    pub discovery: crate::DiscoveryState,
    pub engine: EngineId,
    pub install: InstallState,
    pub sign_in: SignInState,
    pub models: std::sync::Arc<[Model]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_model: Option<String>,
    #[serde(default, skip_serializing_if = "<[SlashCommand]>::is_empty")]
    pub commands: std::sync::Arc<[SlashCommand]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<UsageLimits>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub integrity: Option<Integrity>,
    #[serde(default, skip_serializing_if = "<[PublishedVersion]>::is_empty")]
    pub versions: std::sync::Arc<[PublishedVersion]>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub partial_models: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub partial_commands: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub accounts: Vec<AccountStatus>,
    #[serde(default, skip_serializing_if = "pooling_included")]
    pub primary_pooling: Pooling,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Pooling {
    #[default]
    Included,
    Excluded,
}

impl Pooling {
    #[must_use]
    pub const fn is_included(self) -> bool {
        matches!(self, Self::Included)
    }
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde's skip_serializing_if hands the field over by reference"
)]
const fn pooling_included(pooling: &Pooling) -> bool {
    pooling.is_included()
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct AccountId(String);

impl AccountId {
    #[must_use]
    pub const fn new(id: String) -> Self {
        Self(id)
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for AccountId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Seat {
    #[default]
    Primary,
    Pooled {
        account: AccountId,
    },
}

impl Seat {
    #[must_use]
    pub(crate) const fn is_primary(&self) -> bool {
        matches!(self, Self::Primary)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AccountStatus {
    pub id: AccountId,
    pub sign_in: SignInState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<UsageLimits>,
    #[serde(default, skip_serializing_if = "pooling_included")]
    pub pooling: Pooling,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlashCommand {
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Integrity {
    VendorSha256,
    VendorSha512,
    NpmSha512,
    ArtisanSha256,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublishedVersion {
    pub version: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub installed: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub current: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unsupported: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum InstallState {
    Absent,
    Downloading {
        version: String,
        received: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        total: Option<u64>,
    },
    Verifying {
        version: String,
    },
    Installed {
        version: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        update: Option<String>,
    },
    Failed {
        message: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum SignInState {
    Unknown,
    SignedOut,
    LoggingIn {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        url: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        code: Option<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        accepts_code: bool,
    },
    SignedIn {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        account: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        plan: Option<PlanReading>,
    },
    Failed {
        message: String,
    },
}

impl SignInState {
    #[must_use]
    pub const fn credits(&self) -> Option<u32> {
        match self {
            Self::SignedIn {
                plan: Some(PlanReading::Known { plan }),
                ..
            } => match plan.capacity() {
                Capacity::Credits(credits) => Some(credits),
                Capacity::Unpooled => None,
            },
            Self::SignedIn { .. }
            | Self::Unknown
            | Self::SignedOut
            | Self::LoggingIn { .. }
            | Self::Failed { .. } => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PlanReading {
    Known { plan: Plan },
    Unrecognised { raw: String },
}

impl PlanReading {
    #[must_use]
    pub fn label(&self) -> Option<&'static str> {
        match self {
            Self::Known { plan } => Some(plan.label()),
            Self::Unrecognised { .. } => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Plan {
    ApiKey,
    ClaudeFree,
    ClaudePro,
    ClaudeMax,
    ClaudeUltra,
    ClaudeTeam,
    ClaudeEnterprise,
    ChatgptFree,
    ChatgptGo,
    ChatgptPlus,
    ChatgptPro100,
    ChatgptPro200,
    ChatgptPro500,
    ChatgptBusiness,
    ChatgptBusinessPremium,
    ChatgptEnterprise,
    ChatgptEdu,
    GoogleFree,
    GooglePro,
    GoogleUltra,
    OpencodeGo,
    OpencodeZen,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Capacity {
    Credits(u32),
    Unpooled,
}

impl Plan {
    #[must_use]
    const fn label(self) -> &'static str {
        match self {
            Self::ApiKey => "API Key",
            Self::ClaudeFree | Self::ChatgptFree | Self::GoogleFree => "Free Plan",
            Self::ClaudePro => "Claude Pro",
            Self::ClaudeMax => "Claude Max",
            Self::ClaudeUltra => "Claude Ultra",
            Self::ClaudeTeam => "Claude Team",
            Self::ClaudeEnterprise => "Claude Enterprise",
            Self::ChatgptGo => "ChatGPT Go",
            Self::ChatgptPlus => "ChatGPT Plus",
            Self::ChatgptPro100 => "ChatGPT Pro 100",
            Self::ChatgptPro200 => "ChatGPT Pro 200",
            Self::ChatgptPro500 => "ChatGPT Pro 500",
            Self::ChatgptBusiness => "ChatGPT Business",
            Self::ChatgptBusinessPremium => "ChatGPT Business Premium",
            Self::ChatgptEnterprise => "ChatGPT Enterprise",
            Self::ChatgptEdu => "ChatGPT Edu",
            Self::GooglePro => "Google AI Pro",
            Self::GoogleUltra => "Google AI Ultra",
            Self::OpencodeGo => "OpenCode Go",
            Self::OpencodeZen => "OpenCode Zen",
        }
    }

    #[must_use]
    pub const fn capacity(self) -> Capacity {
        match self {
            Self::ClaudePro | Self::ChatgptPlus => Capacity::Credits(20),
            Self::ClaudeMax | Self::ChatgptPro100 => Capacity::Credits(100),
            Self::ClaudeUltra | Self::ChatgptPro200 => Capacity::Credits(400),
            Self::ApiKey
            | Self::ClaudeFree
            | Self::ClaudeTeam
            | Self::ClaudeEnterprise
            | Self::ChatgptFree
            | Self::ChatgptGo
            | Self::ChatgptPro500
            | Self::ChatgptBusiness
            | Self::ChatgptBusinessPremium
            | Self::ChatgptEnterprise
            | Self::ChatgptEdu
            | Self::GoogleFree
            | Self::GooglePro
            | Self::GoogleUltra
            | Self::OpencodeGo
            | Self::OpencodeZen => Capacity::Unpooled,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UsageLimits {
    pub windows: Vec<UsageWindow>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spend: Option<Box<UsageSpend>>,
    pub read_at: crate::Timestamp,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UsageSpend {
    pub periods: Vec<SpendLine>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub models: Vec<SpendLine>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SpendLine {
    pub label: String,
    pub cost_usd: f64,
    pub tokens: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UsageCadence {
    Session,
    Week,
    Month,
    #[default]
    Other,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UsageWindow {
    pub label: String,
    #[serde(default)]
    pub cadence: UsageCadence,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    pub used_percent: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<crate::Timestamp>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forecast: Option<UsageForecast>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UsageReset {
    Ahead { left: std::time::Duration },
    AboutNow,
    Passed,
}

impl UsageReset {
    pub const SETTLES_WITHIN: std::time::Duration = std::time::Duration::from_hours(1);

    #[must_use]
    pub fn at(resets_at: crate::Timestamp, now: crate::Timestamp) -> Self {
        let apart = std::time::Duration::from_millis(resets_at.abs_diff(now));
        if resets_at > now {
            Self::Ahead { left: apart }
        } else if apart < Self::SETTLES_WITHIN {
            Self::AboutNow
        } else {
            Self::Passed
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ForecastBasis {
    Pattern,
    Pace,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum UsageForecast {
    RunsOut {
        basis: ForecastBasis,
        likely: crate::Timestamp,
        earliest: crate::Timestamp,
        latest: ForecastLatest,
    },
    Lasts {
        basis: ForecastBasis,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "at", rename_all = "snake_case")]
pub enum ForecastLatest {
    RunsOut(crate::Timestamp),
    MayLast,
}

#[cfg(test)]
#[path = "../tests/engine/shared_status.rs"]
mod shared_status_tests;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextWindow {
    pub tokens: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub override_tokens: Option<u64>,
}

impl Model {
    pub fn normalize_context_window(&self, config: &mut EngineConfig) {
        if let Some(migrated) = self.migrate_config(config) {
            *config = migrated;
        }
        if config.options.contains_key("context_window")
            && !config.context_window_override().is_some_and(|tokens| {
                self.context_windows
                    .iter()
                    .any(|choice| choice.override_tokens == Some(tokens))
            })
        {
            config.options.remove("context_window");
        }
    }
}
