mod questions;

use crate::error::{self, ErrorClass, Refused};
use crate::{CancelError, Hub, InputError, SendError};
pub use artisan_api::AgentState;
use artisan_api::{
    AgentQuestion, BlobHash, CreateThread, EngineConfig, EngineId, InstallState, Item, ItemId,
    ItemKind, PeerAgent, PeerWatch, RunStatus, SendMessage, SenderMachine, SignInState, Status,
    Thread, ThreadId,
};
use forge_store::NewItem;
pub use forge_store::WatchedAgent;
pub use questions::{AnswerAgentError, GivenAnswer, chosen_answers, describe_question};
use serde::{Deserialize, Serialize};
use std::time::Duration;

const MAX_AGENT_DEPTH: usize = 3;
const LONGEST_WAIT: Duration = Duration::from_mins(9);
const LONGEST_PEER_WATCH: Duration = Duration::from_secs(20);

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpawnAgent {
    pub task: String,
    pub prompt: String,
    pub harness: Option<EngineId>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub speed: Option<String>,
    pub variant: Option<String>,
    pub context_window: Option<u64>,
    pub options: Option<serde_json::Map<String, serde_json::Value>>,
    #[serde(default)]
    pub background: bool,
    #[serde(default)]
    pub images: Vec<BlobHash>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ThreadMessage {
    pub text: String,
    pub images: Vec<BlobHash>,
    pub steer: artisan_api::Steer,
}

impl ThreadMessage {
    #[must_use]
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ..Self::default()
        }
    }

    fn is_empty(&self) -> bool {
        self.text.trim().is_empty() && self.images.is_empty()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ConfigChange {
    pub harness: Option<EngineId>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub speed: Option<String>,
    pub variant: Option<String>,
    pub context_window: Option<u64>,
    pub options: Option<serde_json::Map<String, serde_json::Value>>,
}

impl ConfigChange {
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.harness.is_none()
            && self.model.is_none()
            && self.effort.is_none()
            && self.speed.is_none()
            && self.variant.is_none()
            && self.context_window.is_none()
            && self.options.is_none()
    }
}

struct AgentHarness {
    engine: EngineId,
    install: InstallState,
    listing: forge_engines::CachedListing,
    sign_in: SignInState,
}

impl AgentHarness {
    fn load(engines: &forge_engines::Engines, engine: EngineId) -> Self {
        Self {
            engine,
            install: engines.install_state(engine),
            listing: engines.cached_listing(engine),
            sign_in: engines.sign_in_state(engine),
        }
    }
}

fn reconfigure(
    current: &EngineConfig,
    change: ConfigChange,
    status: &AgentHarness,
) -> Result<(EngineConfig, Vec<String>), Refused> {
    resolve(
        current,
        &SpawnAgent {
            harness: change.harness,
            model: change.model,
            effort: change.effort,
            speed: change.speed,
            variant: change.variant,
            context_window: change.context_window,
            options: change.options,
            ..SpawnAgent::default()
        },
        status,
    )
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentInfo {
    pub agent: ItemId,
    pub thread: ThreadId,
    pub task: String,
    pub harness: EngineId,
    pub model: Option<String>,
    pub effort: Option<String>,
    #[serde(default)]
    pub variant: Option<String>,
    pub state: AgentState,
    pub result: Option<String>,
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub questions: Vec<AgentQuestion>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<SenderMachine>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AgentChild {
    Here(ThreadId),
    There {
        machine: SenderMachine,
        thread: ThreadId,
    },
}

enum ReportSource {
    Local(artisan_api::Seq),
    Remote,
    Unavailable,
}

enum RemoteProgress {
    Stored(Option<String>),
    Incoming(PeerAgent),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteAgent {
    pub machine: SenderMachine,
    pub thread: ThreadId,
    pub task: String,
    pub prompt: String,
    pub config: EngineConfig,
    pub background: bool,
}

#[expect(
    clippy::too_many_lines,
    reason = "variant/context/options fallbacks in one resolve"
)]
fn resolve(
    parent: &EngineConfig,
    request: &SpawnAgent,
    status: &AgentHarness,
) -> Result<(EngineConfig, Vec<String>), Refused> {
    let engine = status.engine;
    let name = engine.display_name();
    if matches!(status.install, InstallState::Absent) {
        return Err(Refused(format!(
            "{name} isn't installed. Install it in Settings → Engines, or spawn the agent on another harness."
        )));
    }
    if matches!(
        status.sign_in,
        SignInState::SignedOut | SignInState::LoggingIn { .. }
    ) {
        return Err(Refused(format!(
            "{name} isn't signed in. Ask the user to sign in to {name} in Settings → Engines, or spawn the agent on another harness."
        )));
    }
    let mut warnings = Vec::new();
    let same = engine == parent.engine;
    let known = |id: &str| status.listing.models.iter().find(|model| model.id == id);
    let fallback = || {
        status
            .listing
            .default
            .as_deref()
            .and_then(known)
            .or_else(|| status.listing.models.first())
    };
    let mut config = EngineConfig::new(engine);
    let model = match request.model.as_deref() {
        Some(id) if status.listing.models.is_empty() || known(id).is_some() => Some(id.to_owned()),
        Some(id) => {
            let chosen = fallback().map(|model| model.id.clone());
            warnings.push(format!(
                "{name} has no model {id}; using {}.",
                chosen.as_deref().unwrap_or("its default")
            ));
            chosen
        }
        None if same => parent.model.clone(),
        None => {
            let chosen = fallback().map(|model| model.id.clone());
            warnings.push(format!(
                "No model given for {name}; using {} (its default).",
                chosen.as_deref().unwrap_or("whatever it defaults to")
            ));
            chosen
        }
    };
    let catalog = model.as_deref().and_then(known);
    config.model = model;
    let effort = match forge_engines::capabilities(engine).reasoning {
        forge_engines::ReasoningControl::Variant => {
            if request.effort.is_some() {
                warnings.push(format!(
                    "{name} uses variant for reasoning; effort was ignored. Set variant instead."
                ));
            }
            None
        }
        forge_engines::ReasoningControl::Effort => {
            request.effort.clone().or_else(|| parent.effort.clone())
        }
    };
    config.effort = match (effort, catalog) {
        (Some(effort), Some(model))
            if !model.efforts.is_empty() && !model.efforts.contains(&effort) =>
        {
            let fallback = model.default_effort.clone();
            warnings.push(format!(
                "{} has no effort {effort}; using {}.",
                model.id,
                fallback.as_deref().unwrap_or("its default")
            ));
            fallback
        }
        (effort, _) => effort,
    };
    let speed = request
        .speed
        .clone()
        .or_else(|| same.then(|| parent.speed.clone()).flatten());
    config.speed = match (speed, catalog) {
        (Some(speed), Some(model)) if !model.speeds.iter().any(|tier| tier.id == speed) => {
            warnings.push(format!(
                "{} has no speed {speed}; using its default.",
                model.id
            ));
            None
        }
        (speed, _) => speed,
    };
    if same && config.model == parent.model {
        config.variant.clone_from(&parent.variant);
        config.options.clone_from(&parent.options);
    }
    if let Some(options) = &request.options {
        config.options.extend(options.clone());
    }
    if let Some(tokens) = request.context_window {
        config
            .options
            .insert("context_window".into(), tokens.into());
    }
    if config
        .options
        .get("context_window")
        .is_some_and(serde_json::Value::is_null)
    {
        config.options.remove("context_window");
    }
    if let Some(variant) = &request.variant {
        config.variant = Some(variant.clone());
    }
    if let Some(model) = catalog {
        let variant = model.variant_for(config.variant.as_deref());
        if config.variant.is_some() && config.variant != variant {
            warnings.push(format!(
                "{} has no variant {}; using {}.",
                model.id,
                config.variant.as_deref().unwrap_or_default(),
                variant.as_deref().unwrap_or("its default")
            ));
        }
        config.variant = variant;
        let context = config.options.get("context_window").cloned();
        model.normalize_context_window(&mut config);
        if let Some(context) = context.filter(|_| !config.options.contains_key("context_window")) {
            warnings.push(format!(
                "{} has no context window override {context}; using its standard window.",
                model.id
            ));
        }
    }
    Ok((config, warnings))
}

fn sender(thread: &Thread) -> artisan_api::Sender {
    artisan_api::Sender {
        thread: thread.id.clone(),
        engine: thread.config.engine,
        title: thread.title.clone(),
        machine: None,
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SpawnAgentError {
    #[error(transparent)]
    Route(#[from] crate::daemon::RouteError),
    #[error("start an agent for thread {parent}")]
    Refused {
        parent: ThreadId,
        #[source]
        refused: Refused,
    },
    #[error("thread {parent} does not exist")]
    ParentNotFound { parent: ThreadId },
    #[error(transparent)]
    ReadThread(#[from] forge_store::ReadThreadError),
    #[error(transparent)]
    LatestRun(#[from] forge_store::LatestRunError),
    #[error(transparent)]
    Store(#[from] forge_store::SpawnAgentError),
    #[error("check capacity for a remote agent of thread {parent}")]
    Capacity {
        parent: ThreadId,
        #[source]
        source: Box<forge_store::SpawnFailure>,
    },
}

impl SpawnAgentError {
    #[must_use]
    pub const fn class(&self) -> ErrorClass {
        match self {
            Self::Refused { .. } | Self::Route(_) => ErrorClass::Conflict,
            Self::ParentNotFound { .. } => ErrorClass::NotFound,
            Self::Store(store) => error::spawn(&store.cause),
            Self::Capacity { source, .. } => error::spawn(source),
            Self::ReadThread(_) | Self::LatestRun(_) => ErrorClass::Internal,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum StartThreadError {
    #[error("start a thread for thread {caller}")]
    Refused {
        caller: ThreadId,
        #[source]
        refused: Refused,
    },
    #[error("thread {caller} does not exist")]
    CallerNotFound { caller: ThreadId },
    #[error(transparent)]
    ReadThread(#[from] forge_store::ReadThreadError),
    #[error(transparent)]
    ReadProject(#[from] forge_store::ReadProjectError),
    #[error(transparent)]
    Create(#[from] forge_store::CreateThreadError),
    #[error("send the first message of thread {thread}")]
    Send {
        thread: ThreadId,
        #[source]
        source: Box<SendError>,
    },
}

impl StartThreadError {
    #[must_use]
    pub const fn class(&self) -> ErrorClass {
        match self {
            Self::Refused { .. } => ErrorClass::Conflict,
            Self::CallerNotFound { .. } => ErrorClass::NotFound,
            Self::Create(create) => error::create_thread(create),
            Self::Send { source, .. } => source.class(),
            Self::ReadThread(_) | Self::ReadProject(_) => ErrorClass::Internal,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SendAsAgentError {
    #[error("thread {caller} does not exist")]
    CallerNotFound { caller: ThreadId },
    #[error("thread {caller} cannot message thread {thread}")]
    NoThread {
        caller: ThreadId,
        thread: ThreadId,
        #[source]
        refused: Refused,
    },
    #[error(transparent)]
    ReadThread(#[from] forge_store::ReadThreadPairError),
    #[error(transparent)]
    Send(Box<SendError>),
}

impl SendAsAgentError {
    #[must_use]
    fn class(&self) -> ErrorClass {
        match self {
            Self::NoThread { .. } => ErrorClass::Conflict,
            Self::CallerNotFound { .. } => ErrorClass::NotFound,
            Self::Send(send) => send.class(),
            Self::ReadThread(_) => ErrorClass::Internal,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SendFromPeerError {
    #[error("a message for thread {thread} from thread {sender} names no sending machine")]
    NoMachine { thread: ThreadId, sender: ThreadId },
    #[error("machine {machine} messaged thread {thread}, which does not exist")]
    NoThread { thread: ThreadId, machine: String },
    #[error(transparent)]
    ReadThread(#[from] forge_store::ReadThreadError),
    #[error("deliver machine {machine}'s message to thread {thread}")]
    Send {
        thread: ThreadId,
        machine: String,
        #[source]
        source: Box<SendError>,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum AgentLookupError {
    #[error("find agent {agent} of thread {caller}")]
    Refused {
        caller: ThreadId,
        agent: String,
        #[source]
        refused: Refused,
    },
    #[error(
        "agent {agent} of thread {caller} runs on machine {machine}, which this Forge reaches only through the relay"
    )]
    OnAnotherMachine {
        caller: ThreadId,
        agent: ItemId,
        machine: String,
    },
    #[error(transparent)]
    Agent(#[from] forge_store::LookupAgentItemError),
    #[error(transparent)]
    ReadThread(#[from] forge_store::ReadThreadError),
    #[error(transparent)]
    Lookup(#[from] forge_store::LookupAgentItemsError),
    #[error("check whether task {task} is still active for {caller}")]
    State {
        caller: ThreadId,
        task: ItemId,
        #[source]
        source: Box<AgentViewError>,
    },
}

impl AgentLookupError {
    #[must_use]
    const fn class(&self) -> ErrorClass {
        match self {
            Self::Refused { .. } | Self::OnAnotherMachine { .. } => ErrorClass::Conflict,
            Self::Agent(_) | Self::ReadThread(_) | Self::Lookup(_) | Self::State { .. } => {
                ErrorClass::Internal
            }
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum AgentViewError {
    #[error(transparent)]
    AwaitsUser(#[from] forge_store::AwaitsUserError),
    #[error(transparent)]
    Activity(#[from] forge_store::ChildActivityError),
    #[error(transparent)]
    ChildResult(#[from] forge_store::ChildResultError),
    #[error(transparent)]
    Requests(#[from] forge_store::ChildRequestsError),
    #[error(transparent)]
    LastReply(#[from] forge_store::LastReplyError),
    #[error(transparent)]
    Context(#[from] forge_store::ChildContextError),
    #[error(transparent)]
    Snapshot(#[from] forge_store::AgentSnapshotError),
    #[error(transparent)]
    Reopen(#[from] forge_store::ReopenAgentError),
    #[error(transparent)]
    Save(#[from] forge_store::UpsertItemError),
    #[error("read the stored task description of agent {agent}")]
    Description {
        agent: ItemId,
        #[source]
        source: forge_store::ResolveTextError,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum AgentQueryError {
    #[error("name at least one agent of thread {caller} to wait for")]
    NothingNamed { caller: ThreadId },
    #[error(transparent)]
    Lookup(#[from] AgentLookupError),
    #[error(transparent)]
    View(#[from] AgentViewError),
    #[error(transparent)]
    Agents(#[from] forge_store::AgentThreadsError),
    #[error(transparent)]
    RemoteAgents(#[from] forge_store::RemoteAgentsError),
    #[error(transparent)]
    ReadItem(#[from] forge_store::ReadItemError),
    #[error(transparent)]
    Snapshot(#[from] forge_store::AgentSnapshotError),
}

impl AgentQueryError {
    #[must_use]
    pub const fn class(&self) -> ErrorClass {
        match self {
            Self::NothingNamed { .. } => ErrorClass::BadRequest,
            Self::Lookup(lookup) => lookup.class(),
            Self::View(_)
            | Self::Agents(_)
            | Self::RemoteAgents(_)
            | Self::ReadItem(_)
            | Self::Snapshot(_) => ErrorClass::Internal,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum MessageAgentError {
    #[error("the message to agent {agent} of thread {caller} is empty")]
    Empty { caller: ThreadId, agent: String },
    #[error(transparent)]
    Lookup(#[from] AgentLookupError),
    #[error(transparent)]
    Send(Box<SendAsAgentError>),
    #[error(transparent)]
    View(#[from] AgentViewError),
}

impl MessageAgentError {
    #[must_use]
    pub fn class(&self) -> ErrorClass {
        match self {
            Self::Empty { .. } => ErrorClass::BadRequest,
            Self::Lookup(lookup) => lookup.class(),
            Self::Send(send) => send.class(),
            Self::View(_) => ErrorClass::Internal,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum MessageThreadError {
    #[error("the message from thread {caller} to thread {thread} is empty")]
    Empty { caller: ThreadId, thread: ThreadId },
    #[error("thread {caller} cannot message thread {thread}")]
    Refused {
        caller: ThreadId,
        thread: ThreadId,
        #[source]
        refused: Refused,
    },
    #[error(transparent)]
    ReadThread(#[from] forge_store::ReadThreadError),
    #[error(transparent)]
    Send(Box<SendAsAgentError>),
}

impl MessageThreadError {
    #[must_use]
    pub fn class(&self) -> ErrorClass {
        match self {
            Self::Empty { .. } => ErrorClass::BadRequest,
            Self::Refused { .. } => ErrorClass::Conflict,
            Self::Send(send) => send.class(),
            Self::ReadThread(_) => ErrorClass::Internal,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ReconfigureThreadError {
    #[error("thread {caller} cannot change the settings of thread {thread}")]
    Refused {
        caller: ThreadId,
        thread: ThreadId,
        #[source]
        refused: Refused,
    },
    #[error("There is no thread {thread}.")]
    TargetNotFound { caller: ThreadId, thread: ThreadId },
    #[error("thread {thread} disappeared while its settings changed")]
    Vanished { thread: ThreadId },
    #[error(transparent)]
    ReadThread(#[from] forge_store::ReadThreadError),
    #[error("save the settings of thread {thread}")]
    Update {
        thread: ThreadId,
        #[source]
        source: Box<crate::UpdateError>,
    },
}

impl ReconfigureThreadError {
    #[must_use]
    pub const fn class(&self) -> ErrorClass {
        match self {
            Self::Refused { .. } => ErrorClass::Conflict,
            Self::TargetNotFound { .. } | Self::Vanished { .. } => ErrorClass::NotFound,
            Self::Update { source, .. } => source.class(),
            Self::ReadThread(_) => ErrorClass::Internal,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum CancelAgentError {
    #[error(transparent)]
    Lookup(#[from] AgentLookupError),
    #[error(transparent)]
    Cancel(Box<CancelError>),
    #[error(transparent)]
    View(#[from] AgentViewError),
}

impl CancelAgentError {
    #[must_use]
    pub const fn class(&self) -> ErrorClass {
        match self {
            Self::Lookup(lookup) => lookup.class(),
            Self::Cancel(cancel) => cancel.class(),
            Self::View(_) => ErrorClass::Internal,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum TrackRemoteAgentError {
    #[error("thread {parent} does not exist")]
    ParentNotFound { parent: ThreadId },
    #[error(transparent)]
    Parent(#[from] forge_store::ReadThreadWithRunError),
    #[error(transparent)]
    Save(#[from] forge_store::UpsertItemError),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct RemoteObservation(u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemoteMove {
    Applied,
    Superseded,
}

#[derive(Debug, thiserror::Error)]
pub enum RemoteAgentMovedError {
    #[error("agent {agent} does not exist")]
    Vanished { agent: ItemId },
    #[error(transparent)]
    ReadItem(#[from] forge_store::ReadItemError),
    #[error(transparent)]
    Settle(#[from] SettleAgentError),
}

#[derive(Debug, thiserror::Error)]
pub enum WatchThreadError {
    #[error("thread {thread} does not exist")]
    NoThread { thread: ThreadId },
    #[error(transparent)]
    Context(#[from] forge_store::ChildContextError),
    #[error(transparent)]
    View(#[from] AgentViewError),
}

#[derive(Debug, thiserror::Error)]
pub enum SettleAgentError {
    #[error(transparent)]
    ReadAgent(#[from] forge_store::SettlingAgentError),
    #[error(transparent)]
    LatestRun(#[from] forge_store::LatestRunError),
    #[error(transparent)]
    View(#[from] AgentViewError),
    #[error(transparent)]
    Reopen(#[from] forge_store::ReopenAgentError),
    #[error(transparent)]
    Save(#[from] forge_store::UpsertItemError),
    #[error(transparent)]
    Report(#[from] forge_store::SettleAgentError),
    #[error(transparent)]
    Ask(#[from] forge_store::AskParentError),
    #[error(transparent)]
    Close(#[from] forge_store::CloseQuestionsError),
    #[error(transparent)]
    Repair(#[from] forge_store::daemon::RepairReportError),
    #[error(transparent)]
    Evidence(#[from] crate::daemon::RepairEvidenceError),
    #[error("hand agent {agent}'s report to the live run of thread {parent}")]
    Deliver {
        agent: ItemId,
        parent: ThreadId,
        #[source]
        source: Box<InputError>,
    },
}

struct ChildView {
    state: AgentState,
    error: Option<String>,
    questions: Vec<AgentQuestion>,
}

struct Assignment {
    project_id: artisan_api::ProjectId,
    agent: ItemId,
    run_id: Option<artisan_api::RunId>,
    config: EngineConfig,
    warnings: Vec<String>,
}

enum Destination {
    Local,
    Peer,
    Project(artisan_api::ProjectId),
    Incident(ItemId),
}

impl Hub {
    pub async fn reserve_remote_spawn(
        &self,
        parent: &ThreadId,
    ) -> Result<tokio::sync::OwnedRwLockWriteGuard<()>, SpawnAgentError> {
        let reservation = self.inner.agents.spawns(parent).write_owned().await;
        self.store()
            .check_agent_capacity(parent)
            .await
            .map_err(|source| SpawnAgentError::Capacity {
                parent: parent.clone(),
                source: Box::new(source),
            })?;
        Ok(reservation)
    }

    pub async fn spawn_agent(
        &self,
        parent: &ThreadId,
        request: SpawnAgent,
    ) -> Result<AgentInfo, SpawnAgentError> {
        self.spawn_at(parent, request, Destination::Local).await
    }

    pub async fn daemon_task(
        &self,
        parent: &ThreadId,
        project: artisan_api::ProjectId,
        request: SpawnAgent,
    ) -> Result<AgentInfo, SpawnAgentError> {
        self.spawn_at(parent, request, Destination::Project(project))
            .await
    }

    pub(crate) async fn start_for_peer(
        &self,
        parent: &ThreadId,
        request: SpawnAgent,
    ) -> Result<AgentInfo, SpawnAgentError> {
        self.spawn_at(parent, request, Destination::Peer).await
    }

    pub(crate) async fn repair(
        &self,
        parent: &ThreadId,
        incident: ItemId,
        request: SpawnAgent,
    ) -> Result<AgentInfo, SpawnAgentError> {
        self.spawn_at(parent, request, Destination::Incident(incident))
            .await
    }

    async fn assign(
        &self,
        thread: &Thread,
        request: &SpawnAgent,
        destination: Destination,
    ) -> Result<Assignment, SpawnAgentError> {
        let parent = &thread.id;
        let refused = |refused| SpawnAgentError::Refused {
            parent: parent.clone(),
            refused,
        };
        if thread
            .parent_thread_id
            .as_ref()
            .is_some_and(ThreadId::is_daemon)
        {
            return Err(refused(Refused(
                "Report the work to the assistant before delegating further.".into(),
            )));
        }
        let automatic = matches!(destination, Destination::Incident(_));
        let peer = matches!(destination, Destination::Peer);
        let (project_id, agent) = match destination {
            Destination::Local => (thread.project_id.clone(), ItemId::new()),
            Destination::Peer if thread.is_daemon() && !thread.project_id.is_scratch() => {
                (thread.project_id.clone(), ItemId::new())
            }
            Destination::Project(project)
                if thread.is_daemon()
                    && (thread.project_id.is_scratch() || project == thread.project_id) =>
            {
                (project, ItemId::new())
            }
            Destination::Incident(id) if thread.is_daemon() => (thread.project_id.clone(), id),
            Destination::Peer | Destination::Project(_) | Destination::Incident(_) => {
                return Err(refused(Refused(
                    "That project is outside this conversation.".into(),
                )));
            }
        };
        let (config, warnings) = if thread.is_daemon() {
            let route = self
                .preview_route(&project_id, artisan_api::daemon::Role::Drone, automatic)
                .await?;
            (route.config, Vec::new())
        } else {
            let engine = request.harness.unwrap_or(thread.config.engine);
            resolve(
                &thread.config,
                request,
                &AgentHarness::load(self.engines(), engine),
            )
            .map_err(refused)?
        };
        let run_id = if automatic || peer {
            None
        } else {
            self.running_run(parent).await?
        };
        Ok(Assignment {
            project_id,
            agent,
            run_id,
            config,
            warnings,
        })
    }

    async fn spawn_at(
        &self,
        parent: &ThreadId,
        request: SpawnAgent,
        destination: Destination,
    ) -> Result<AgentInfo, SpawnAgentError> {
        let refused = |refused| SpawnAgentError::Refused {
            parent: parent.clone(),
            refused,
        };
        let store = self.store();
        let task = request.task.trim().to_owned();
        if task.is_empty() || request.prompt.trim().is_empty() {
            return Err(refused(Refused(
                "An agent needs a task and a prompt.".to_owned(),
            )));
        }
        let (thread, depth) = store
            .thread_with_agent_depth(parent, MAX_AGENT_DEPTH)
            .await?
            .ok_or_else(|| SpawnAgentError::ParentNotFound {
                parent: parent.clone(),
            })?;
        if depth >= MAX_AGENT_DEPTH {
            return Err(refused(Refused(format!(
                "Agents can start agents only {MAX_AGENT_DEPTH} deep; do this work here instead."
            ))));
        }
        let peer = matches!(destination, Destination::Peer);
        let Assignment {
            project_id,
            agent,
            run_id,
            config,
            warnings,
        } = self.assign(&thread, &request, destination).await?;
        let engine = config.engine;
        let child = ThreadId::new();
        let _local = self.inner.agents.spawns(parent).read_owned().await;
        store
            .spawn_agent(
                NewItem {
                    id: agent.clone(),
                    thread_id: parent.clone(),
                    run_id,
                    parent_id: None,
                    native_id: None,
                    status: Status::Running,
                    kind: ItemKind::Agent {
                        name: Some(engine.display_name().to_owned()),
                        description: task.clone().into(),
                        prompt: Some(request.prompt.clone().into()),
                        agent_id: None,
                        context_used: None,
                        model: config.model.clone(),
                        background: !peer && (thread.is_daemon() || request.background),
                        result: None,
                        label: None,
                        engine: Some(engine),
                        thread: Some(child.clone()),
                        machine: None,
                    },
                },
                CreateThread {
                    id: child.clone(),
                    project_id,
                    config: config.clone(),
                    title: Some(task.clone()),
                    parent_thread_id: Some(parent.clone()),
                    spawned_by: Some(agent.clone()),
                },
                SendMessage {
                    id: ItemId::new(),
                    text: request.prompt,
                    images: request.images,
                    config: None,
                    draft: None,
                    steer: artisan_api::Steer::Queue,
                },
                forge_store::Acceptance {
                    title: None,
                    remember_config: false,
                    from_agent: None,
                    sender: Some(sender(&thread)),
                },
            )
            .await?;
        self.resume_pending();
        self.agent_moved(&agent, Some(&child));
        Ok(AgentInfo {
            agent,
            thread: child,
            task,
            harness: engine,
            model: config.model,
            effort: config.effort,
            variant: config.variant,
            state: AgentState::Working,
            result: None,
            error: None,
            warnings,
            questions: Vec::new(),
            machine: None,
        })
    }

    pub async fn start_thread(
        &self,
        caller: &ThreadId,
        project: Option<artisan_api::ProjectId>,
        request: SpawnAgent,
    ) -> Result<(Thread, Vec<String>), StartThreadError> {
        let refused = |refused| StartThreadError::Refused {
            caller: caller.clone(),
            refused,
        };
        let store = self.store();
        let from = store
            .thread(caller)
            .await?
            .ok_or_else(|| StartThreadError::CallerNotFound {
                caller: caller.clone(),
            })?;
        let project = project.unwrap_or_else(|| from.project_id.clone());
        if store.project(&project).await?.is_none() {
            return Err(refused(Refused(format!("There is no project {project}."))));
        }
        let engine = request.harness.unwrap_or(from.config.engine);
        let (config, warnings) = resolve(
            &from.config,
            &request,
            &AgentHarness::load(self.engines(), engine),
        )
        .map_err(refused)?;
        let title = Some(request.task.trim().to_owned()).filter(|title| !title.is_empty());
        let thread = store
            .create_thread(CreateThread {
                id: ThreadId::new(),
                project_id: project,
                config,
                title: title.clone(),
                parent_thread_id: None,
                spawned_by: None,
            })
            .await?;
        if !request.prompt.trim().is_empty() || !request.images.is_empty() {
            let first_line = request.prompt.lines().next().unwrap_or_default().trim();
            self.accept_message(
                &thread.id,
                SendMessage {
                    id: ItemId::new(),
                    text: request.prompt.clone(),
                    images: request.images.clone(),
                    config: None,
                    draft: None,
                    steer: artisan_api::Steer::Queue,
                },
                forge_store::Acceptance {
                    title: title
                        .or_else(|| Some(first_line.chars().take(80).collect()))
                        .filter(|title: &String| !title.is_empty()),
                    remember_config: false,
                    from_agent: None,
                    sender: Some(sender(&from)),
                },
            )
            .await
            .map_err(|source| StartThreadError::Send {
                thread: thread.id.clone(),
                source: Box::new(source),
            })?;
        }
        Ok((thread, warnings))
    }

    pub(crate) async fn send_as_agent(
        &self,
        caller: &ThreadId,
        thread: &ThreadId,
        message: ThreadMessage,
    ) -> Result<Item, SendAsAgentError> {
        let store = self.store();
        let (from, target) = store.thread_pair(caller, thread).await?.ok_or_else(|| {
            SendAsAgentError::CallerNotFound {
                caller: caller.clone(),
            }
        })?;
        target.ok_or_else(|| SendAsAgentError::NoThread {
            caller: caller.clone(),
            thread: thread.clone(),
            refused: Refused(format!("There is no thread {thread}.")),
        })?;
        self.accept_message(
            thread,
            SendMessage {
                id: ItemId::new(),
                text: message.text,
                images: message.images,
                config: None,
                draft: None,
                steer: message.steer,
            },
            forge_store::Acceptance {
                title: None,
                remember_config: false,
                from_agent: None,
                sender: Some(sender(&from)),
            },
        )
        .await
        .map_err(|error| SendAsAgentError::Send(Box::new(error)))
    }

    pub async fn send_from_peer(
        &self,
        thread: &ThreadId,
        message: artisan_api::PeerMessage,
    ) -> Result<Item, SendFromPeerError> {
        let Some(machine) = message.sender.machine.clone() else {
            return Err(SendFromPeerError::NoMachine {
                thread: thread.clone(),
                sender: message.sender.thread,
            });
        };
        self.store()
            .thread(thread)
            .await?
            .ok_or_else(|| SendFromPeerError::NoThread {
                thread: thread.clone(),
                machine: machine.id.clone(),
            })?;
        self.accept_message(
            thread,
            SendMessage {
                id: message.id,
                text: message.text,
                images: Vec::new(),
                config: None,
                draft: None,
                steer: artisan_api::Steer::Queue,
            },
            forge_store::Acceptance {
                title: None,
                remember_config: false,
                from_agent: None,
                sender: Some(message.sender),
            },
        )
        .await
        .map_err(|error| SendFromPeerError::Send {
            thread: thread.clone(),
            machine: machine.id,
            source: Box::new(error),
        })
    }

    async fn agent_item(
        &self,
        caller: &ThreadId,
        id: &str,
    ) -> Result<(Item, AgentChild), AgentLookupError> {
        let item = self.store().lookup_agent_item(id).await?;
        self.authorized_agent(caller, id, item).await
    }

    async fn authorized_agent(
        &self,
        caller: &ThreadId,
        id: &str,
        item: Option<Item>,
    ) -> Result<(Item, AgentChild), AgentLookupError> {
        if caller.is_daemon()
            && let Some(task) = &item
            && &task.thread_id != caller
            && task.thread_id == artisan_api::ProjectId::scratch().conversation()
            && !task.status.is_terminal()
            && let Some(child) = local_child_thread(&task.kind)
            && let Some(worker) = self.store().thread(child).await?
            && worker.delegated_to(caller)
            && worker.spawned_by.as_ref() == Some(&task.id)
            && !self
                .child_state(child)
                .await
                .map_err(|source| AgentLookupError::State {
                    caller: caller.clone(),
                    task: task.id.clone(),
                    source: Box::new(source),
                })?
                .0
                .is_settled()
        {
            return validate_agent_item(&task.thread_id.clone(), id, item);
        }
        validate_agent_item(caller, id, item)
    }

    pub async fn agent_child(
        &self,
        caller: &ThreadId,
        id: &str,
    ) -> Result<(ItemId, AgentChild), AgentLookupError> {
        let (item, child) = self.agent_item(caller, id).await?;
        Ok((item.id, child))
    }

    async fn child_state(
        &self,
        child: &ThreadId,
    ) -> Result<(AgentState, Option<String>), AgentViewError> {
        let awaits_user = self.store().awaits_user(child).await?;
        self.checked_child_state(child, awaits_user).await
    }

    fn observed_child_state(&self, child: &ThreadId, awaits_user: bool) -> Option<AgentState> {
        if awaits_user {
            Some(AgentState::WaitingForUser)
        } else {
            self.is_live(child).then_some(AgentState::Working)
        }
    }

    async fn checked_child_state(
        &self,
        child: &ThreadId,
        awaits_user: bool,
    ) -> Result<(AgentState, Option<String>), AgentViewError> {
        if let Some(state) = self.observed_child_state(child, awaits_user) {
            return Ok((state, None));
        }
        Ok(Self::agent_progress(
            self.store().child_run_activity(child).await?,
        ))
    }

    async fn refresh_agent(
        &self,
        item: Item,
        child: &AgentChild,
    ) -> Result<AgentInfo, AgentViewError> {
        let (info, update) = match child {
            AgentChild::Here(child) => {
                let context = self.store().child_context(child).await?;
                let (info, update, _) = self
                    .agent_view(&item, child, context.config, context.awaits_user)
                    .await?;
                (info, update)
            }
            AgentChild::There { machine, thread } => {
                let progress = RemoteProgress::Stored(None);
                (
                    self.remote_view(&item, machine, thread, None, progress)
                        .await?,
                    None,
                )
            }
        };
        if let Some(update) = update
            && !item.thread_id.is_daemon()
        {
            self.save_agent(&item, update).await?;
        }
        Ok(info)
    }

    fn agent_progress(activity: forge_store::ChildActivity) -> (AgentState, Option<String>) {
        use forge_store::ChildActivity;
        match activity {
            ChildActivity::WaitingForUser => (AgentState::WaitingForUser, None),
            ChildActivity::RunnableInput | ChildActivity::Working => (AgentState::Working, None),
            ChildActivity::Done { .. } => (AgentState::Done, None),
            ChildActivity::Cancelled => (AgentState::Cancelled, None),
            ChildActivity::Failed { error, .. } => (AgentState::Failed, error),
        }
    }

    async fn save_agent(&self, item: &Item, update: NewItem) -> Result<(), AgentViewError> {
        if item.status.is_terminal()
            && !update.status.is_terminal()
            && let Some(run) = &item.run_id
        {
            self.store().reopen_agent(&item.id, run).await?;
        }
        self.store().upsert_item(update).await?;
        self.agent_moved(&item.id, local_child_thread(&item.kind));
        Ok(())
    }

    async fn remote_view(
        &self,
        item: &Item,
        machine: &SenderMachine,
        thread: &ThreadId,
        resolved_task: Option<String>,
        progress: RemoteProgress,
    ) -> Result<AgentInfo, AgentViewError> {
        let ItemKind::Agent {
            description,
            model,
            result,
            label,
            engine,
            ..
        } = &item.kind
        else {
            unreachable!(
                "invariant: item {} of thread {} that runs agent thread {thread} on machine {} is an agent",
                item.id, item.thread_id, machine.id
            );
        };
        let text = |content| async move {
            self.store()
                .resolve_text(content)
                .await
                .map_err(|source| AgentViewError::Description {
                    agent: item.id.clone(),
                    source,
                })
        };
        let task = match resolved_task {
            Some(task) => task,
            None => match label {
                Some(label) => label.clone(),
                None => text(description).await?,
            },
        };
        let progress = match progress {
            RemoteProgress::Stored(resolved_result) => PeerAgent {
                state: AgentState::of_status(item.status),
                result: match result {
                    Some(result) => Some(match resolved_result {
                        Some(resolved) => resolved,
                        None => text(result).await?,
                    }),
                    None => None,
                },
                error: self.inner.agents.remote_errors().get(&item.id).cloned(),
            },
            RemoteProgress::Incoming(mut peer) => {
                if !peer.state.is_settled() {
                    peer.result = None;
                }
                peer
            }
        };
        Ok(AgentInfo {
            agent: item.id.clone(),
            thread: thread.clone(),
            task,
            harness: engine.unwrap_or(EngineId::Claude),
            model: model.clone(),
            effort: None,
            variant: None,
            state: progress.state,
            result: progress.result,
            error: progress.error,
            warnings: Vec::new(),
            questions: self
                .inner
                .agents
                .remote_questions()
                .get(&item.id)
                .cloned()
                .unwrap_or_default(),
            machine: Some(machine.clone()),
        })
    }

    async fn requests_of(
        &self,
        child: &ThreadId,
        (state, error): (AgentState, Option<String>),
    ) -> Result<ChildView, AgentViewError> {
        if state != AgentState::WaitingForUser {
            return Ok(ChildView {
                state,
                error,
                questions: Vec::new(),
            });
        }
        let requests = self.store().child_requests(child).await?;
        Ok(ChildView {
            state: if requests.approval {
                AgentState::WaitingForUser
            } else {
                AgentState::Working
            },
            error,
            questions: requests.questions,
        })
    }

    async fn agent_view_from_snapshot(
        &self,
        item: &Item,
        child: &ThreadId,
        thread: Option<Thread>,
        snapshot: forge_store::ChildStateSnapshot,
        resolved_task: Option<String>,
    ) -> Result<(AgentInfo, Option<NewItem>), AgentViewError> {
        let observed = if snapshot.activity != forge_store::ChildActivity::WaitingForUser
            && self.is_live(child)
        {
            (AgentState::Working, None)
        } else {
            Self::agent_progress(snapshot.activity)
        };
        let view = self.requests_of(child, observed).await?;
        let result = if view.state.is_settled() {
            snapshot.last_reply
        } else {
            None
        };
        let config = thread.map(|thread| thread.config);
        self.describe_local_agent(item, child, config, view, result, resolved_task)
            .await
    }

    async fn agent_view(
        &self,
        item: &Item,
        child: &ThreadId,
        config: Option<EngineConfig>,
        awaits_user: bool,
    ) -> Result<(AgentInfo, Option<NewItem>, ReportSource), AgentViewError> {
        use forge_store::ChildActivity;
        let (progress, result, source) =
            if let Some(state) = self.observed_child_state(child, awaits_user) {
                ((state, None), None, ReportSource::Unavailable)
            } else {
                let snapshot = self.store().child_run_result(child).await?;
                let source = match snapshot.activity {
                    ChildActivity::Done { seq } | ChildActivity::Failed { seq, .. } => {
                        ReportSource::Local(seq)
                    }
                    ChildActivity::WaitingForUser
                    | ChildActivity::RunnableInput
                    | ChildActivity::Working
                    | ChildActivity::Cancelled => ReportSource::Unavailable,
                };
                (
                    Self::agent_progress(snapshot.activity),
                    snapshot.last_reply,
                    source,
                )
            };
        let view = self.requests_of(child, progress).await?;
        let (info, update) = self
            .describe_local_agent(item, child, config, view, result, None)
            .await?;
        Ok((info, update, source))
    }

    async fn describe_local_agent(
        &self,
        item: &Item,
        child: &ThreadId,
        config: Option<EngineConfig>,
        ChildView {
            state,
            error,
            questions,
        }: ChildView,
        result: Option<forge_store::AgentReply>,
        resolved_task: Option<String>,
    ) -> Result<(AgentInfo, Option<NewItem>), AgentViewError> {
        let ItemKind::Agent {
            name,
            description,
            prompt,
            agent_id,
            context_used,
            model,
            background,
            result: stored,
            label,
            engine,
            thread: child_thread,
            ..
        } = &item.kind
        else {
            unreachable!(
                "invariant: item {} of thread {} that runs agent thread {child} is an agent",
                item.id, item.thread_id
            );
        };
        let next = state.status();
        let changed = item.status != next
            || result.as_ref().is_some_and(|reply| {
                stored
                    .as_ref()
                    .is_none_or(|current| !reply.matches(current))
            });
        let result = result.map(forge_store::AgentReply::into_text);
        let update = changed.then(|| NewItem {
            id: item.id.clone(),
            thread_id: item.thread_id.clone(),
            run_id: item.run_id.clone(),
            parent_id: item.parent_id.clone(),
            native_id: None,
            status: next,
            kind: ItemKind::Agent {
                name: name.clone(),
                description: description.clone(),
                prompt: prompt.clone(),
                agent_id: agent_id.clone(),
                context_used: *context_used,
                model: model.clone(),
                background: *background,
                result: result.clone().map(Into::into).or_else(|| stored.clone()),
                label: label.clone(),
                engine: *engine,
                thread: child_thread.clone(),
                machine: None,
            },
        });
        let task = match resolved_task {
            Some(task) => task,
            None => match label {
                Some(label) => label.clone(),
                None => self
                    .store()
                    .resolve_text(description)
                    .await
                    .map_err(|source| AgentViewError::Description {
                        agent: item.id.clone(),
                        source,
                    })?,
            },
        };
        let info = AgentInfo {
            agent: item.id.clone(),
            thread: child.clone(),
            task,
            harness: engine.unwrap_or(EngineId::Claude),
            model: config
                .as_ref()
                .and_then(|config| config.model.clone())
                .or_else(|| model.clone()),
            effort: config.as_ref().and_then(|config| {
                (forge_engines::capabilities(config.engine).reasoning
                    == forge_engines::ReasoningControl::Effort)
                    .then(|| config.effort.clone())
                    .flatten()
            }),
            variant: config.as_ref().and_then(|config| config.variant.clone()),
            state,
            result,
            error,
            warnings: Vec::new(),
            questions,
            machine: None,
        };
        Ok((info, update))
    }

    pub async fn agent_status(
        &self,
        caller: &ThreadId,
        id: &str,
    ) -> Result<AgentInfo, AgentQueryError> {
        let (item, child) = self.agent_item(caller, id).await?;
        Ok(self.refresh_agent(item, &child).await?)
    }

    pub async fn agents(&self, caller: &ThreadId) -> Result<Vec<AgentInfo>, AgentQueryError> {
        let snapshot = self.store().parent_agents_snapshot(caller).await?;
        let mut agents = Vec::with_capacity(snapshot.local.len() + snapshot.remote.len());
        for entry in snapshot.local {
            let child_id = entry.thread.id.clone();
            let (info, update) = self
                .agent_view_from_snapshot(
                    &entry.item,
                    &child_id,
                    Some(entry.thread),
                    entry.state,
                    entry.task,
                )
                .await?;
            if let Some(update) = update
                && !entry.item.thread_id.is_daemon()
            {
                self.save_agent(&entry.item, update).await?;
            }
            if &entry.item.thread_id == caller || !info.state.is_settled() {
                agents.push(info);
            }
        }
        for entry in snapshot.remote {
            let id = entry.item.id.clone();
            let (item, child) = validate_agent_item(caller, id.as_str(), Some(entry.item))?;
            let info = match child {
                AgentChild::There { machine, thread } => {
                    let progress = RemoteProgress::Stored(entry.result);
                    self.remote_view(&item, &machine, &thread, entry.task, progress)
                        .await?
                }
                AgentChild::Here(_) => self.refresh_agent(item, &child).await?,
            };
            agents.push(info);
        }
        Ok(agents)
    }

    pub async fn wait_agents(
        &self,
        caller: &ThreadId,
        ids: &[String],
        any: bool,
        timeout: Duration,
    ) -> Result<Vec<AgentInfo>, AgentQueryError> {
        if ids.is_empty() {
            return Err(AgentQueryError::NothingNamed {
                caller: caller.clone(),
            });
        }
        let looked_up = self
            .store()
            .lookup_agent_items(ids)
            .await
            .map_err(AgentLookupError::from)?;
        let mut found = Vec::with_capacity(ids.len());
        for (id, item) in ids.iter().zip(looked_up) {
            found.push(self.authorized_agent(caller, id, item).await?);
        }
        let _waiting = Waiting::new(self, found.clone());
        let (watch_keys, targets) = watched(&found);
        let deadline = tokio::time::Instant::now() + timeout.min(LONGEST_WAIT);
        let mut changes = self.inner.agents.subscribe_keys(watch_keys);
        loop {
            changes.mark_seen();
            let snapshots = self
                .store()
                .agent_snapshots(std::sync::Arc::clone(&targets))
                .await?;
            let mut agents = Vec::with_capacity(found.len());
            for ((fallback_item, child), snapshot) in found.iter().zip(snapshots) {
                match (child, snapshot) {
                    (AgentChild::Here(child_thread), forge_store::AgentSnapshot::Local(local)) => {
                        let forge_store::WatchedLocalAgentSnapshot {
                            item,
                            thread,
                            state,
                            task,
                        } = *local;
                        let item = item.unwrap_or_else(|| fallback_item.clone());
                        let (info, update) = self
                            .agent_view_from_snapshot(&item, child_thread, thread, state, task)
                            .await?;
                        if let Some(update) = update {
                            self.save_agent(&item, update).await?;
                        }
                        agents.push(info);
                    }
                    (
                        AgentChild::There { machine, thread },
                        forge_store::AgentSnapshot::Remote(remote),
                    ) => {
                        let forge_store::WatchedRemoteAgentSnapshot { item, task, result } =
                            *remote;
                        let item = item.unwrap_or_else(|| fallback_item.clone());
                        let progress = RemoteProgress::Stored(result);
                        agents.push(
                            self.remote_view(&item, machine, thread, task, progress)
                                .await?,
                        );
                    }
                    _ => unreachable!("invariant: snapshot variants match target order"),
                }
            }
            let stopped = |agent: &AgentInfo| {
                agent.state.is_settled()
                    || agent.state == AgentState::WaitingForUser
                    || agent
                        .questions
                        .iter()
                        .any(|asked| asked.blocking || !self.inner.agents.told(&asked.id))
            };
            let ready = if any {
                agents.iter().any(stopped)
            } else {
                agents.iter().all(stopped)
            };
            if ready {
                for asked in agents.iter().flat_map(|agent| &agent.questions) {
                    self.inner.agents.tell(&asked.id);
                }
                return Ok(agents);
            }
            tokio::select! {
                () = tokio::time::sleep_until(deadline) => return Ok(agents),
                () = self.inner.shutdown.cancelled() => return Ok(agents),
                outcome = changes.changed() => if outcome.is_err() { return Ok(agents) },
            }
        }
    }

    pub async fn message_agent(
        &self,
        caller: &ThreadId,
        id: &str,
        message: ThreadMessage,
    ) -> Result<AgentInfo, MessageAgentError> {
        let (item, child) = self.agent_item(caller, id).await?;
        let child = here(caller, &item, child)?;
        if message.is_empty() {
            return Err(MessageAgentError::Empty {
                caller: caller.clone(),
                agent: id.to_owned(),
            });
        }
        self.send_as_agent(caller, &child, message)
            .await
            .map_err(|error| MessageAgentError::Send(Box::new(error)))?;
        Ok(self.refresh_agent(item, &AgentChild::Here(child)).await?)
    }

    pub async fn message_thread(
        &self,
        caller: &ThreadId,
        thread: &ThreadId,
        message: ThreadMessage,
    ) -> Result<Thread, MessageThreadError> {
        let refused = |text: String| MessageThreadError::Refused {
            caller: caller.clone(),
            thread: thread.clone(),
            refused: Refused(text),
        };
        if message.is_empty() {
            return Err(MessageThreadError::Empty {
                caller: caller.clone(),
                thread: thread.clone(),
            });
        }
        if caller == thread {
            return Err(refused(
                "That's this thread; a thread cannot message itself.".to_owned(),
            ));
        }
        let target = self
            .store()
            .thread(thread)
            .await?
            .ok_or_else(|| refused(format!("There is no thread {thread}.")))?;
        let engine = self
            .lock()
            .get(thread)
            .and_then(|run| run.engine)
            .unwrap_or(target.config.engine);
        let message = ThreadMessage {
            steer: match engine {
                EngineId::Claude => message.steer,
                EngineId::Codex | EngineId::OpenCode | EngineId::Antigravity => {
                    artisan_api::Steer::Queue
                }
            },
            ..message
        };
        self.send_as_agent(caller, thread, message)
            .await
            .map_err(|error| MessageThreadError::Send(Box::new(error)))?;
        Ok(self.store().thread(thread).await?.unwrap_or(target))
    }

    pub async fn reconfigure_thread(
        &self,
        caller: &ThreadId,
        thread: &ThreadId,
        change: ConfigChange,
    ) -> Result<(Thread, Vec<String>), ReconfigureThreadError> {
        let refused = |refused| ReconfigureThreadError::Refused {
            caller: caller.clone(),
            thread: thread.clone(),
            refused,
        };
        let store = self.store();
        let target =
            store
                .thread(thread)
                .await?
                .ok_or_else(|| ReconfigureThreadError::TargetNotFound {
                    caller: caller.clone(),
                    thread: thread.clone(),
                })?;
        let engine = change.harness.unwrap_or(target.config.engine);
        let (config, warnings) = reconfigure(
            &target.config,
            change,
            &AgentHarness::load(self.engines(), engine),
        )
        .map_err(refused)?;
        let updated = self
            .update_thread(
                thread,
                artisan_api::UpdateThread {
                    config: Some(config),
                    ..artisan_api::UpdateThread::default()
                },
            )
            .await
            .map_err(|source| ReconfigureThreadError::Update {
                thread: thread.clone(),
                source: Box::new(source),
            })?
            .ok_or_else(|| ReconfigureThreadError::Vanished {
                thread: thread.clone(),
            })?;
        Ok((updated, warnings))
    }

    pub async fn cancel_agent(
        &self,
        caller: &ThreadId,
        id: &str,
    ) -> Result<AgentInfo, CancelAgentError> {
        let (item, child) = self.agent_item(caller, id).await?;
        let child = here(caller, &item, child)?;
        self.cancel(&child)
            .await
            .map_err(|error| CancelAgentError::Cancel(Box::new(error)))?;
        Ok(self.refresh_agent(item, &AgentChild::Here(child)).await?)
    }

    pub(crate) async fn agent_attention(&self, thread: &ThreadId) {
        if let Err(error) = self.settle_agent(thread).await {
            tracing::error!(%thread, "updating the agent this thread runs: {}", diagnostics::chain(&error));
        }
        self.agent_thread_moved(thread);
    }

    async fn settle_agent(&self, thread: &ThreadId) -> Result<(), SettleAgentError> {
        let _admission = self.inner.admission.lock().await;
        let store = self.store();
        let Some(agent) = store.settling_agent(thread).await? else {
            return Ok(());
        };
        let item = agent.item;
        let (info, update, source) = self
            .agent_view(&item, thread, Some(agent.config), agent.awaits_user)
            .await?;
        let unanswered = if agent.open_questions && info.state.is_settled() {
            store.close_questions(thread).await?
        } else {
            Vec::new()
        };
        self.settle(&item, &info, update, source, &unanswered).await
    }

    async fn settle(
        &self,
        item: &Item,
        info: &AgentInfo,
        update: Option<NewItem>,
        source: ReportSource,
        unanswered: &[AgentQuestion],
    ) -> Result<(), SettleAgentError> {
        let store = self.store();
        let parent = item.thread_id.clone();
        let background = matches!(
            item.kind,
            ItemKind::Agent {
                background: true,
                ..
            }
        );
        let reports = background
            && !item.status.is_terminal()
            && info.state.is_settled()
            && info.state != AgentState::Cancelled
            && match source {
                ReportSource::Local(seq) => seq > item.seq,
                ReportSource::Remote => true,
                ReportSource::Unavailable => false,
            }
            && !self.inner.agents.awaited(&item.id)
            && !self.stopping(&parent).await?;
        if !reports {
            if let Some(update) = update {
                self.save_agent(item, update).await?;
                if parent.is_daemon() && info.state.is_settled() {
                    self.resume_pending();
                }
            }
            if !info.questions.is_empty() {
                self.ask_parent(item, info).await?;
            }
            return Ok(());
        }
        if parent.is_daemon()
            && item.id.announcement() == Some(artisan_api::daemon::board::Announcement::Incident)
        {
            let update = update.unwrap_or_else(|| {
                unreachable!(
                    "invariant: settled repair {} changes the pending status in {parent}",
                    item.id
                )
            });
            let report = crate::daemon::repair_report(store, info).await?;
            store.settle_repair(update, report).await?;
            self.agent_moved(&item.id, local_child_thread(&item.kind));
            return Ok(());
        }
        let queued = store
            .settle_agent(
                update,
                forge_store::AgentReport {
                    thread: parent.clone(),
                    message: SendMessage {
                        id: ItemId::new(),
                        text: report_text(info, unanswered),
                        images: Vec::new(),
                        config: None,
                        draft: None,
                        steer: artisan_api::Steer::Queue,
                    },
                    acceptance: forge_store::Acceptance {
                        title: None,
                        remember_config: false,
                        from_agent: Some(info.agent.clone()),
                        sender: None,
                    },
                },
            )
            .await?;
        self.agent_moved(&item.id, local_child_thread(&item.kind));
        let Some((report, engine)) = queued else {
            return Ok(());
        };
        self.dispatch_accepted(&parent, &report, engine, artisan_api::Steer::Queue, None)
            .await
            .map_err(|source| SettleAgentError::Deliver {
                agent: item.id.clone(),
                parent: parent.clone(),
                source: Box::new(source),
            })
    }

    async fn running_run(
        &self,
        thread: &ThreadId,
    ) -> Result<Option<artisan_api::RunId>, forge_store::LatestRunError> {
        Ok(self
            .store()
            .latest_run(thread)
            .await?
            .filter(|run| run.status() == RunStatus::Running)
            .map(|run| run.id))
    }

    pub async fn track_remote_agent(
        &self,
        parent: &ThreadId,
        remote: RemoteAgent,
    ) -> Result<AgentInfo, TrackRemoteAgentError> {
        let store = self.store();
        let (_, latest) = store.thread_with_latest_run(parent).await?.ok_or_else(|| {
            TrackRemoteAgentError::ParentNotFound {
                parent: parent.clone(),
            }
        })?;
        let run_id = latest
            .filter(|run| run.status() == RunStatus::Running)
            .map(|run| run.id);
        let agent = ItemId::new();
        let engine = remote.config.engine;
        store
            .upsert_item(NewItem {
                id: agent.clone(),
                thread_id: parent.clone(),
                run_id,
                parent_id: None,
                native_id: None,
                status: Status::Running,
                kind: ItemKind::Agent {
                    name: Some(engine.display_name().to_owned()),
                    description: remote.task.clone().into(),
                    prompt: Some(remote.prompt.into()),
                    agent_id: None,
                    context_used: None,
                    model: remote.config.model.clone(),
                    background: remote.background,
                    result: None,
                    label: None,
                    engine: Some(engine),
                    thread: Some(remote.thread.clone()),
                    machine: Some(remote.machine.clone()),
                },
            })
            .await?;
        self.agent_moved(&agent, None);
        Ok(AgentInfo {
            agent,
            thread: remote.thread,
            task: remote.task,
            harness: engine,
            model: remote.config.model,
            effort: remote.config.effort,
            variant: remote.config.variant,
            state: AgentState::Working,
            result: None,
            error: None,
            warnings: Vec::new(),
            questions: Vec::new(),
            machine: Some(remote.machine),
        })
    }

    #[must_use]
    pub fn observe_remote_agent(&self) -> RemoteObservation {
        self.inner.agents.begin_observation()
    }

    pub async fn remote_agent_moved(
        &self,
        agent: &ItemId,
        observation: RemoteObservation,
        mut peer: PeerAgent,
        questions: Vec<AgentQuestion>,
    ) -> Result<RemoteMove, RemoteAgentMovedError> {
        let _admission = self.inner.admission.lock().await;
        if self.inner.agents.superseded(agent, observation) {
            return Ok(RemoteMove::Superseded);
        }
        let item =
            self.store()
                .item(agent)
                .await?
                .ok_or_else(|| RemoteAgentMovedError::Vanished {
                    agent: agent.clone(),
                })?;
        let ItemKind::Agent {
            thread: Some(thread),
            machine: Some(machine),
            result: stored,
            ..
        } = &item.kind
        else {
            unreachable!(
                "invariant: item {agent} of thread {} that the relay watches is an agent on another machine",
                item.thread_id
            );
        };
        if peer.state == AgentState::WaitingForUser && !questions.is_empty() {
            peer.state = AgentState::Working;
        }
        {
            let mut asked = self.inner.agents.remote_questions();
            if questions.is_empty() {
                asked.remove(&item.id);
            } else {
                asked.insert(item.id.clone(), questions);
            }
        }
        let info = self
            .remote_view(&item, machine, thread, None, RemoteProgress::Incoming(peer))
            .await
            .map_err(SettleAgentError::View)?;
        let result = info
            .result
            .clone()
            .map(Into::into)
            .or_else(|| stored.clone());
        let changed = item.status != info.state.status() || result != *stored;
        let update = changed.then(|| {
            let mut kind = item.kind.clone();
            if let ItemKind::Agent { result: slot, .. } = &mut kind {
                *slot = result;
            }
            NewItem {
                id: item.id.clone(),
                thread_id: item.thread_id.clone(),
                run_id: item.run_id.clone(),
                parent_id: item.parent_id.clone(),
                native_id: None,
                status: info.state.status(),
                kind,
            }
        });
        match &info.error {
            Some(error) => self
                .inner
                .agents
                .remote_errors()
                .insert(item.id.clone(), error.clone()),
            None => self.inner.agents.remote_errors().remove(&item.id),
        };
        self.settle(&item, &info, update, ReportSource::Remote, &[])
            .await?;
        self.inner.agents.applied(agent, observation);
        self.agent_moved(&item.id, None);
        Ok(RemoteMove::Applied)
    }

    pub async fn watched_remote_agents(
        &self,
    ) -> Result<Vec<WatchedAgent>, forge_store::WorkingAgentsError> {
        self.store().watched_remote_agents().await
    }

    pub async fn watch_thread(
        &self,
        thread: &ThreadId,
        watch: PeerWatch,
    ) -> Result<PeerAgent, WatchThreadError> {
        let mut changes = self
            .inner
            .agents
            .subscribe_keys(vec![AgentWatchKey::Thread(thread.clone())]);
        changes.mark_seen();
        let forge_store::ChildContext {
            config: Some(_),
            awaits_user,
        } = self.store().child_context(thread).await?
        else {
            return Err(WatchThreadError::NoThread {
                thread: thread.clone(),
            });
        };
        let deadline = tokio::time::Instant::now()
            + Duration::from_secs(watch.wait_seconds).min(LONGEST_PEER_WATCH);
        let mut awaits_user = awaits_user;
        loop {
            let (state, error) = if watch.after.is_some_and(AgentState::is_settled) {
                self.checked_child_state(thread, awaits_user).await?
            } else if let Some(state) = self.observed_child_state(thread, awaits_user) {
                (state, None)
            } else {
                let snapshot = self
                    .store()
                    .child_run_result(thread)
                    .await
                    .map_err(AgentViewError::ChildResult)?;
                let (state, error) = Self::agent_progress(snapshot.activity);
                if state.is_settled() {
                    return Ok(PeerAgent {
                        state,
                        result: snapshot.last_reply.map(forge_store::AgentReply::into_text),
                        error,
                    });
                }
                (state, error)
            };
            if Some(state) != watch.after
                || self.inner.shutdown.is_cancelled()
                || tokio::time::Instant::now() >= deadline
            {
                let result = if state.is_settled() {
                    self.store()
                        .last_reply(thread)
                        .await
                        .map_err(AgentViewError::LastReply)?
                } else {
                    None
                };
                return Ok(PeerAgent {
                    state,
                    result,
                    error,
                });
            }
            tokio::select! {
                () = tokio::time::sleep_until(deadline) => {}
                () = self.inner.shutdown.cancelled() => {}
                outcome = changes.changed() => if outcome.is_err() {
                    tokio::time::sleep_until(deadline).await;
                },
            }
            changes.mark_seen();
            awaits_user = self
                .store()
                .awaits_user(thread)
                .await
                .map_err(AgentViewError::AwaitsUser)?;
        }
    }

    async fn stopping(&self, parent: &ThreadId) -> Result<bool, forge_store::LatestRunError> {
        let cancelling = self.lock().get(parent).map(|run| run.cancel.is_cancelled());
        Ok(match cancelling {
            Some(cancelling) => cancelling,
            None => self
                .store()
                .latest_run(parent)
                .await?
                .is_some_and(|run| run.status() == RunStatus::Cancelled),
        })
    }

    pub async fn reconcile_agents(&self) {
        let children = match self.store().working_local_agents().await {
            Ok(children) => children,
            Err(error) => {
                tracing::error!("reading working agents: {}", diagnostics::chain(&error));
                return;
            }
        };
        for child in children {
            if self
                .generation()
                .is_none_or(|generation| generation.owner(&child).is_none())
                && let Err(error) = self.settle_agent(&child).await
            {
                tracing::error!(thread = %child, "updating an agent: {}", diagnostics::chain(&error));
            }
        }
    }

    pub(crate) fn agents_moved(&self) {
        self.inner.agents.moved_all();
    }

    pub(crate) fn agent_moved(&self, agent: &ItemId, thread: Option<&ThreadId>) {
        self.inner.agents.moved_agent(agent, thread);
    }

    pub(crate) fn agent_thread_moved(&self, thread: &ThreadId) {
        self.inner.agents.moved_thread(thread);
    }
}

fn validate_agent_item(
    caller: &ThreadId,
    id: &str,
    item: Option<Item>,
) -> Result<(Item, AgentChild), AgentLookupError> {
    let refused = |message: String| AgentLookupError::Refused {
        caller: caller.clone(),
        agent: id.to_owned(),
        refused: Refused(message),
    };
    let not_yours = || {
        refused(format!(
            "{caller} has no agent {id}. Use the agent ID from spawn_agent. To find children on this Forge, call list_agents with parent={caller}."
        ))
    };
    let item = item.ok_or_else(not_yours)?;
    if &item.thread_id != caller {
        return Err(not_yours());
    }
    let ItemKind::Agent {
        thread: Some(child),
        machine,
        ..
    } = &item.kind
    else {
        return Err(refused(format!(
            "{id} is one of the engine's own subagents; use the engine's tools for it."
        )));
    };
    let child = match machine {
        None => AgentChild::Here(child.clone()),
        Some(machine) => AgentChild::There {
            machine: machine.clone(),
            thread: child.clone(),
        },
    };
    Ok((item, child))
}

fn local_child_thread(kind: &ItemKind) -> Option<&ThreadId> {
    if let ItemKind::Agent {
        thread: Some(child),
        machine: None,
        ..
    } = kind
    {
        Some(child)
    } else {
        None
    }
}

type SpawnLocks = std::collections::HashMap<ThreadId, std::sync::Weak<tokio::sync::RwLock<()>>>;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum AgentWatchKey {
    Agent(ItemId),
    Thread(ThreadId),
}

type RemoteQuestions = std::collections::HashMap<ItemId, Vec<AgentQuestion>>;
type LatestObservations = std::collections::HashMap<ItemId, RemoteObservation>;
type ScopedWatchers = std::collections::HashMap<AgentWatchKey, tokio::sync::watch::Sender<u64>>;

#[derive(Debug)]
pub(crate) struct AgentWatch {
    spawns: std::sync::Mutex<SpawnLocks>,
    global: tokio::sync::watch::Sender<u64>,
    scoped: std::sync::Mutex<ScopedWatchers>,
    waiters: std::sync::Mutex<std::collections::HashMap<ItemId, usize>>,
    remote_errors: std::sync::Mutex<std::collections::HashMap<ItemId, String>>,
    remote_questions: std::sync::Mutex<RemoteQuestions>,
    observations: std::sync::atomic::AtomicU64,
    latest_observations: std::sync::Mutex<LatestObservations>,
    told: std::sync::Mutex<std::collections::HashSet<ItemId>>,
}

impl Default for AgentWatch {
    fn default() -> Self {
        Self {
            spawns: std::sync::Mutex::default(),
            global: tokio::sync::watch::channel(0).0,
            scoped: std::sync::Mutex::default(),
            waiters: std::sync::Mutex::default(),
            remote_errors: std::sync::Mutex::default(),
            remote_questions: std::sync::Mutex::default(),
            observations: std::sync::atomic::AtomicU64::default(),
            latest_observations: std::sync::Mutex::default(),
            told: std::sync::Mutex::default(),
        }
    }
}

impl AgentWatch {
    fn spawns(&self, parent: &ThreadId) -> std::sync::Arc<tokio::sync::RwLock<()>> {
        let mut locks = self
            .spawns
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        locks.retain(|_, lock| lock.strong_count() > 0);
        if let Some(lock) = locks.get(parent).and_then(std::sync::Weak::upgrade) {
            return lock;
        }
        let lock = std::sync::Arc::new(tokio::sync::RwLock::new(()));
        locks.insert(parent.clone(), std::sync::Arc::downgrade(&lock));
        lock
    }

    fn scoped(&self) -> std::sync::MutexGuard<'_, ScopedWatchers> {
        self.scoped
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn waiters(&self) -> std::sync::MutexGuard<'_, std::collections::HashMap<ItemId, usize>> {
        self.waiters
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn moved_all(&self) {
        self.global.send_modify(|count| *count += 1);
    }

    fn notify_key(scoped: &mut ScopedWatchers, key: &AgentWatchKey) {
        if let Some(sender) = scoped.get(key) {
            if sender.receiver_count() == 0 {
                scoped.remove(key);
            } else {
                sender.send_modify(|count| *count += 1);
            }
        }
    }

    fn moved_agent(&self, agent: &ItemId, thread: Option<&ThreadId>) {
        let mut scoped = self.scoped();
        Self::notify_key(&mut scoped, &AgentWatchKey::Agent(agent.clone()));
        if let Some(thread) = thread {
            Self::notify_key(&mut scoped, &AgentWatchKey::Thread(thread.clone()));
        }
    }

    fn moved_thread(&self, thread: &ThreadId) {
        let mut scoped = self.scoped();
        Self::notify_key(&mut scoped, &AgentWatchKey::Thread(thread.clone()));
    }

    fn remote_errors(
        &self,
    ) -> std::sync::MutexGuard<'_, std::collections::HashMap<ItemId, String>> {
        self.remote_errors
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn remote_questions(&self) -> std::sync::MutexGuard<'_, RemoteQuestions> {
        self.remote_questions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn begin_observation(&self) -> RemoteObservation {
        RemoteObservation(
            self.observations
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        )
    }

    fn latest_observations(&self) -> std::sync::MutexGuard<'_, LatestObservations> {
        self.latest_observations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn superseded(&self, agent: &ItemId, observation: RemoteObservation) -> bool {
        self.latest_observations()
            .get(agent)
            .is_some_and(|latest| *latest > observation)
    }

    fn applied(&self, agent: &ItemId, observation: RemoteObservation) {
        self.latest_observations()
            .insert(agent.clone(), observation);
    }

    fn told(&self, question: &ItemId) -> bool {
        self.told
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains(question)
    }

    fn tell(&self, question: &ItemId) {
        self.told
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(question.clone());
    }

    fn subscribe_keys(&self, keys: Vec<AgentWatchKey>) -> WatchSubscription<'_> {
        let mut unique = Vec::with_capacity(keys.len());
        let mut seen = std::collections::HashSet::with_capacity(keys.len());
        for key in keys {
            if seen.insert(key.clone()) {
                unique.push(key);
            }
        }
        let receivers = {
            let mut scoped = self.scoped();
            unique
                .iter()
                .map(|key| {
                    scoped
                        .entry(key.clone())
                        .or_insert_with(|| tokio::sync::watch::channel(0).0)
                        .subscribe()
                })
                .collect()
        };
        WatchSubscription {
            watch: self,
            keys: unique,
            global: self.global.subscribe(),
            receivers,
        }
    }

    #[cfg(test)]
    pub(crate) fn scoped_channel_count(&self) -> usize {
        self.scoped().len()
    }

    pub(crate) fn awaited(&self, agent: &ItemId) -> bool {
        self.waiters().contains_key(agent)
    }

    fn await_all(&self, agents: &[ItemId]) {
        let mut waiters = self.waiters();
        for agent in agents {
            *waiters.entry(agent.clone()).or_default() += 1;
        }
    }

    fn stop_awaiting(&self, agents: &[ItemId]) {
        let mut waiters = self.waiters();
        for agent in agents {
            if let std::collections::hash_map::Entry::Occupied(mut count) =
                waiters.entry(agent.clone())
            {
                *count.get_mut() -= 1;
                if *count.get() == 0 {
                    count.remove();
                }
            }
        }
    }
}

struct WatchSubscription<'a> {
    watch: &'a AgentWatch,
    keys: Vec<AgentWatchKey>,
    global: tokio::sync::watch::Receiver<u64>,
    receivers: Vec<tokio::sync::watch::Receiver<u64>>,
}

impl WatchSubscription<'_> {
    fn mark_seen(&mut self) {
        self.global.borrow_and_update();
        for receiver in &mut self.receivers {
            receiver.borrow_and_update();
        }
    }

    async fn changed(&mut self) -> Result<(), tokio::sync::watch::error::RecvError> {
        let mut futures: Vec<_> = std::iter::once(&mut self.global)
            .chain(self.receivers.iter_mut())
            .map(|receiver| Box::pin(receiver.changed()))
            .collect();
        std::future::poll_fn(|cx| {
            for future in &mut futures {
                if let std::task::Poll::Ready(outcome) = future.as_mut().poll(cx) {
                    return std::task::Poll::Ready(outcome);
                }
            }
            std::task::Poll::Pending
        })
        .await
    }
}

impl Drop for WatchSubscription<'_> {
    fn drop(&mut self) {
        self.receivers.clear();
        let mut scoped = self.watch.scoped();
        for key in &self.keys {
            if scoped
                .get(key)
                .is_some_and(|sender| sender.receiver_count() == 0)
            {
                scoped.remove(key);
            }
        }
    }
}

fn here(caller: &ThreadId, item: &Item, child: AgentChild) -> Result<ThreadId, AgentLookupError> {
    match child {
        AgentChild::Here(thread) => Ok(thread),
        AgentChild::There { machine, .. } => Err(AgentLookupError::OnAnotherMachine {
            caller: caller.clone(),
            agent: item.id.clone(),
            machine: machine.id,
        }),
    }
}

fn outcome_heading(info: &AgentInfo) -> String {
    format!(
        "[Artisan] Agent \"{}\" ({}, {})",
        info.task,
        info.harness.display_name(),
        info.agent
    )
}

fn report_text(info: &AgentInfo, unanswered: &[AgentQuestion]) -> String {
    let outcome = match info.state {
        AgentState::Done => "finished",
        AgentState::Failed => "failed",
        AgentState::Working | AgentState::WaitingForUser | AgentState::Cancelled => "was cancelled",
    };
    let mut text = format!("{} {outcome}.", outcome_heading(info));
    if let Some(unanswered) = questions::unanswered_text(unanswered) {
        text.push_str(&unanswered);
    }
    if let Some(error) = &info.error {
        text.push_str("\nError: ");
        text.push_str(error);
    }
    if let Some(result) = &info.result {
        text.push_str("\nIts last reply:\n\n");
        text.push_str(result);
    }
    text
}

struct Waiting {
    hub: Hub,
    agents: Vec<(Item, AgentChild)>,
}

impl Waiting {
    fn new(hub: &Hub, agents: Vec<(Item, AgentChild)>) -> Self {
        let waiting = Self {
            hub: hub.clone(),
            agents,
        };
        hub.inner.agents.await_all(&waiting.ids());
        waiting
    }

    fn ids(&self) -> Vec<ItemId> {
        self.agents
            .iter()
            .map(|(item, _)| item.id.clone())
            .collect()
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        self.hub.inner.agents.stop_awaiting(&self.ids());
        let hub = self.hub.clone();
        let agents = std::mem::take(&mut self.agents);
        self.hub.inner.tasks.spawn(async move {
            for (item, child) in agents {
                hub.deliver_missed_questions(item, child).await;
            }
        });
    }
}

fn watched(
    found: &[(Item, AgentChild)],
) -> (
    Vec<AgentWatchKey>,
    std::sync::Arc<[forge_store::AgentSnapshotTarget]>,
) {
    let mut keys = Vec::with_capacity(found.len() * 2);
    let mut targets = Vec::with_capacity(found.len());
    for (item, child) in found {
        keys.push(AgentWatchKey::Agent(item.id.clone()));
        targets.push(match child {
            AgentChild::Here(thread) => {
                keys.push(AgentWatchKey::Thread(thread.clone()));
                forge_store::AgentSnapshotTarget::Local {
                    item_id: item.id.clone(),
                    child: thread.clone(),
                }
            }
            AgentChild::There { .. } => forge_store::AgentSnapshotTarget::Remote {
                item_id: item.id.clone(),
            },
        });
    }
    (keys, targets.into())
}

#[cfg(test)]
#[path = "../tests/agents/unit.rs"]
mod tests;
