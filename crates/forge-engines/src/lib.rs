mod account;
pub mod antigravity;
mod catalog;
pub mod claude;
pub mod codex;
mod commands;
mod compaction;
mod customise;
mod engines;
mod expansion;
#[cfg(test)]
#[path = "../tests/fakes/support.rs"]
mod fake_engine;
mod final_reply;
mod harness;
mod home;
mod install;
mod manager;
mod marketplace;
pub mod mcp_oauth;
mod mentions;
mod native;
pub mod opencode;
mod plan;
pub mod pool;
pub mod process;
mod provider;
mod question;
mod reasoning;
mod resident;
mod retained;
mod rpc;
mod safety;
pub mod trace;
#[cfg(test)]
#[path = "../tests/transcript/unit.rs"]
mod transcript_tests;
mod usage;
pub mod wsl;

pub use account::{SignIn, SubmitCodeError};
pub use commands::{MissingPrompt, normalize_command};
pub use compaction::{COMPACTION_NUDGE, compaction_prompt, is_compaction_summary};
pub(crate) use customise::materialize;
pub use customise::{
    ARTISAN_MCP, BROWSER_MCP, COMPUTER_MCP, Customisation, McpServer, PackSkillError, PackedSkills,
    PlacedSkill, PortableFile, PortableSkill, PromptApplied, PromptFile, RetireSkillError,
    UnpackSkillError, adopt_skill, apply_prompt, discard_skill, enabled_skills, inspect_prompt,
    install_skill, normalize_prompt, pack_skills, place_skill, prompt_digest, prompt_display,
    read_prompt_file, reconcile_skills, retire_skill, skill_catalog, undo_skill, with_gateway_mcp,
};
pub use customise::{
    AdoptSkillError, ApplyPromptError, DiscardSkillError, FindSkillError, ImportError,
    InstallSkillError, LaunchError, MaterializeError, ReadSkillsError, ReconcileSkillsError,
    RecoverSkillError, UndoSkillError,
};
pub use engines::{UserDirectories, host_entry, user_directories};
pub use final_reply::FINAL_REPLY_INSTRUCTIONS;
pub use harness::{
    Capabilities, ClearGoalError, EngineEvent, Failure, GoalClear, Harness, Input, Launch,
    LiveKind, Lodging, Outcome, ReasoningControl, Residency, ResidentNews, Retry, RunIo,
    SetTitleError, SideQueryError, SideReply, SideUsage, Turn, UserInput,
};
pub use manager::{
    AddAccountError, InstallError, ListVersionsError, NoBuild, NotInstalled, PooledLoginCodeError,
    RemoveAccountError, SetPoolingError, UnknownAccount, ValidateVersionError,
};
pub use manager::{BinaryLease, CachedListing, EngineChange, Engines, credentials};
pub use marketplace::{
    FetchSkillError, Marketplace, SearchSkillsError, fetch_skill, search_skills,
};
pub use mentions::{with_skill_mentions, with_thread_mentions};
pub use safety::is_downgrade;
pub use usage::UsageCache;
pub(crate) use usage::has_usage_reader;

use artisan_api::EngineId;
use std::sync::Arc;

#[must_use]
pub const fn capabilities(engine: EngineId) -> Capabilities {
    match engine {
        EngineId::Claude => Capabilities {
            goal_clear: GoalClear::SlashCommand,
            early_title_on_session: false,
            side_queries: true,
            reports_mcp_servers: true,
            reasoning: ReasoningControl::Effort,
        },
        EngineId::Codex => Capabilities {
            goal_clear: GoalClear::Protocol,
            early_title_on_session: true,
            side_queries: true,
            reports_mcp_servers: false,
            reasoning: ReasoningControl::Effort,
        },
        EngineId::OpenCode => Capabilities {
            goal_clear: GoalClear::Protocol,
            early_title_on_session: false,
            side_queries: true,
            reports_mcp_servers: false,
            reasoning: ReasoningControl::Variant,
        },
        EngineId::Antigravity => Capabilities {
            goal_clear: GoalClear::Protocol,
            early_title_on_session: false,
            side_queries: false,
            reports_mcp_servers: false,
            reasoning: ReasoningControl::Effort,
        },
    }
}

#[must_use]
pub fn harness(engine: EngineId) -> Arc<dyn Harness> {
    match engine {
        EngineId::Claude => Arc::new(claude::ClaudeHarness::new(Arc::new(claude::WallClock))),
        EngineId::OpenCode => Arc::new(opencode::OpenCodeHarness),
        EngineId::Antigravity => Arc::new(antigravity::AntigravityHarness),
        EngineId::Codex => Arc::new(codex::CodexHarness),
    }
}
