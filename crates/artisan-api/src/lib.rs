pub mod activity;
mod agent_names;
pub mod antigravity;
mod attention;
mod browser;
mod clock;
mod content;
pub mod daemon;
pub mod desktop;
mod engine;
mod event;
mod extensions;
mod failure;
#[cfg(feature = "folded")]
pub mod folded;
mod ids;
mod image;
mod item;
pub mod media;
mod memory;
mod model;
pub mod platform;
mod raw;
mod reassembly;
mod request;
mod resource;
mod rows;
mod search;
mod secret;
mod settings;
mod source_index;
mod thread;
#[cfg(all(feature = "tls", not(target_arch = "wasm32")))]
pub mod tls;
mod tool_names;
mod tunnel;
mod wire;
mod workflow;

pub use agent_names::{AGENT_NAMES, HeldAgentNames, fallback_agent_name};
pub use attention::{AttentionPolicy, AttentionReason};
pub use browser::{
    BrowserConnection, BrowserIcon, BrowserId, BrowserPairCode, Browsers, ListenProblem,
    PairedBrowser,
};
pub use clock::WallClock;
pub use content::{
    CONTENT_RANGE_BYTES, ContentId, ContentQuery, ContentRange, ContentRef, INLINE_TEXT_BYTES,
    TextContent, ToolBody,
};
pub use engine::{
    AccountId, AccountStatus, Capacity, ContextWindow, EffortNote, EngineConfig, EngineId,
    EngineStatus, ForecastBasis, ForecastLatest, FullAccess, HARNESS_CONFIGS_KEY, InstallState,
    Integrity, LAST_PROJECT_KEY, MODEL_CONFIGS_KEY, MODEL_GROUPS_KEY, Model, Plan, PlanReading,
    Pooling, PublishedVersion, Seat, SignInState, SlashCommand, Speed, SpendLine, UsageCadence,
    UsageForecast, UsageLimits, UsageReset, UsageSpend, UsageWindow, Variant, model_config_key,
    saved_model_config,
};
pub use event::{Activity, Envelope, Event, LiveCoverage, LiveTarget};
pub use extensions::{
    CallbackIssuer, CatalogSkill, EngineCommand, GlobalPrompt, InstallListing, Listing,
    MCP_AUTH_KEY, McpAuthStatus, McpMutation, McpServer, McpSignInFinish, McpSignInStart,
    McpSignInStarted, McpSignOut, PromptCandidate, PromptEngineState, PromptEngineStatus,
    ResolvePrompt, SavePrompt, SkillAction, SkillEngineState, SkillEngineStatus, SkillOrigin,
    is_displayable_oauth_code,
};
pub use failure::{
    AgentFailure, AnswerRefusal, ApiError, AuthFailure, DraftFailure, EngineFailure,
    ExtensionFailure, Failure, Limited, McpFailure, ProjectFailure, ResourceFailure, RunFailure,
    SettingFailure, ThreadFailure,
};
pub use ids::{BlobHash, DeviceId, ItemId, ProjectId, RunId, Seq, ThreadId};
pub use image::{Edge, ImageSize, MAX_MESSAGE_IMAGES};
pub use item::ImageSource;
pub use item::{
    AgentAction, Approval, ApprovalRequest, Decision, ElidedItem, ErrorKind, FileChange, FileOp,
    Item, ItemKind, McpServerIssue, McpServerOrigin, McpServerProblem, MessageDirection,
    ModelSwitch, NamedModel, NoticeKind, Output, Phase, PlanStep, Question, QuestionAnswer,
    QuestionOption, SearchMode, Sender, SenderMachine, Status, StepStatus, ToolKind,
};
pub use memory::{Memory, MemoryKind, MemoryScope, MemorySummary, ReviseMemory};
pub use model::{
    Capability, ChoiceSemantic, ConfigBinding, CustomizationScope, DiscoveryState, FieldSource,
    MODEL_CUSTOMIZATIONS_KEY, ModelAxis, ModelChoice, ModelControl, ModelCustomization,
    ModelCustomizationsError, ModelEvidence, ModelIdentity, ModelSpecification, OptionOrigin,
    ResolutionChange, ResolvedModelConfig, SpeedLevel, ThinkingLevel, curated_model,
    model_customizations, model_customizations_value, token_label, visible_models,
};
pub use raw::{RAW_QUERY, RawPart, is_raw_answer, raw_answer, read_raw_answer};
pub use reassembly::{Reassembly, ReassemblyError};
pub use request::{
    Account, AgentQuestion, AgentState, Answer, BlobRef, CreateProject, CreateThread,
    DatabaseRollback, DirEntry, DirListing, DraftRevision, DraftSnapshot, DraftWriteResult,
    EditTotals, ErrorCode, InspectorAgent, InspectorQuery, InspectorSummary, InspectorTerminal,
    InspectorWorkflow, ItemsPage, ItemsQuery, ModelGroup, OutlineEntry, PairRequest, PairResponse,
    PeerAgent, PeerItemPage, PeerItemRequest, PeerMessage, PeerRead, PeerWatch, PendingItem,
    ProjectRepository, Queued, QueuedChange, QueuedMessage, SendMessage, SettleThread, Skill,
    State, Steer, ThreadCursor, ThreadEdits, ThreadGoal, ThreadGoalState, ThreadQuestionnaire,
    ThreadWindow, ThreadsPage, ThreadsQuery, UpdateThread, UploadedFile, WorkSpan, WriteDraft,
};
pub use request::{PeerProject, PeerProjects};
pub use resource::{RESOURCE_RANGE_BYTES, ResourceRange, ResourceVersion};
pub use rows::{PageRow, RowsPage, RowsView, WorkChain};
pub use search::{SearchCoverage, TextHit, TextSearchPage, TextSearchQuery};
pub use secret::Secret;
pub use settings::{
    CURATED_MODELS_KEY, EditorCall, EditorReply, EngineBehaviour, MEMORIES_KEY, SETTINGS,
    SUBAGENT_LIMIT_KEY, SettingDecl, SettingKind, SettingOwner, SettingSaved, SettingScope,
    SettingValueError, SubagentLimit, Switch, THREAD_RETENTION_DAYS_KEY, ZOOM_KEY, choice_values,
    setting_decl, superseded_setting, switch_decl,
};
pub use source_index::{
    SOURCE_INDEX_PAGE_LEAVES, SOURCE_INDEX_VERSION, SourceIndexFormat, SourceIndexHeader,
    SourceIndexQuery, SourceIndexRange, SourceLeafDescriptor,
};
pub use thread::{
    Continuation, Project, Run, RunAlreadyFinished, RunOutcome, RunState, RunStatus, Thread,
    TokenBucket, Usage,
};
pub use tool_names::canonical_tool_name;
pub use tunnel::{
    BYTES_ENVELOPE_KEY, BodyDecodeError, METHOD_SUBSCRIBE, METHOD_UNSUBSCRIBE, STREAM_EVENT_KEY,
    StreamEvent, StreamStart, TUNNEL_BODY_MAX_BYTES, TUNNEL_PLAINTEXT_BUDGET, TunnelBytes,
    TunnelChunk, TunnelRequest, TunnelResponse, chunk_at, chunk_bytes, chunk_count,
    request_body_bytes,
};
pub use workflow::{WorkflowAgent, WorkflowAgentState, WorkflowPhase, WorkflowProgress};

pub type Timestamp = i64;

#[must_use]
pub fn now() -> Timestamp {
    web_time::SystemTime::now()
        .duration_since(web_time::UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
        })
}

pub const PROTOCOL_VERSION: u32 = 7;

pub const UPDATE_PATH: &str = "/update";

mod collection;
pub use collection::{
    COLLECTION_RANGE_BYTES, COLLECTION_RANGE_ENTRIES, Collection, CollectionQuery, CollectionRange,
    CollectionRef,
};
