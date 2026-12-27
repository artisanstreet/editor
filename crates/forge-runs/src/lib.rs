mod agents;
mod approvals;
mod beneath;
mod claude_memories;
pub mod daemon;
mod disk;
pub mod error;
mod extensions;
pub mod failure;
mod fit;
mod gateway;
mod handoff;
mod images;
mod launch;
pub mod maintenance;
mod mcp_auth;
mod mcp_issues;
mod mcp_reach;
mod operation;
mod park;
pub mod resources;
mod retention;
mod run;
pub mod runtime;
mod scratch;
mod seat;
mod side;
mod turns;
pub mod wsl;

pub use agents::{
    AgentChild, AgentInfo, AgentLookupError, AgentQueryError, AgentState, AgentViewError,
    CancelAgentError, ConfigChange, MessageAgentError, MessageThreadError, ReconfigureThreadError,
    RemoteAgent, RemoteAgentMovedError, SendAsAgentError, SendFromPeerError, SettleAgentError,
    SpawnAgent, SpawnAgentError, StartThreadError, ThreadMessage, TrackRemoteAgentError,
    WatchThreadError, WatchedAgent,
};
pub use approvals::ApprovalError;
pub use claude_memories::{ImportClaudeMemoriesError, Imported};
pub use error::{ErrorClass, Refused};
pub use extensions::{
    AdoptSkillError, CustomisationError, DiscardSkillError, EnabledSkillsError, Extensions,
    GlobalPromptError, HomesLockError, InstallSkillError, KeepSkillsError, MarketplaceInstallError,
    MarketplaceSearchError, PackSkillsError, PlaceSkillsError, PlacedSkills, ReconcileSkillsError,
    ResolveGlobalPromptError, RetireSkillError, SaveGlobalPromptError, SetSkillEnabledError,
    SkillCatalogError, UndoSkillsError,
};
pub use gateway::{Acting, CallEditorError, GatewayCaller, GatewayRefusal};
pub use mcp_auth::{
    Mcp, McpAuthError, McpSignInFinishError, McpSignInStartError, McpStoreError,
    ReadMcpServersError,
};
pub use operation::InputError;
pub use operation::{
    AnswerError, AnswerRefusal, CancelError, ClearGoalError, ClearGoalRefusal, ContinueError,
    ContinueRefusal, SendError, StopFailure, UpdateError,
};
pub use retention::{RemoveInactiveThreadsError, SettingKind};
pub use run::PrepareError;
pub use scratch::{EnsureScratchProjectError, ThreadFolderError};
pub use side::{SUGGESTIONS_KEY, SUMMARY_TITLES_KEY, YOU_SHOULD_KNOW_KEY};

use artisan_api::{
    Answer, EngineId, Event, Item, ItemId, ItemKind, LiveTarget, RunId, SendMessage, Status,
    ThreadId,
};
use forge_engines::{Engines, Harness};
use forge_store::Store;
use run::Inbound;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use tokio::sync::{Notify, mpsc};
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

const _: () = assert!(
    forge_store::MAX_MESSAGE_IMAGE_BYTES <= forge_engines::codex::MAX_TURN_IMAGE_BYTES as u64,
    "ChatGPT must read the echo of the largest message Forge accepts"
);

pub type HarnessFor = Arc<dyn Fn(EngineId) -> Arc<dyn Harness> + Send + Sync>;

pub async fn sweep_leftovers(
    data_dir: &std::path::Path,
    store: &Store,
    exclusive: &forge_store::DataLock,
) {
    match artisan_paths::App::Forge.paths_for(data_dir) {
        Ok(paths) => match images::sweep(paths.cache(), store, exclusive).await {
            Ok(0) => {}
            Ok(removed) => tracing::info!(removed, "removed the image copies of removed threads"),
            Err(error) => tracing::warn!("{}", diagnostics::chain(&error)),
        },
        Err(error) => tracing::warn!("resolve the image cache: {}", diagnostics::chain(&error)),
    }
    match forge_engines::opencode::sweep_leftover_servers(data_dir) {
        Ok(0) => {}
        Ok(removed) => tracing::info!(removed, "removed leftover OpenCode server folders"),
        Err(error) => tracing::warn!("{}", diagnostics::chain(&error)),
    }
}

#[derive(Clone)]
pub struct Hub {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for Hub {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Hub")
            .field("data_dir", &self.inner.paths.data())
            .field("store", &self.inner.store)
            .finish_non_exhaustive()
    }
}

struct Inner {
    generation: Option<runtime::Generation>,
    store: Store,
    engines: Engines,
    catalog: fn(&Engines, EngineId) -> artisan_api::EngineStatus,
    paths: artisan_paths::Paths,
    harness_for: HarnessFor,
    turns: Mutex<turns::Turns>,
    side: side::SideQueries,
    extensions: Extensions,
    mcp: Mcp,
    shutdown: CancellationToken,
    tasks: TaskTracker,
    dispatch: Notify,
    daemon: Notify,
    notes: tokio::sync::Mutex<()>,
    admission: tokio::sync::Mutex<()>,
    gateway: gateway::Gateway,
    agents: agents::AgentWatch,
    approvals: approvals::OwnApprovals,
    disk: disk::Probe,
    cleanups: Mutex<disk::Cleanups>,
    stop_deadline: std::time::Duration,
    residency: forge_engines::Residency,
    parked_gateways: Mutex<HashMap<ThreadId, (forge_engines::Lodging, gateway::GatewayPass)>>,
}

struct Surroundings {
    catalog: fn(&Engines, EngineId) -> artisan_api::EngineStatus,
    disk: disk::Probe,
    stop_deadline: std::time::Duration,
}

impl Surroundings {
    fn system() -> Self {
        Self {
            catalog: Engines::status,
            disk: disk::Probe::system(),
            stop_deadline: STOP_DEADLINE,
        }
    }
}

const STOP_DEADLINE: std::time::Duration = std::time::Duration::from_secs(45);

const FIRST_RETRY: std::time::Duration = std::time::Duration::from_secs(1);
const LONGEST_RETRY: std::time::Duration = std::time::Duration::from_mins(1);

fn retry_delay(failures: u32) -> std::time::Duration {
    FIRST_RETRY
        .saturating_mul(2_u32.saturating_pow(failures.saturating_sub(1).min(6)))
        .min(LONGEST_RETRY)
}

enum Stopping {
    Live(turns::StopWait),
    Idle,
}

#[derive(Debug)]
struct LiveRun {
    id: RunId,
    inbox: mpsc::Sender<Inbound>,
    cancel: CancellationToken,
    engine: Option<EngineId>,
    launched: Option<artisan_api::Permissions>,
    live: std::collections::BTreeMap<LiveTarget, LivePreview>,
    foreground_bytes: usize,
    terminal_bytes: usize,
    phase: turns::Phase,
    stop: turns::StopSignal,
    retries: u32,
}

const LIVE_TARGET_BYTES: usize = 256 * 1024;
const LIVE_FOREGROUND_BYTES: usize = 2 * 1024 * 1024;
const LIVE_TERMINAL_BYTES: usize = 1024 * 1024;
const LIVE_TARGETS: usize = 128;

#[derive(Clone, Copy, Debug)]
pub enum LivePreviews<'a> {
    All,
    Conversation(&'a ThreadId),
    None,
}

impl LivePreviews<'_> {
    pub fn includes(self, thread_id: &ThreadId, target: &LiveTarget) -> bool {
        match self {
            Self::All => true,
            Self::Conversation(shown) => shown == thread_id && !terminal(target),
            Self::None => false,
        }
    }
}

const fn terminal(target: &LiveTarget) -> bool {
    match target {
        LiveTarget::Shell { .. } | LiveTarget::Progress { .. } => true,
        LiveTarget::Text { .. } | LiveTarget::Reasoning { .. } | LiveTarget::Status { .. } => false,
    }
}

fn keep_newest(text: &mut String, bytes: usize) -> usize {
    let mut cut = text.len().saturating_sub(bytes);
    while !text.is_char_boundary(cut) {
        cut += 1;
    }
    text.drain(..cut);
    cut
}

impl LiveRun {
    fn previews(
        &self,
        thread_id: &ThreadId,
        scope: LivePreviews<'_>,
    ) -> impl Iterator<Item = Event> {
        self.live
            .iter()
            .filter(move |(target, _)| scope.includes(thread_id, target))
            .map(move |(target, preview)| Event::Live {
                thread_id: thread_id.clone(),
                target: target.clone(),
                text: preview.text.clone(),
                append: false,
                coverage: preview.coverage,
            })
    }

    fn terminal_share(&self, admitting: bool) -> usize {
        let terminals =
            self.live.keys().filter(|target| terminal(target)).count() + usize::from(admitting);
        LIVE_TARGET_BYTES.min(LIVE_TERMINAL_BYTES / terminals.max(1))
    }

    fn shrink_terminals(&mut self, share: usize) {
        for (target, preview) in &mut self.live {
            if terminal(target) && preview.text.len() > share {
                let dropped = keep_newest(&mut preview.text, share);
                preview.coverage.start = preview.coverage.start.saturating_add(dropped as u64);
                self.terminal_bytes = self.terminal_bytes.saturating_sub(dropped);
            }
        }
    }

    fn release(&mut self, target: &LiveTarget, bytes: usize) {
        if terminal(target) {
            self.terminal_bytes = self.terminal_bytes.saturating_sub(bytes);
        } else {
            self.foreground_bytes = self.foreground_bytes.saturating_sub(bytes);
        }
    }

    fn hold(&mut self, target: &LiveTarget, bytes: usize) {
        if terminal(target) {
            self.terminal_bytes += bytes;
        } else {
            self.foreground_bytes += bytes;
        }
    }
}

#[derive(Debug, Default)]
struct LivePreview {
    text: String,
    coverage: artisan_api::LiveCoverage,
}

impl Hub {
    #[must_use]
    pub fn new(store: Store, engines: Engines, data_dir: PathBuf) -> Self {
        Self::with_harness(store, engines, data_dir, Arc::new(forge_engines::harness))
    }

    #[must_use]
    pub fn with_harness(
        store: Store,
        engines: Engines,
        data_dir: PathBuf,
        harness_for: HarnessFor,
    ) -> Self {
        Self::with_paths(
            store,
            engines,
            artisan_paths::Paths::isolated(data_dir),
            harness_for,
            None,
        )
    }

    pub fn with_paths(
        store: Store,
        engines: Engines,
        paths: artisan_paths::Paths,
        harness_for: HarnessFor,
        generation: Option<runtime::Generation>,
    ) -> Self {
        Self::build(
            store,
            engines,
            paths,
            harness_for,
            Surroundings::system(),
            generation,
        )
    }

    pub fn generation(&self) -> Option<&runtime::Generation> {
        self.inner.generation.as_ref()
    }

    fn build(
        store: Store,
        engines: Engines,
        paths: artisan_paths::Paths,
        harness_for: HarnessFor,
        surroundings: Surroundings,
        generation: Option<runtime::Generation>,
    ) -> Self {
        let Surroundings {
            catalog,
            disk,
            stop_deadline,
        } = surroundings;
        let extensions = Extensions::new(store.clone(), engines.clone(), paths.data().to_owned());
        let mcp = Mcp::new(store.clone());
        let side = side::SideQueries::new(store.clone());
        let (residency, news) = forge_engines::Residency::channel();
        let hub = Self {
            inner: Arc::new(Inner {
                generation,
                store,
                engines,
                catalog,
                paths,
                harness_for,
                turns: Mutex::new(turns::Turns::default()),
                side,
                extensions,
                mcp,
                shutdown: CancellationToken::new(),
                tasks: TaskTracker::new(),
                dispatch: Notify::new(),
                daemon: Notify::new(),
                notes: tokio::sync::Mutex::new(()),
                admission: tokio::sync::Mutex::new(()),
                gateway: gateway::Gateway::default(),
                agents: agents::AgentWatch::default(),
                approvals: approvals::OwnApprovals::default(),
                disk,
                cleanups: Mutex::new(disk::Cleanups::default()),
                stop_deadline,
                residency,
                parked_gateways: Mutex::new(HashMap::new()),
            }),
        };
        hub.hear_residents(news);
        hub.forward_engine_status();
        hub.start_dispatcher();
        hub.start_daemon();
        hub
    }

    #[must_use]
    pub fn store(&self) -> &Store {
        &self.inner.store
    }

    fn parked_gateways(
        &self,
    ) -> std::sync::MutexGuard<'_, HashMap<ThreadId, (forge_engines::Lodging, gateway::GatewayPass)>>
    {
        self.inner
            .parked_gateways
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn park_gateway(
        &self,
        thread: &ThreadId,
        lodging: forge_engines::Lodging,
        pass: gateway::GatewayPass,
    ) {
        self.parked_gateways()
            .insert(thread.clone(), (lodging, pass));
    }

    fn unpark_gateway(&self, thread: &ThreadId) {
        let released = self.parked_gateways().remove(thread);
        drop(released);
    }

    fn unpark_lodging(&self, thread: &ThreadId, lodging: forge_engines::Lodging) {
        let mut parked = self.parked_gateways();
        let released = match parked.get(thread) {
            Some((parked_lodging, _)) if *parked_lodging == lodging => parked.remove(thread),
            Some(_) | None => None,
        };
        drop(parked);
        drop(released);
    }

    fn hear_residents(&self, mut news: mpsc::UnboundedReceiver<forge_engines::ResidentNews>) {
        let hub = self.clone();
        self.inner.tasks.spawn(async move {
            loop {
                tokio::select! {
                    () = hub.inner.shutdown.cancelled() => break,
                    heard = news.recv() => match heard {
                        Some(heard) => hub.hear(heard).await,
                        None => return,
                    },
                }
            }
            let residents_closed = hub.inner.residency.closed();
            tokio::pin!(residents_closed);
            loop {
                tokio::select! {
                    biased;
                    heard = news.recv() => match heard {
                        Some(heard) => hub.hear_while_stopping(heard).await,
                        None => return,
                    },
                    () = &mut residents_closed => break,
                }
            }
            while let Ok(heard) = news.try_recv() {
                hub.hear_while_stopping(heard).await;
            }
        });
    }

    async fn hear_while_stopping(&self, news: forge_engines::ResidentNews) {
        match news {
            forge_engines::ResidentNews::Woke { thread, .. } => {
                tracing::debug!(%thread, "a parked session woke as Forge stops; it ends with Forge");
            }
            closed @ forge_engines::ResidentNews::Closed { .. } => self.hear(closed).await,
        }
    }

    async fn hear(&self, news: forge_engines::ResidentNews) {
        match news {
            forge_engines::ResidentNews::Woke {
                engine,
                thread,
                lodging,
            } => {
                self.hear_wake(engine, thread, lodging).await;
            }
            forge_engines::ResidentNews::Closed {
                thread,
                lodging,
                carried,
                settled,
            } => {
                self.unpark_lodging(&thread, lodging);
                match self
                    .store()
                    .settle_carried(thread.clone(), carried, settled)
                    .await
                {
                    Ok(changed) => {
                        tracing::info!(%thread, changed, "settled the work a parked session carried");
                    }
                    Err(error) => {
                        tracing::error!(%thread, "settle the work a parked session carried: {}", diagnostics::chain(&error));
                    }
                }
            }
        }
    }

    fn parked_lodging(&self, thread: &ThreadId) -> Option<forge_engines::Lodging> {
        self.parked_gateways()
            .get(thread)
            .map(|(lodging, _)| *lodging)
    }

    pub(crate) fn holds_parked_session(&self, thread: &ThreadId, engine: EngineId) -> bool {
        self.parked_lodging(thread)
            .is_some_and(|lodging| (self.inner.harness_for)(engine).lodges(thread, lodging))
    }

    fn end_parked_session(&self, thread: &ThreadId) {
        if let Some(lodging) = self.parked_lodging(thread) {
            tracing::info!(%thread, "stopping the thread ends its parked session and the background work in it");
            for engine in EngineId::ALL {
                let harness = (self.inner.harness_for)(engine);
                if harness.lodges(thread, lodging) {
                    harness.release(thread, lodging);
                }
            }
        }
    }

    async fn hear_wake(&self, engine: EngineId, thread: ThreadId, lodging: forge_engines::Lodging) {
        let harness = (self.inner.harness_for)(engine);
        if !harness.lodges(&thread, lodging) {
            tracing::debug!(%thread, "a run already took over the session that woke");
            return;
        }
        let current = match self.store().thread(&thread).await {
            Ok(found) => found
                .filter(|found| !found.archived)
                .map(|found| found.config.engine),
            Err(error) => {
                tracing::error!(%thread, %engine, "read the thread whose parked session woke; the session waits for the next message: {}", diagnostics::chain(&error));
                return;
            }
        };
        if current != Some(engine) {
            tracing::info!(%thread, %engine, ?current, "a parked session woke on a thread that no longer runs its engine; ending it");
            harness.release(&thread, lodging);
            return;
        }
        if let Err(error) = self.store().request_wake(thread.clone()).await {
            tracing::error!(%thread, "ask for a run to take over the woken session; the session waits for the next message: {}", diagnostics::chain(&error));
            return;
        }
        self.resume_pending();
    }

    #[must_use]
    pub fn engines(&self) -> &Engines {
        &self.inner.engines
    }

    #[must_use]
    pub fn data_dir(&self) -> &std::path::Path {
        self.inner.paths.data()
    }

    pub fn trace_dir(&self) -> PathBuf {
        forge_engines::trace::folder(self.inner.paths.state())
    }

    fn cache_dir(&self) -> &std::path::Path {
        self.inner.paths.cache()
    }

    pub fn resume_pending(&self) {
        self.inner.dispatch.notify_one();
    }

    async fn check_command(
        &self,
        thread_id: &ThreadId,
        message: &SendMessage,
    ) -> Result<(), SendError> {
        if message.text.trim_start().starts_with('/') {
            let thread =
                self.store()
                    .thread(thread_id)
                    .await?
                    .ok_or_else(|| SendError::ThreadNotFound {
                        thread: thread_id.clone(),
                    })?;
            let requested = message
                .config
                .as_ref()
                .map_or(thread.config.engine, |config| config.engine);
            let engine = self
                .lock()
                .get(thread_id)
                .and_then(|run| run.engine)
                .unwrap_or(requested);
            forge_engines::normalize_command(engine, &message.text).map_err(|source| {
                SendError::Command {
                    thread: thread_id.clone(),
                    engine,
                    source,
                }
            })?;
        }
        Ok(())
    }

    pub async fn queue_message(
        &self,
        thread_id: &ThreadId,
        message: SendMessage,
    ) -> Result<artisan_api::Queued, SendError> {
        self.check_command(thread_id, &message).await?;
        let route = self.route(thread_id).map_err(|source| SendError::Route {
            thread: thread_id.clone(),
            source,
        })?;
        if let Some(member) = route {
            let item = message.id.clone();
            return runtime::request_as(
                &member,
                &runtime::Command::Queue {
                    thread: thread_id.clone(),
                    message: Box::new(message),
                },
            )
            .await
            .map_err(|source| SendError::Peer {
                thread: thread_id.clone(),
                item,
                source: Box::new(source),
            });
        }
        self.queue_here(thread_id, message).await
    }

    async fn queue_here(
        &self,
        thread_id: &ThreadId,
        message: SendMessage,
    ) -> Result<artisan_api::Queued, SendError> {
        let (hub, thread) = (self.clone(), thread_id.clone());
        self.finish_accepting(thread_id, message.id.clone(), async move {
            hub.queue_and_dispatch(&thread, message).await
        })
        .await
    }

    async fn queue_and_dispatch(
        &self,
        thread_id: &ThreadId,
        message: SendMessage,
    ) -> Result<artisan_api::Queued, SendError> {
        let thread = self.sendable_thread(thread_id).await?;
        self.check_message_settings(&thread, &message, &mut forge_store::Acceptance::default())
            .await?;
        match self
            .store()
            .queue_message(thread_id.clone(), message)
            .await?
        {
            forge_store::Queueing::Waiting(message) => Ok(artisan_api::Queued::Waiting { message }),
            forge_store::Queueing::Sent {
                item,
                created,
                engine,
            } => {
                if created {
                    self.dispatch_saved(&thread, &item, engine, artisan_api::Steer::Queue)
                        .await;
                }
                Ok(artisan_api::Queued::Sent { item })
            }
        }
    }

    pub async fn send_queued(
        &self,
        thread_id: &ThreadId,
        item: &ItemId,
        steer: artisan_api::Steer,
    ) -> Result<Item, SendError> {
        let route = self.route(thread_id).map_err(|source| SendError::Route {
            thread: thread_id.clone(),
            source,
        })?;
        if let Some(member) = route {
            return runtime::request_as(
                &member,
                &runtime::Command::SendQueued {
                    thread: thread_id.clone(),
                    item: item.clone(),
                    steer,
                },
            )
            .await
            .map_err(|source| SendError::Peer {
                thread: thread_id.clone(),
                item: item.clone(),
                source: Box::new(source),
            });
        }
        self.send_queued_here(thread_id, item, steer).await
    }

    async fn send_queued_here(
        &self,
        thread_id: &ThreadId,
        item: &ItemId,
        steer: artisan_api::Steer,
    ) -> Result<Item, SendError> {
        let (hub, thread, queued) = (self.clone(), thread_id.clone(), item.clone());
        self.finish_accepting(thread_id, item.clone(), async move {
            let thread = hub.sendable_thread(&thread).await?;
            let (item, engine) = hub
                .store()
                .release_queued(thread.id.clone(), queued)
                .await?;
            hub.dispatch_saved(&thread, &item, engine, steer).await;
            Ok(item)
        })
        .await
    }

    async fn sendable_thread(
        &self,
        thread_id: &ThreadId,
    ) -> Result<artisan_api::Thread, SendError> {
        self.store()
            .thread(thread_id)
            .await?
            .ok_or_else(|| SendError::ThreadNotFound {
                thread: thread_id.clone(),
            })
    }

    async fn finish_accepting<T: Send + 'static>(
        &self,
        thread_id: &ThreadId,
        item: ItemId,
        accepting: impl Future<Output = Result<T, SendError>> + Send + 'static,
    ) -> Result<T, SendError> {
        match self.inner.tasks.spawn(accepting).await {
            Ok(accepted) => accepted,
            Err(failure) if failure.is_panic() => std::panic::resume_unwind(failure.into_panic()),
            Err(source) => Err(SendError::Abandoned {
                thread: thread_id.clone(),
                item,
                source,
            }),
        }
    }

    pub async fn send_message(
        &self,
        thread_id: &ThreadId,
        message: SendMessage,
    ) -> Result<Item, SendError> {
        self.check_command(thread_id, &message).await?;
        let acceptance = forge_store::Acceptance {
            title: message
                .text
                .lines()
                .next()
                .map(|line| line.trim().chars().take(80).collect::<String>())
                .filter(|title| !title.is_empty()),
            remember_config: true,
            from_agent: None,
            sender: None,
        };
        self.accept_message(thread_id, message, acceptance).await
    }

    async fn accept_message(
        &self,
        thread_id: &ThreadId,
        message: SendMessage,
        acceptance: forge_store::Acceptance,
    ) -> Result<Item, SendError> {
        let route = self.route(thread_id).map_err(|source| SendError::Route {
            thread: thread_id.clone(),
            source,
        })?;
        if let Some(member) = route {
            let item = message.id.clone();
            return runtime::request_as(
                &member,
                &runtime::Command::Accept {
                    thread: thread_id.clone(),
                    message: Box::new(message),
                    acceptance: Box::new(acceptance),
                },
            )
            .await
            .map_err(|source| SendError::Peer {
                thread: thread_id.clone(),
                item,
                source: Box::new(source),
            });
        }
        self.accept_here(thread_id, message, acceptance).await
    }

    async fn accept_here(
        &self,
        thread_id: &ThreadId,
        message: SendMessage,
        acceptance: forge_store::Acceptance,
    ) -> Result<Item, SendError> {
        let (hub, thread) = (self.clone(), thread_id.clone());
        self.finish_accepting(thread_id, message.id.clone(), async move {
            hub.accept_and_dispatch(&thread, message, acceptance).await
        })
        .await
    }

    async fn check_message_settings(
        &self,
        thread: &artisan_api::Thread,
        message: &SendMessage,
        acceptance: &mut forge_store::Acceptance,
    ) -> Result<(), SendError> {
        let thread_id = &thread.id;
        let requested = message
            .config
            .as_ref()
            .map_or(thread.config.engine, |config| config.engine);
        let engine = self
            .lock()
            .get(thread_id)
            .and_then(|run| run.engine)
            .unwrap_or(requested);
        let key = engine.enabled_setting();
        let needs_title = thread.title.is_none() && acceptance.title.is_some();
        let switches = if needs_title {
            self.read_switches([key, SUMMARY_TITLES_KEY]).await
        } else {
            None
        };
        let enabled = if let Some([available, _]) = switches {
            available.on()
        } else {
            let stored =
                self.store()
                    .setting(key)
                    .await
                    .map_err(|source| SendError::EngineSetting {
                        engine,
                        thread: thread_id.clone(),
                        source,
                    })?;
            artisan_api::switch_decl(key).switch(stored.as_ref()).on()
        };
        if !enabled {
            let already_saved =
                self.store()
                    .item(&message.id)
                    .await
                    .map_err(|source| SendError::Retry {
                        thread: thread_id.clone(),
                        item: message.id.clone(),
                        source,
                    })?;
            if already_saved.is_none() {
                return Err(SendError::EngineDisabled {
                    engine,
                    thread: thread_id.clone(),
                });
            }
        }
        if needs_title {
            let summarize = match switches {
                Some([_, summary]) => side::switch_enabled(SUMMARY_TITLES_KEY, summary),
                None => self.enabled(SUMMARY_TITLES_KEY).await,
            };
            if summarize {
                acceptance.title = None;
            }
        }
        Ok(())
    }

    async fn accept_and_dispatch(
        &self,
        thread_id: &ThreadId,
        mut message: SendMessage,
        mut acceptance: forge_store::Acceptance,
    ) -> Result<Item, SendError> {
        let thread = self.sendable_thread(thread_id).await?;
        if thread.is_daemon() {
            message.config = None;
            message.steer = artisan_api::Steer::Queue;
            acceptance.title = None;
            acceptance.remember_config = false;
        } else {
            self.check_message_settings(&thread, &message, &mut acceptance)
                .await?;
        }
        let steer = message.steer;
        let (item, created, saved_engine) = self
            .inner
            .store
            .send_message(thread_id.clone(), message, acceptance)
            .await?;
        if created {
            self.dispatch_saved(&thread, &item, saved_engine, steer)
                .await;
        }
        Ok(item)
    }

    async fn dispatch_saved(
        &self,
        thread: &artisan_api::Thread,
        item: &Item,
        saved_engine: EngineId,
        steer: artisan_api::Steer,
    ) {
        if let Err(error) = self
            .dispatch_accepted(
                &thread.id,
                item,
                saved_engine,
                steer,
                thread.parent_thread_id.as_ref(),
            )
            .await
        {
            tracing::warn!(thread = %thread.id, item = %item.id, "hand the saved message to the live run; it waits for the next turn: {}", diagnostics::chain(&error));
            self.resume_pending();
        }
    }

    async fn dispatch_accepted(
        &self,
        thread_id: &ThreadId,
        item: &Item,
        saved_engine: EngineId,
        steer: artisan_api::Steer,
        parent: Option<&ThreadId>,
    ) -> Result<(), InputError> {
        let live = self
            .lock()
            .get(thread_id)
            .map(|run| (run.inbox.clone(), run.engine.unwrap_or(saved_engine)));
        if thread_id.is_daemon() {
            self.lock().undefer(thread_id);
            self.resume_pending();
        } else if let Some((inbox, engine)) = live {
            let input = self.user_input(item, engine, parent).await?;
            if inbox.send(Inbound::Steer(input, steer)).await.is_err() {
                self.resume_pending();
            }
        } else {
            self.lock().undefer(thread_id);
            self.resume_pending();
        }
        Ok(())
    }

    pub async fn answer(&self, item_id: &ItemId, answer: Answer) -> Result<(), AnswerError> {
        let item = self.answerable(item_id).await?;
        let route = self
            .route(&item.thread_id)
            .map_err(|source| AnswerError::Route {
                item: item_id.clone(),
                source,
            })?;
        if let Some(member) = route {
            runtime::request(
                &member,
                &runtime::Command::Answer {
                    item: item_id.clone(),
                    answer,
                },
            )
            .await
            .map_err(|source| AnswerError::Peer {
                item: item_id.clone(),
                source: Box::new(source),
            })?;
            return Ok(());
        }
        self.answer_item(item, answer).await
    }

    async fn answer_here(&self, item_id: &ItemId, answer: Answer) -> Result<(), AnswerError> {
        let item = self.answerable(item_id).await?;
        self.answer_item(item, answer).await
    }

    async fn answerable(&self, item_id: &ItemId) -> Result<Item, AnswerError> {
        self.store()
            .item(item_id)
            .await?
            .ok_or_else(|| AnswerError::ItemNotFound {
                item: item_id.clone(),
            })
    }

    async fn answer_item(&self, item: Item, answer: Answer) -> Result<(), AnswerError> {
        let item_id = &item.id;
        let answer = match answer {
            Answer::Question { answers } => Answer::Question {
                answers: self
                    .store()
                    .validate_question_answers(item_id, answers)
                    .await?,
            },
            approval @ Answer::Approval { .. } => approval,
        };
        if let Answer::Approval { decision } = &answer {
            let approval = match &item.kind {
                ItemKind::Tool { approval, .. } | ItemKind::Plan { approval, .. } => {
                    approval.as_ref()
                }
                ItemKind::UserMessage { .. }
                | ItemKind::AssistantMessage { .. }
                | ItemKind::Agent { .. }
                | ItemKind::Question { .. }
                | ItemKind::Image { .. }
                | ItemKind::Compaction { .. }
                | ItemKind::Notice { .. }
                | ItemKind::Error { .. } => None,
            }
            .ok_or_else(|| AnswerError::refused(item_id, AnswerRefusal::NotAnApproval))?;
            if !approval.options.contains(decision) {
                return Err(AnswerError::refused(
                    item_id,
                    AnswerRefusal::DecisionNotOffered,
                ));
            }
            if self.answer_own_approval(item_id, *decision) {
                return Ok(());
            }
        }
        let inbox = self
            .lock()
            .get(&item.thread_id)
            .filter(|run| item.run_id.as_ref() == Some(&run.id))
            .map(|run| run.inbox.clone());
        if inbox.is_none()
            && matches!(
                item.kind,
                ItemKind::Question {
                    blocking: false,
                    ..
                }
            )
            && let Answer::Question { answers } = answer
        {
            self.store()
                .answer_question(item_id.clone(), answers)
                .await?;
            self.resume_pending();
            return Ok(());
        }
        if item.status != Status::AwaitingUser {
            return Err(AnswerError::refused(item_id, AnswerRefusal::NotWaiting));
        }
        let key =
            self.store()
                .native_id(item_id)
                .await?
                .ok_or_else(|| AnswerError::NoEngineId {
                    item: item_id.clone(),
                })?;
        let ended = || AnswerError::refused(item_id, AnswerRefusal::RunEnded);
        let inbox = inbox.ok_or_else(ended)?;
        if inbox.send(Inbound::Answer { key, answer }).await.is_err() {
            return Err(ended());
        }
        self.agent_attention(&item.thread_id).await;
        Ok(())
    }

    pub async fn continue_turn(&self, thread_id: &ThreadId) -> Result<(), ContinueError> {
        let route = self
            .route(thread_id)
            .map_err(|source| ContinueError::Route {
                thread: thread_id.clone(),
                source,
            })?;
        if let Some(member) = route {
            runtime::request(
                &member,
                &runtime::Command::Continue {
                    thread: thread_id.clone(),
                },
            )
            .await
            .map_err(|source| ContinueError::Peer {
                thread: thread_id.clone(),
                source: Box::new(source),
            })?;
            return Ok(());
        }
        self.continue_here(thread_id).await
    }

    async fn continue_here(&self, thread_id: &ThreadId) -> Result<(), ContinueError> {
        let _admission = self.inner.admission.lock().await;
        self.continue_admitted(thread_id).await
    }

    async fn continue_admitted(&self, thread_id: &ThreadId) -> Result<(), ContinueError> {
        let refused = |reason| ContinueError::Refused {
            thread: thread_id.clone(),
            reason,
        };
        let continued = self.lock().carry_on(thread_id);
        match continued {
            turns::Continued::Recorded => Ok(()),
            turns::Continued::Record => {
                self.store().request_continue(thread_id.clone()).await?;
                self.lock().continued(thread_id);
                Ok(())
            }
            turns::Continued::Busy => Err(refused(ContinueRefusal::Working)),
            turns::Continued::NothingStopped => Err(refused(ContinueRefusal::NothingStopped)),
            turns::Continued::Idle => {
                let stopped = self
                    .store()
                    .latest_run(thread_id)
                    .await?
                    .is_some_and(|run| run.status().is_stopped());
                if !stopped {
                    return Err(refused(ContinueRefusal::NothingStopped));
                }
                self.store().request_continue(thread_id.clone()).await?;
                self.lock().undefer(thread_id);
                self.resume_pending();
                Ok(())
            }
        }
    }

    pub async fn update_thread(
        &self,
        thread_id: &ThreadId,
        update: artisan_api::UpdateThread,
    ) -> Result<Option<artisan_api::Thread>, UpdateError> {
        let route = self.route(thread_id).map_err(|source| UpdateError::Route {
            thread: thread_id.clone(),
            source,
        })?;
        if let Some(member) = route {
            return runtime::request_as(
                &member,
                &runtime::Command::Update {
                    thread: thread_id.clone(),
                    update,
                },
            )
            .await
            .map_err(|source| UpdateError::Peer {
                thread: thread_id.clone(),
                source: Box::new(source),
            });
        }
        self.update_here(thread_id, update).await
    }

    async fn update_here(
        &self,
        thread_id: &ThreadId,
        update: artisan_api::UpdateThread,
    ) -> Result<Option<artisan_api::Thread>, UpdateError> {
        if update.title.is_some() {
            self.inner.side.titled(thread_id);
        }
        let archiving = update.archived == Some(true);
        let Some((thread, before)) = self
            .store()
            .update_thread_with_previous_permissions(thread_id, update)
            .await?
        else {
            return Ok(None);
        };
        if archiving {
            self.end_parked_session(thread_id);
        }
        if before != thread.config.permissions {
            if thread.config.permissions == artisan_api::Permissions::Full {
                self.allow_own_approvals(thread_id);
            }
            let inbox = self.lock().get(thread_id).map(|run| run.inbox.clone());
            if let Some(inbox) = inbox
                && inbox
                    .send(Inbound::SetPermissions(thread.config.permissions))
                    .await
                    .is_err()
            {
                tracing::debug!(thread = %thread_id, "the run ended before its access changed");
            }
        }
        Ok(Some(thread))
    }

    pub async fn clear_goal(&self, thread_id: &ThreadId) -> Result<(), ClearGoalError> {
        let route = self
            .route(thread_id)
            .map_err(|source| ClearGoalError::Route {
                thread: thread_id.clone(),
                source,
            })?;
        if let Some(member) = route {
            runtime::request(
                &member,
                &runtime::Command::ClearGoal {
                    thread: thread_id.clone(),
                },
            )
            .await
            .map_err(|source| ClearGoalError::Peer {
                thread: thread_id.clone(),
                source: Box::new(source),
            })?;
            return Ok(());
        }
        self.clear_goal_here(thread_id).await
    }

    async fn clear_goal_here(&self, thread_id: &ThreadId) -> Result<(), ClearGoalError> {
        let store = self.store();
        let (thread, goal) = store.thread_with_goal(thread_id).await?.ok_or_else(|| {
            ClearGoalError::ThreadNotFound {
                thread: thread_id.clone(),
            }
        })?;
        let goal =
            goal.ok_or_else(|| ClearGoalError::refused(thread_id, ClearGoalRefusal::NoGoal))?;
        let live = self.lock().get(thread_id).map(|run| {
            (
                run.inbox.clone(),
                run.engine.unwrap_or(thread.config.engine),
            )
        });
        let engine = live
            .as_ref()
            .map_or(thread.config.engine, |(_, engine)| *engine);
        match forge_engines::capabilities(engine).goal_clear {
            forge_engines::GoalClear::SlashCommand => {
                let message = SendMessage {
                    id: ItemId::new(),
                    text: "/goal clear".to_owned(),
                    images: Vec::new(),
                    config: None,
                    draft: None,
                    steer: artisan_api::Steer::Queue,
                };
                self.send_message(thread_id, message)
                    .await
                    .map_err(|source| ClearGoalError::Send {
                        thread: thread_id.clone(),
                        source: Box::new(source),
                    })?;
                return Ok(());
            }
            forge_engines::GoalClear::Protocol => {}
        }
        if let Some((inbox, _)) = live {
            if inbox.send(Inbound::ClearGoal).await.is_err() {
                return Err(ClearGoalError::refused(thread_id, ClearGoalRefusal::Ending));
            }
        } else {
            self.clear_goal_offline(&thread, engine).await?;
        }
        store
            .upsert_item(forge_store::NewItem {
                id: ItemId::new(),
                thread_id: thread_id.clone(),
                run_id: None,
                parent_id: None,
                native_id: None,
                status: Status::Done,
                kind: ItemKind::Notice {
                    kind: artisan_api::NoticeKind::Goal {
                        state: "cleared".to_owned(),
                    },
                    text: goal.objective,
                },
            })
            .await?;
        Ok(())
    }

    async fn clear_goal_offline(
        &self,
        thread: &artisan_api::Thread,
        engine: EngineId,
    ) -> Result<(), ClearGoalError> {
        let thread_id = &thread.id;
        let prepare_failed = |source: PrepareError| ClearGoalError::Prepare {
            thread: thread_id.clone(),
            engine,
            source: Box::new(source),
        };
        let latest = self.store().latest_run(thread_id).await?;
        let launch = launch::LaunchSession::current(engine, latest.as_ref());
        if launch.resume().is_none() {
            return Err(ClearGoalError::refused(
                thread_id,
                ClearGoalRefusal::NoSession { engine },
            ));
        }
        let lease = self.engines().lease(engine);
        let run::Prepared {
            turn,
            gateway: _gateway,
            ..
        } = run::prepare(
            self,
            thread,
            images::FolderMode::Existing,
            &launch,
            forge_engines::UserInput::default(),
            lease.as_ref().map(|lease| lease.path().to_path_buf()),
            &seat::kept(self.engines(), thread, latest.as_ref()),
        )
        .await
        .map_err(prepare_failed)?;
        (self.inner.harness_for)(engine)
            .clear_goal(turn)
            .await
            .map_err(|source| ClearGoalError::Engine {
                thread: thread_id.clone(),
                engine,
                source,
            })?;
        drop(lease);
        Ok(())
    }

    pub async fn cancel(&self, thread_id: &ThreadId) -> Result<(), CancelError> {
        let mut failures = Vec::new();
        let mut elsewhere = Vec::new();
        let mut idle = Vec::new();
        let mut stopping = Vec::new();
        let total = {
            let _admission = self.inner.admission.lock().await;
            let tree = self.agent_tree(thread_id).await?;
            for thread in &tree {
                match self.route(thread) {
                    Ok(Some(member)) => elsewhere.push((thread.clone(), member)),
                    Ok(None) => match self.cancel_owned(thread, &mut failures).await {
                        Stopping::Live(saved) => stopping.push((thread.clone(), saved)),
                        Stopping::Idle => idle.push(thread.clone()),
                    },
                    Err(source) => failures.push(StopFailure::Route {
                        thread: thread.clone(),
                        source,
                    }),
                }
            }
            tree.len()
        };
        for (thread, saved) in stopping {
            if let Err(source) = saved.saved().await {
                failures.push(StopFailure::Unsaved { thread, source });
            }
        }
        for thread in idle {
            self.agent_attention(&thread).await;
        }
        for (thread, member) in elsewhere {
            if let Err(source) = runtime::request(
                &member,
                &runtime::Command::Cancel {
                    thread: thread.clone(),
                },
            )
            .await
            {
                failures.push(StopFailure::Peer {
                    thread,
                    source: Box::new(source),
                });
            }
        }
        CancelError::check(thread_id, total, failures)
    }

    async fn cancel_local(&self, thread_id: &ThreadId) -> Result<(), CancelError> {
        let mut failures = Vec::new();
        let stopped = {
            let _admission = self.inner.admission.lock().await;
            self.cancel_owned(thread_id, &mut failures).await
        };
        match stopped {
            Stopping::Live(saved) => {
                if let Err(source) = saved.saved().await {
                    failures.push(StopFailure::Unsaved {
                        thread: thread_id.clone(),
                        source,
                    });
                }
            }
            Stopping::Idle => self.agent_attention(thread_id).await,
        }
        CancelError::check(thread_id, 1, failures)
    }

    async fn cancel_owned(
        &self,
        thread_id: &ThreadId,
        failures: &mut Vec<StopFailure>,
    ) -> Stopping {
        let cutoff = self.store().head();
        let stopped = self.lock().stop(thread_id, cutoff);
        if let Err(error) = self
            .store()
            .cancel_pending_inputs(thread_id.clone(), cutoff)
            .await
        {
            failures.push(error.into());
            if let Err(error) = self.store().unpark(thread_id.clone()).await {
                failures.push(error.into());
            }
        }
        self.end_parked_session(thread_id);
        let stopping = match stopped {
            turns::Stopped::Live(saved) => Stopping::Live(saved),
            turns::Stopped::Idle => Stopping::Idle,
            turns::Stopped::Unsettled(settlement) => {
                match self.store().settle_run(*settlement).await {
                    Ok(_) => self.lock().settled(thread_id),
                    Err(error) => failures.push(StopFailure::Unsaved {
                        thread: thread_id.clone(),
                        source: Arc::new(error),
                    }),
                }
                Stopping::Idle
            }
        };
        self.resume_pending();
        stopping
    }

    pub fn shutdown_on_drop(&self) -> tokio_util::sync::DropGuard {
        self.inner.shutdown.clone().drop_guard()
    }

    pub async fn stopped(&self) {
        self.inner.shutdown.cancelled().await;
    }

    pub fn shutdown(&self) {
        self.inner.shutdown.cancel();
        self.inner.tasks.close();
        self.inner.residency.close();
    }

    pub async fn stop(&self, grace: std::time::Duration) {
        self.shutdown();
        let settled = async {
            self.inner.tasks.wait().await;
            self.inner.residency.closed().await;
        };
        if tokio::time::timeout(grace, settled).await.is_err() {
            tracing::warn!(
                "runs still settling after {}s; stopping anyway",
                grace.as_secs()
            );
        }
    }

    #[must_use]
    pub fn is_live(&self, thread_id: &ThreadId) -> bool {
        self.lock().contains_key(thread_id)
            || self
                .inner
                .generation
                .as_ref()
                .is_some_and(|generation| generation.owner(thread_id).is_some())
    }

    #[must_use]
    pub fn live_run(&self, thread_id: &ThreadId) -> Option<RunId> {
        self.lock().get(thread_id).map(|run| run.id.clone())
    }

    fn owned_thread_ids(&self) -> Vec<ThreadId> {
        let ids: std::collections::BTreeSet<_> = self.lock().held().cloned().collect();
        ids.into_iter().collect()
    }

    pub fn active_thread_ids(&self) -> Vec<ThreadId> {
        let mut ids: std::collections::BTreeSet<_> = self.owned_thread_ids().into_iter().collect();
        if let Some(generation) = &self.inner.generation {
            ids.extend(generation.foreign_threads());
        }
        ids.into_iter().collect()
    }

    fn route(
        &self,
        thread: &ThreadId,
    ) -> Result<Option<runtime::Member>, runtime::RegistryFileError> {
        let Some(generation) = &self.inner.generation else {
            return Ok(None);
        };
        if self.lock().holds(thread) {
            return Ok(None);
        }
        if let Some(owner) = generation.owner(thread) {
            return Ok(Some(owner));
        }
        if !generation.draining() {
            return Ok(None);
        }
        Ok(generation
            .registry()
            .active()?
            .filter(|active| active.id != generation.member().id))
    }

    pub fn local_active_count(&self) -> usize {
        self.owned_thread_ids().len()
    }

    #[must_use]
    fn live_snapshot(&self) -> (u64, Vec<Event>) {
        let (revision, mut events) = self.collect_live_snapshot(LivePreviews::All);
        sort_snapshot(&mut events);
        (revision, events)
    }

    #[expect(
        clippy::significant_drop_tightening,
        reason = "the turns stay locked so the snapshot matches its revision"
    )]
    fn collect_live_snapshot(&self, scope: LivePreviews<'_>) -> (u64, Vec<Event>) {
        let live = self.lock();
        let mut snapshot = match scope {
            LivePreviews::All => live
                .iter()
                .flat_map(|(thread_id, run)| run.previews(thread_id, scope))
                .collect(),
            LivePreviews::Conversation(thread_id) => live
                .get(thread_id)
                .into_iter()
                .flat_map(|run| run.previews(thread_id, scope))
                .collect(),
            LivePreviews::None => Vec::new(),
        };
        self.inner.side.with_suggestions(|suggestions| {
            snapshot.extend(suggestions);
            snapshot.extend(self.pending_editor_calls());
            (self.inner.store.live_revision(), snapshot)
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, turns::Turns> {
        self.inner
            .turns
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn cleanups(&self) -> std::sync::MutexGuard<'_, disk::Cleanups> {
        self.inner
            .cleanups
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    async fn settle_unsettled(&self) -> bool {
        if self.lock().unsettled().is_empty() {
            return true;
        }
        let mut settled = true;
        let mut ended = Vec::new();
        {
            let _admission = self.inner.admission.lock().await;
            let waiting = self.lock().unsettled();
            for settlement in waiting {
                let thread = settlement.run.thread_id.clone();
                let run = settlement.run.id.clone();
                if let Err(error) = self.store().settle_run(settlement).await {
                    settled = false;
                    tracing::warn!(%thread, %run, "saving the run's end failed again: {}", diagnostics::chain(&error));
                    continue;
                }
                tracing::info!(%thread, %run, "saved the run's end after an earlier failure");
                self.lock().settled(&thread);
                ended.push(thread);
            }
        }
        for thread in ended {
            self.agent_attention(&thread).await;
        }
        self.resume_pending();
        settled
    }

    fn start_dispatcher(&self) {
        let hub = self.clone();
        self.inner.tasks.spawn(async move {
            let mut unclaimed_at = None;
            let mut failures = 0_u32;
            let mut passed_at = tokio::time::Instant::now();
            loop {
                let (parked, readable) = park::until_next(&hub, unclaimed_at).await;
                let retry = async {
                    if failures == 0 && readable {
                        std::future::pending::<()>().await;
                    } else {
                        tokio::time::sleep(retry_delay(failures)).await;
                    }
                };
                let next_due = hub.lock().next_due(passed_at);
                let undeferred = async {
                    match next_due {
                        Some(until) => tokio::time::sleep_until(until).await,
                        None => std::future::pending::<()>().await,
                    }
                };
                tokio::select! {
                    biased;
                    () = hub.inner.shutdown.cancelled() => break,
                    () = hub.inner.dispatch.notified() => {},
                    () = parked => {},
                    () = retry => {},
                    () = undeferred => {},
                }
                let mut failed = !readable;
                failed |= !hub.settle_unsettled().await;
                unclaimed_at = Some(hub.store().now());
                passed_at = tokio::time::Instant::now();
                loop {
                    let _admission = hub.inner.admission.lock().await;
                    if hub.inner.shutdown.is_cancelled() {
                        return;
                    }
                    if hub
                        .inner
                        .generation
                        .as_ref()
                        .is_some_and(|generation| !generation.accepting())
                    {
                        break;
                    }
                    let mut excluded = hub.active_thread_ids();
                    excluded.extend(hub.lock().waiting(passed_at).cloned());
                    let next = match hub.store().pending_threads(1, excluded).await {
                        Ok(threads) => threads.into_iter().next(),
                        Err(error) => {
                            tracing::error!(
                                "read pending run candidates: {}",
                                diagnostics::chain(&error)
                            );
                            failed = true;
                            break;
                        }
                    };
                    let Some(thread) = next else {
                        break;
                    };
                    unclaimed_at = None;
                    match maintenance::start_work(hub.data_dir()) {
                        Ok(Some(activity)) => hub.claim(thread, activity),
                        Ok(None) => {
                            failed = true;
                            break;
                        }
                        Err(error) => {
                            tracing::error!(%thread, error = %diagnostics::chain(&error), "could not admit the next run");
                            failed = true;
                            break;
                        }
                    }
                }
                failures = if failed {
                    failures.saturating_add(1)
                } else {
                    0
                };
            }
        });
    }

    fn claim(&self, thread_id: ThreadId, activity: std::fs::File) {
        let (inbox, receiver) = mpsc::channel(64);
        let cancel = CancellationToken::new();
        let stop = turns::StopSignal::default();
        let run_id = RunId::new();
        self.lock().claim(thread_id.clone(), |retries| LiveRun {
            id: run_id.clone(),
            inbox,
            cancel: cancel.clone(),
            engine: None,
            launched: None,
            live: std::collections::BTreeMap::new(),
            foreground_bytes: 0,
            terminal_bytes: 0,
            phase: turns::Phase::Working,
            stop: stop.clone(),
            retries,
        });
        let hub = self.clone();
        let span = tracing::info_span!("run", thread = %thread_id, run = %run_id);
        let run = async move {
            let _activity = activity;
            let drove = Box::pin(run::drive(
                &hub,
                &thread_id,
                run_id.clone(),
                receiver,
                cancel.clone(),
                stop,
            ))
            .await;
            cancel.cancel();
            let status = match drove {
                Ok(run::Drove::Concluded(status)) => Some(status),
                Ok(run::Drove::Nothing) => {
                    hub.end_live(&thread_id, &run_id, turns::Ended::Settled)
                        .await;
                    None
                }
                Err(error) => {
                    let spans = diagnostics::Spans::capture();
                    tracing::error!(thread = %thread_id, run = %run_id, %spans, "run failed: {}", diagnostics::chain(&error));
                    let ended = if error.retry_later() {
                        turns::Ended::Deferred
                    } else {
                        turns::Ended::Settled
                    };
                    hub.end_live(&thread_id, &run_id, ended).await;
                    None
                }
            };
            if !hub.inner.shutdown.is_cancelled() {
                hub.resume_pending();
                hub.agent_attention(&thread_id).await;
            }
            if status == Some(artisan_api::RunStatus::Done)
                && !thread_id.is_daemon()
                && !hub.inner.shutdown.is_cancelled()
            {
                hub.after_turn(thread_id, run_id).await;
            }
        };
        self.inner
            .tasks
            .spawn(tracing::Instrument::instrument(run, span));
    }

    async fn end_live(&self, thread_id: &ThreadId, run_id: &RunId, ended: turns::Ended) {
        let _admission = self.inner.admission.lock().await;
        self.lock()
            .end(thread_id, run_id, ended, tokio::time::Instant::now());
    }

    #[must_use]
    pub fn extensions(&self) -> &Extensions {
        &self.inner.extensions
    }

    #[must_use]
    pub fn mcp(&self) -> &Mcp {
        &self.inner.mcp
    }

    async fn user_input(
        &self,
        item: &Item,
        engine: EngineId,
        parent: Option<&ThreadId>,
    ) -> Result<images::Message, InputError> {
        let ItemKind::UserMessage {
            text,
            images,
            sender,
            ..
        } = &item.kind
        else {
            unreachable!(
                "invariant: input {} of thread {} is a user message",
                item.id, item.thread_id
            );
        };
        let text = self.store().resolve_text(text).await?;
        let text = match sender {
            Some(sender) if parent == Some(&sender.thread) => text,
            Some(sender) => format!("{}\n\n{text}", sender_line(sender)),
            None => forge_engines::normalize_command(engine, &text)
                .map_err(|source| InputError::Command {
                    thread: item.thread_id.clone(),
                    item: item.id.clone(),
                    engine,
                    source,
                })?
                .unwrap_or(text),
        };
        let text = if engine != EngineId::Codex && has_mention_start(&text, '$') {
            let skills = match self.extensions().enabled_skills().await {
                Ok(skills) => skills,
                Err(error) => {
                    tracing::warn!(
                        thread = %item.thread_id,
                        item = %item.id,
                        "listing the skills for the message's mentions: {}", diagnostics::chain(&error)
                    );
                    Vec::new()
                }
            };
            forge_engines::with_skill_mentions(engine, text, &skills)
        } else {
            text
        };
        let text = if has_mention_start(&text, '@') {
            match self.store().thread_titles(Some(&text)).await {
                Ok(threads) => forge_engines::with_thread_mentions(text, &threads),
                Err(error) => {
                    tracing::warn!(
                        thread = %item.thread_id,
                        item = %item.id,
                        "listing the threads for the message's mentions: {}", diagnostics::chain(&error)
                    );
                    text
                }
            }
        } else {
            text
        };
        let stored = self.store().input_image_paths(images.clone()).await?;
        Ok(images::Message::new(item.id.clone(), text, stored))
    }

    #[expect(
        clippy::significant_drop_tightening,
        reason = "published under the lock, so updates reach clients in the order they were recorded"
    )]
    fn publish_live(
        &self,
        thread_id: &ThreadId,
        target: LiveTarget,
        mut text: String,
        mut append: bool,
    ) {
        let mut live = self.lock();
        let Some(run) = live.get_mut(thread_id) else {
            return;
        };
        let admitting = !run.live.contains_key(&target);
        if admitting && run.live.len() >= LIVE_TARGETS {
            return;
        }
        let is_terminal = terminal(&target);
        let limit = if is_terminal {
            let share = run.terminal_share(admitting);
            run.shrink_terminals(share);
            share
        } else {
            let before = run
                .live
                .get(&target)
                .map_or(0, |preview| preview.text.len());
            LIVE_TARGET_BYTES.min(
                LIVE_FOREGROUND_BYTES.saturating_sub(run.foreground_bytes.saturating_sub(before)),
            )
        };
        let preview = run.live.entry(target.clone()).or_default();
        let incoming_bytes = text.len() as u64;
        preview.coverage.total = if append {
            preview.coverage.total.saturating_add(incoming_bytes)
        } else {
            incoming_bytes
        };
        if !append {
            preview.coverage.start = 0;
        }
        let buffer = &mut preview.text;
        let before = buffer.len();
        if append && before + text.len() <= limit {
            buffer.push_str(&text);
        } else if append && is_terminal {
            let window = limit / 2;
            if text.len() >= window {
                keep_newest(&mut text, window);
                buffer.clone_from(&text);
            } else {
                keep_newest(buffer, window - text.len());
                buffer.push_str(&text);
                text.clone_from(buffer);
            }
            preview.coverage.start = preview.coverage.total.saturating_sub(buffer.len() as u64);
            append = false;
        } else {
            let available = if append {
                limit.saturating_sub(before)
            } else {
                limit
            };
            let mut end = text.len().min(available);
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            text.truncate(end);
            if append {
                buffer.push_str(&text);
            } else {
                buffer.clone_from(&text);
            }
        }
        let after = buffer.len();
        let coverage = preview.coverage;
        run.release(&target, before);
        run.hold(&target, after);
        if text.capacity() > LIVE_TARGET_BYTES * 2 {
            text.shrink_to_fit();
        }
        self.inner.store.publish_live(Event::Live {
            thread_id: thread_id.clone(),
            target,
            text,
            append,
            coverage,
        });
    }

    fn live_has_room(&self, thread_id: &ThreadId) -> bool {
        self.lock()
            .get(thread_id)
            .is_some_and(|run| run.live.len() < LIVE_TARGETS)
    }

    fn clear_live(&self, thread_id: &ThreadId, target: LiveTarget) {
        let shown = self
            .lock()
            .get(thread_id)
            .and_then(|run| run.live.get(&target))
            .is_some_and(|preview| !preview.text.is_empty());
        if shown {
            self.publish_live(thread_id, target, String::new(), false);
        }
    }

    fn forget_live(&self, thread_id: &ThreadId, target: &LiveTarget) {
        if let Some(run) = self.lock().get_mut(thread_id)
            && let Some(preview) = run.live.remove(target)
        {
            run.release(target, preview.text.len());
        }
    }

    fn forward_engine_status(&self) {
        let mut statuses = self.inner.engines.subscribe();
        let engines = self.inner.engines.clone();
        let store = self.inner.store.clone();
        let stop = self.inner.shutdown.clone();
        self.inner.tasks.spawn(async move {
            let mut last_usage: HashMap<EngineId, Option<artisan_api::UsageLimits>> =
                HashMap::new();
            loop {
                let received = tokio::select! {
                    () = stop.cancelled() => break,
                    received = statuses.recv() => received,
                };
                match received {
                    Ok(forge_engines::EngineChange::Full(status)) => {
                        last_usage.insert(status.engine, status.usage.clone());
                        store.publish_live(Event::Engine {
                            status,
                            revision: Some(engines.revision()),
                        });
                    }
                    Ok(forge_engines::EngineChange::Install { engine, install }) => {
                        store.publish_live(Event::EngineInstall {
                            engine,
                            install,
                            revision: Some(engines.revision()),
                        });
                    }
                    Ok(forge_engines::EngineChange::Usage { engine, usage }) => {
                        if last_usage
                            .get(&engine)
                            .map_or_else(|| usage.is_none(), |known| *known == usage)
                        {
                            continue;
                        }
                        last_usage.insert(engine, usage.clone());
                        store.publish_live(Event::EngineUsage {
                            engine,
                            usage,
                            revision: Some(engines.revision()),
                        });
                    }
                    Ok(forge_engines::EngineChange::Discovery { engine, discovery }) => {
                        store.publish_live(Event::EngineDiscovery {
                            engine,
                            discovery,
                            revision: Some(engines.revision()),
                        });
                    }
                    Ok(forge_engines::EngineChange::SignIn { engine, sign_in }) => {
                        store.publish_live(Event::EngineSignIn {
                            engine,
                            sign_in,
                            revision: Some(engines.revision()),
                        });
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(missed)) => {
                        tracing::debug!(
                            missed,
                            "engine statuses lagged; publishing every engine's current one"
                        );
                        let revision = Some(engines.revision());
                        for engine in EngineId::ALL {
                            let status = engines.status(engine);
                            last_usage.insert(engine, status.usage.clone());
                            store.publish_live(Event::Engine { status, revision });
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        });
    }
}

#[cfg(test)]
#[path = "../tests/lib/unit.rs"]
mod tests;

fn has_mention_start(text: &str, sigil: char) -> bool {
    text.match_indices(sigil).any(|(start, _)| {
        let (before, rest) = text.split_at(start);
        before.chars().next_back().is_none_or(char::is_whitespace)
            && rest.chars().nth(1).is_some_and(|c| !c.is_whitespace())
    })
}

fn sender_line(sender: &artisan_api::Sender) -> String {
    let title = sender
        .title
        .as_deref()
        .map_or_default(|title| format!(" \"{title}\""));
    let thread = match &sender.machine {
        None => format!("thread{title} ({})", sender.thread),
        Some(machine) => format!(
            "thread{title} on {} (artisan://thread/{}/{})",
            machine.label, machine.id, sender.thread
        ),
    };
    format!(
        "[A {} agent in the Artisan {thread} sent this message, not the user.]",
        sender.engine.display_name(),
    )
}

fn sort_snapshot(snapshot: &mut [Event]) {
    snapshot.sort_by(|left, right| snapshot_key(left).cmp(&snapshot_key(right)));
}

fn snapshot_key(event: &Event) -> (Option<&ThreadId>, Option<&LiveTarget>, Option<&str>) {
    match event {
        Event::Live {
            thread_id, target, ..
        } => (Some(thread_id), Some(target), None),
        Event::EditorCall { id, .. } => (None, None, Some(id)),
        Event::Hello { .. }
        | Event::Project { .. }
        | Event::Thread { .. }
        | Event::ThreadRemoved { .. }
        | Event::Item { .. }
        | Event::Run { .. }
        | Event::RunUsage { .. }
        | Event::ItemState { .. }
        | Event::Setting { .. }
        | Event::Suggestion { .. }
        | Event::Engine { .. }
        | Event::EngineInstall { .. }
        | Event::EngineUsage { .. }
        | Event::EngineDiscovery { .. }
        | Event::EngineSignIn { .. }
        | Event::Browsers { .. }
        | Event::Activity { .. }
        | Event::SettledThreads { .. }
        | Event::Reset => (event.thread_id(), None, None),
    }
}
