use artisan_api::{
    Answer, EngineConfig, EngineId, ItemId, ItemKind, McpServer, RunOutcome, Status, ThreadId,
    Timestamp, Usage,
};
use futures::future::BoxFuture;
use std::path::PathBuf;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

#[derive(Clone, Debug)]
pub struct Turn {
    pub thread_id: ThreadId,
    pub engine: EngineId,
    pub binary: PathBuf,
    pub home: PathBuf,
    pub cwd: PathBuf,
    pub config: EngineConfig,
    pub session_id: Option<String>,
    pub input: UserInput,
    pub launch: Launch,
    pub trace_dir: Option<PathBuf>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UserInput {
    pub id: ItemId,
    pub text: String,
    pub images: Vec<PathBuf>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Launch {
    pub session_title: Option<String>,
    pub subagent_limit: artisan_api::SubagentLimit,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub gateway_mcp: Vec<(String, String)>,
    pub mcp_servers: Vec<McpServer>,
    pub readable: Vec<PathBuf>,
}

impl Launch {
    pub(crate) const fn native_limit(&self) -> u32 {
        match self.subagent_limit {
            Some(count) => count.get(),
            None => u32::MAX,
        }
    }
}

pub(crate) fn delegation_instructions(limit: std::num::NonZeroU32) -> String {
    format!(
        "Use Artisan's spawn_agent tool for all delegation. Run at most {limit} concurrent subagents in this thread. Wait for a slot before starting another. Do not use native subagent tools."
    )
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Input {
    Steer(UserInput),
    InterruptSteer(UserInput),
    Answer { key: String, answer: Answer },
    ClearGoal,
}

#[expect(
    clippy::large_enum_variant,
    reason = "nearly every event is an `Item`; see above"
)]
#[derive(Clone, Debug, PartialEq)]
pub enum EngineEvent {
    Session {
        id: String,
    },
    SessionGone,
    Model {
        id: String,
    },
    Title {
        title: String,
    },
    Item {
        key: String,
        parent: Option<String>,
        status: Status,
        kind: ItemKind,
    },
    Image {
        key: String,
        parent: Option<String>,
        path: PathBuf,
        caption: Option<String>,
    },
    Status {
        key: String,
        status: Status,
    },
    Live {
        target: LiveKind,
        text: String,
        append: bool,
    },
    Usage(Usage),
    Commands(Vec<artisan_api::SlashCommand>),
    McpServers(Vec<artisan_api::McpServerIssue>),
    InputAccepted {
        id: ItemId,
    },
    Superseded {
        key: String,
    },
    Parked {
        live: Vec<String>,
        lodging: Lodging,
    },
}

impl EngineEvent {
    #[must_use]
    pub(crate) fn background_wait(engine: EngineId, waiting: bool) -> Self {
        let name = match engine {
            EngineId::Claude => "Claude",
            EngineId::Codex => "ChatGPT",
            EngineId::OpenCode => "OpenCode",
            EngineId::Antigravity => "Antigravity",
        };
        Self::Live {
            target: LiveKind::Status,
            text: if waiting {
                format!("{name} is waiting on a background job")
            } else {
                String::new()
            },
            append: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LiveKind {
    Text { key: String },
    Reasoning,
    Narration,
    Shell { key: String },
    Progress { key: String },
    Status,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Done,
    Cancelled,
    Refused,
    Failed(Failure),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    pub message: String,
    pub retry: Option<Retry>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Retry {
    Overloaded,
    SignedOut,
    UsageLimit { resets_at: Option<Timestamp> },
}

impl Outcome {
    #[must_use]
    pub const fn done() -> Self {
        Self::Done
    }

    #[must_use]
    pub const fn cancelled() -> Self {
        Self::Cancelled
    }

    #[must_use]
    pub fn failed(message: impl Into<String>) -> Self {
        Self::Failed(Failure {
            message: message.into(),
            retry: None,
        })
    }

    #[must_use]
    pub fn retryable(message: impl Into<String>, retry: Retry) -> Self {
        Self::Failed(Failure {
            message: message.into(),
            retry: Some(retry),
        })
    }

    #[must_use]
    pub const fn run_outcome(&self) -> RunOutcome {
        match self {
            Self::Done => RunOutcome::Done,
            Self::Cancelled => RunOutcome::Cancelled,
            Self::Refused => RunOutcome::Refused,
            Self::Failed(_) => RunOutcome::Failed,
        }
    }

    #[must_use]
    pub fn error(&self) -> Option<&str> {
        self.failure().map(|failure| failure.message.as_str())
    }

    #[must_use]
    pub fn retry(&self) -> Option<Retry> {
        self.failure().and_then(|failure| failure.retry)
    }

    #[must_use]
    pub const fn failure(&self) -> Option<&Failure> {
        match self {
            Self::Failed(failure) => Some(failure),
            Self::Done | Self::Cancelled | Self::Refused => None,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SideQueryError {
    #[error("{engine} has no side queries")]
    Unsupported { engine: EngineId },
    #[error("the side query on {engine} thread {thread} was cancelled")]
    Cancelled { engine: EngineId, thread: ThreadId },
    #[error("Antigravity background request for thread {thread}")]
    Antigravity {
        thread: ThreadId,
        #[source]
        source: Box<crate::antigravity::SummaryError>,
    },
    #[error("Claude side query for thread {thread}")]
    Claude {
        thread: ThreadId,
        #[source]
        source: Box<crate::claude::SideQueryError>,
    },
    #[error("ChatGPT side query for thread {thread}")]
    Codex {
        thread: ThreadId,
        #[source]
        source: Box<crate::codex::SideQueryError>,
    },
    #[error("OpenCode side query for thread {thread}")]
    OpenCode {
        thread: ThreadId,
        #[source]
        source: Box<crate::opencode::SideQueryError>,
    },
}

impl SideQueryError {
    #[must_use]
    pub fn retry(&self) -> Option<Retry> {
        match self {
            Self::Unsupported { .. } | Self::Cancelled { .. } => None,
            Self::Antigravity { source, .. } => source.retry(),
            Self::Claude { source, .. } => {
                if let crate::claude::SideQueryError::Failed { retry, .. } = source.as_ref() {
                    *retry
                } else {
                    None
                }
            }
            Self::Codex { source, .. } => {
                if let crate::codex::SideQueryError::Failed { retry, .. } = source.as_ref() {
                    *retry
                } else {
                    None
                }
            }
            Self::OpenCode { source, .. } => {
                if let crate::opencode::SideQueryError::Failed { retry, .. } = source.as_ref() {
                    *retry
                } else {
                    None
                }
            }
        }
    }

    #[must_use]
    pub fn exceeds_context(&self) -> bool {
        match self {
            Self::Unsupported { .. } | Self::Cancelled { .. } | Self::Antigravity { .. } => false,
            Self::Claude { source, .. } => source.exceeds_context(),
            Self::Codex { source, .. } => source.exceeds_context(),
            Self::OpenCode { source, .. } => source.exceeds_context(),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SetTitleError {
    #[error("name Claude thread {thread}")]
    Claude {
        thread: ThreadId,
        #[source]
        source: Box<crate::claude::SetTitleError>,
    },
    #[error("name ChatGPT thread {thread}")]
    Codex {
        thread: ThreadId,
        #[source]
        source: Box<crate::codex::SetTitleError>,
    },
    #[error("name OpenCode thread {thread}")]
    OpenCode {
        thread: ThreadId,
        #[source]
        source: Box<crate::opencode::SetTitleError>,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum ClearGoalError {
    #[error("{engine} can't clear a goal")]
    Unsupported { engine: EngineId },
    #[error("clear the goal of ChatGPT thread {thread}")]
    Codex {
        thread: ThreadId,
        #[source]
        source: Box<crate::codex::ClearGoalError>,
    },
    #[error("clear the goal of OpenCode thread {thread}")]
    OpenCode {
        thread: ThreadId,
        #[source]
        source: Box<crate::opencode::ClearGoalError>,
    },
}

#[derive(Debug)]
pub struct RunIo {
    pub inbox: mpsc::Receiver<Input>,
    pub events: mpsc::Sender<EngineEvent>,
    pub cancel: CancellationToken,
    pub residency: Residency,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Lodging(u64);

impl Lodging {
    pub(crate) fn next() -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        Self(NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResidentNews {
    Woke {
        engine: EngineId,
        thread: ThreadId,
        lodging: Lodging,
    },
    Closed {
        thread: ThreadId,
        lodging: Lodging,
        carried: Vec<String>,
        settled: Vec<(String, Status)>,
    },
}

#[derive(Clone, Debug)]
pub struct Residency {
    news: mpsc::UnboundedSender<ResidentNews>,
    residents: TaskTracker,
    closing: CancellationToken,
}

impl Residency {
    #[must_use]
    pub fn channel() -> (Self, mpsc::UnboundedReceiver<ResidentNews>) {
        let (news, receiver) = mpsc::unbounded_channel();
        let residency = Self {
            news,
            residents: TaskTracker::new(),
            closing: CancellationToken::new(),
        };
        (residency, receiver)
    }

    pub(crate) fn tell(&self, news: ResidentNews) {
        if let Err(unheard) = self.news.send(news) {
            tracing::warn!(news = ?unheard.0, "nobody hears the parked session any more");
        }
    }

    pub(crate) fn lodge(&self, resident: impl Future<Output = ()> + Send + 'static) {
        self.residents.spawn(resident);
    }

    pub(crate) fn closing(&self) -> &CancellationToken {
        &self.closing
    }

    pub fn close(&self) {
        self.closing.cancel();
        self.residents.close();
    }

    pub async fn closed(&self) {
        self.residents.wait().await;
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SideReply {
    pub text: String,
    pub usage: SideUsage,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SideUsage {
    pub cost: Option<artisan_api::daemon::board::Usd>,
    pub input: u64,
    pub cached_input: u64,
    pub output: u64,
}

pub(crate) async fn emit_all(io: &RunIo, events: Vec<EngineEvent>) {
    for event in events {
        io.emit(event).await;
    }
}

impl RunIo {
    pub async fn emit(&self, event: EngineEvent) {
        let _run_ended = self.events.send(event).await;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GoalClear {
    Protocol,
    SlashCommand,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReasoningControl {
    Effort,
    Variant,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Capabilities {
    pub goal_clear: GoalClear,
    pub early_title_on_session: bool,
    pub side_queries: bool,
    pub reports_mcp_servers: bool,
    pub reasoning: ReasoningControl,
}

pub trait Harness: Send + Sync {
    fn run(&self, turn: Turn, io: RunIo) -> BoxFuture<'static, Outcome>;

    fn resume(&self, turn: Turn, io: RunIo) -> BoxFuture<'static, Outcome> {
        let engine = turn.engine;
        drop((turn, io));
        Box::pin(async move { Outcome::failed(format!("{engine} never parks a session")) })
    }

    fn release(&self, _thread: &ThreadId, _lodging: Lodging) {}

    fn lodges(&self, _thread: &ThreadId, _lodging: Lodging) -> bool {
        false
    }

    fn set_title(
        &self,
        turn: Turn,
        title: String,
    ) -> BoxFuture<'static, Result<(), SetTitleError>> {
        drop((turn, title));
        Box::pin(async { Ok(()) })
    }

    fn maintenance(
        &self,
        turn: Turn,
        cancel: CancellationToken,
    ) -> BoxFuture<'static, Result<SideReply, SideQueryError>> {
        self.side_query(turn, cancel)
    }

    fn side_query(
        &self,
        turn: Turn,
        cancel: CancellationToken,
    ) -> BoxFuture<'static, Result<SideReply, SideQueryError>> {
        drop(cancel);
        let engine = turn.engine;
        Box::pin(async move { Err(SideQueryError::Unsupported { engine }) })
    }

    fn compact(
        &self,
        turn: Turn,
        cancel: CancellationToken,
    ) -> BoxFuture<'static, Result<SideReply, SideQueryError>> {
        self.side_query(turn, cancel)
    }

    fn clear_goal(&self, turn: Turn) -> BoxFuture<'static, Result<(), ClearGoalError>> {
        let engine = turn.engine;
        Box::pin(async move { Err(ClearGoalError::Unsupported { engine }) })
    }
}
