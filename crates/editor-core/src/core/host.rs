mod browsers;
mod database_rollback;
mod expected;
mod forge_update;
mod images;
mod overlay;
mod pages;
pub use browsers::{BrowserPairing, BrowserRemoval, ForgeLocation};
pub use images::{BlobImage, BlobImages, BlobView, ImageSurface};
pub(in crate::core) mod preferences;
mod project_icons;
mod sending;
mod sent_runs;
mod settings;
use settings::StageId;
pub use settings::{
    DEFAULT_ENGINE_CONFIG_KEY, HostSettingError, HostSettings, HostSwitch, MCP_SERVERS_KEY,
    McpServersError, Restaged, Staging,
};
mod snapshot;
pub mod stopping;
mod wsl;
pub use database_rollback::RollbackNotice;
pub use forge_update::ForgeUpdate;
pub use overlay::{EditReport, EditThreadError, PostGate, ThreadEdit};
pub use pages::{LoadThreadError, ThreadPage, ThreadPageDirection, ThreadUnavailable};
pub use sending::{HandBack, LocalSend, NewThread, SendAttempt, SendReceipt, SendSettlement};
pub use snapshot::ThreadSnapshot;
pub use wsl::{Outage, WslMachine, WslRecovery, WslStatus};

use crate::core::runtime::AbortOnDropHandle;
use crate::core::{
    ForgeClient,
    connection::{self, ConnectionStatus, Update},
    delivery::{AdmissionOrder, Delivery},
    hosts::HostId,
};
use artisan_api::{
    Account, EngineId, EngineStatus, Event, Item, ItemId, LiveCoverage, LiveTarget, Project,
    ProjectId, Run, Status, Thread, ThreadId,
};
use ropey::Rope;
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet, HashMap, VecDeque},
    num::NonZeroUsize,
    rc::{Rc, Weak},
    sync::Arc,
};
use tokio::sync::{Notify, watch};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct HostInstance(u64);

#[derive(Debug, Clone)]
pub struct ScopedSourceProvider {
    host: HostId,
    instance: HostInstance,
    client: ForgeClient,
    authority: Weak<()>,
}

impl ScopedSourceProvider {
    pub fn client(&self) -> Option<ForgeClient> {
        let _authority = self.authority.upgrade()?;
        Some(self.client.clone())
    }

    pub fn host(&self) -> &HostId {
        &self.host
    }
    pub fn instance(&self) -> HostInstance {
        self.instance
    }
    pub fn is_available(&self) -> bool {
        self.authority.strong_count() != 0
    }
    pub fn index_range(
        &self,
        source: artisan_api::ContentRef,
        format: artisan_api::SourceIndexFormat,
        offset: Option<u64>,
        limit: u32,
    ) -> Option<
        crate::core::runtime::BoxFuture<
            'static,
            Result<artisan_api::SourceIndexRange, crate::core::client::RangeError>,
        >,
    > {
        let _authority = self.authority.upgrade()?;
        let client = self.client.clone();
        Some(Box::pin(async move {
            client
                .source_index_range(&source, format, offset, limit)
                .await
        }))
    }
    pub fn content_range(
        &self,
        source: artisan_api::ContentRef,
        offset: u64,
        limit: u32,
    ) -> Option<
        crate::core::runtime::BoxFuture<
            'static,
            Result<artisan_api::ContentRange, crate::core::client::RangeError>,
        >,
    > {
        let _authority = self.authority.upgrade()?;
        let client = self.client.clone();
        Some(Box::pin(async move {
            client.content_range(&source, offset, limit).await
        }))
    }
}

static NEXT_HOST_INSTANCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

#[derive(Debug, Clone)]
pub struct LiveSnapshot {
    pub epoch: u64,
    pub text: Arc<Rope>,
    pub coverage: LiveCoverage,
}

#[derive(Clone, Debug)]
pub enum HostEvent {
    Reset,
    ImagesChanged,
    EngineInstall {
        engine: EngineId,
    },
    ThreadSummaryChanged {
        thread_id: ThreadId,
    },
    Changed,
    WslDistro {
        distro: String,
    },
    ThreadChanged {
        thread_id: ThreadId,
    },
    Item(Arc<Item>),
    Live {
        thread_id: ThreadId,
        target: LiveTarget,
    },
    EditorCall {
        id: String,
        call: artisan_api::EditorCall,
    },
    Snapshot(Arc<ThreadSnapshot>),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Attention {
    pub questions: usize,
    pub stopped: usize,
}
impl std::ops::Add for Attention {
    type Output = Self;
    fn add(self, rhs: Self) -> Self {
        Self {
            questions: self.questions + rhs.questions,
            stopped: self.stopped + rhs.stopped,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Badge {
    Questions(usize),
    Stopped(usize),
}

impl Attention {
    pub fn badge(self) -> Option<Badge> {
        match (self.questions, self.stopped) {
            (0, 0) => None,
            (0, stopped) => Some(Badge::Stopped(stopped)),
            (questions, _) => Some(Badge::Questions(questions)),
        }
    }
}

#[derive(Debug, Default)]
pub struct ThreadSummary {
    pub value: Option<Arc<artisan_api::InspectorSummary>>,
    pub loading: bool,
    pub error: Option<crate::core::Problem>,
}

#[derive(Debug, Default)]
struct SummaryLoad {
    view: ThreadSummary,
    minimum_revision: artisan_api::Seq,
    dirty: bool,
    task: Option<AbortOnDropHandle<()>>,
    generation: u64,
}

struct ObservedSummary {
    thread: ThreadId,
    state: SummaryLoad,
}

struct RepositoryEntry {
    value: Option<artisan_api::ProjectRepository>,
    checked: web_time::Instant,
    failed: bool,
}

#[derive(Debug, Default)]
pub struct ProjectionLoad {
    pub loading: bool,
    pub error: Option<crate::core::Problem>,
}

#[derive(Debug, Default)]
struct Projection {
    view: ProjectionLoad,
    _task: Option<AbortOnDropHandle<()>>,
    generation: u64,
}

impl Projection {
    fn loading(generation: u64, task: Option<AbortOnDropHandle<()>>) -> Self {
        Self {
            view: ProjectionLoad {
                loading: true,
                error: None,
            },
            _task: task,
            generation,
        }
    }
}

pub(super) enum HostMessage {
    Update(Update),
    Completion(Box<HostCompletion>),
}

impl HostMessage {
    fn completion(completion: HostCompletion) -> Self {
        Self::Completion(Box::new(completion))
    }
}

pub(super) enum HostCompletion {
    SendSettled(SendAttempt, SendSettlement),
    SettingReleased(String, StageId),
    DecodedImage(
        images::BlobRequest,
        u64,
        Result<Arc<aqua::images::ImageHandle>, String>,
    ),
    ProjectIcon(
        ProjectId,
        u64,
        Result<Option<artisan_api::BlobHash>, crate::core::client::CallError>,
    ),
    Image(
        images::BlobRequest,
        u64,
        Result<Vec<u8>, crate::core::client::CallError>,
    ),
    Preference(
        u64,
        preferences::Choice,
        preferences::Preference,
        Result<(), crate::core::client::CallError>,
    ),
    WslProbe(
        u64,
        wsl::WslTarget,
        Result<crate::core::hosts::WslProbe, crate::core::hosts::WslStateError>,
    ),
    WslStarted(String, Result<(), crate::core::hosts::RecoverWslError>),
    RollbackDismissed(Result<(), crate::core::client::CallError>),
    ForgeUpdate(Result<(), crate::core::client::CallError>),
    ThreadPage {
        archived: bool,
        direction: ThreadPageDirection,
        started_seq: artisan_api::Seq,
        generation: u64,
        result: Result<artisan_api::ThreadsPage, crate::core::client::CallError>,
    },
    ThreadLookup(
        ThreadId,
        u64,
        Result<Thread, crate::core::client::CallError>,
    ),
    ThreadEdit(
        ThreadId,
        overlay::EditTicket,
        Result<Thread, crate::core::client::CallError>,
    ),
    Summary(
        ThreadId,
        u64,
        artisan_api::Seq,
        Result<artisan_api::InspectorSummary, crate::core::client::CallError>,
    ),
    Prompt(
        u64,
        Result<artisan_api::GlobalPrompt, crate::core::client::CallError>,
    ),
    Catalog(
        u64,
        Result<Vec<artisan_api::CatalogSkill>, crate::core::client::CallError>,
    ),
    EngineModels(
        u64,
        Result<Vec<EngineStatus>, crate::core::client::CallError>,
    ),
    EngineCommands(
        EngineId,
        u64,
        Result<Vec<artisan_api::SlashCommand>, crate::core::client::CallError>,
    ),
    Repository(
        ProjectId,
        u64,
        Result<Option<artisan_api::ProjectRepository>, crate::core::client::CallError>,
    ),
    BrowserPairCode(
        u64,
        Result<artisan_api::BrowserPairCode, crate::core::client::CallError>,
    ),
    BrowserPairCodeExpired(u64),
    BrowserRemoved(
        artisan_api::BrowserId,
        u64,
        Result<(), crate::core::client::CallError>,
    ),
}

#[derive(Clone)]
struct HostEffects {
    queue: crate::core::store::Effects,
    id: HostId,
    instance: HostInstance,
}
impl HostEffects {
    fn new(id: HostId, queue: crate::core::store::Effects) -> Self {
        Self {
            queue,
            id,
            instance: HostInstance(
                NEXT_HOST_INSTANCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            ),
        }
    }

    fn push(&self, event: HostEvent) {
        self.queue.host(&self.id, self.instance, event);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CatalogMark {
    revision: u64,
    read: CatalogRead,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct CatalogRead(u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Adoption {
    Adopted,
    Overtaken,
    Older,
}

#[derive(Debug, Default)]
enum SkillCatalog {
    #[default]
    Absent,
    Fresh {
        skills: Arc<[artisan_api::CatalogSkill]>,
        read: CatalogRead,
    },
    Stale(Arc<[artisan_api::CatalogSkill]>),
}

pub struct HostData {
    instance: HostInstance,
    source_authority: RefCell<Rc<()>>,
    pub(crate) reported_live: bool,
    pub id: HostId,
    pub name: String,
    pub client: ForgeClient,
    pub status: ConnectionStatus,
    notifications: connection::NotificationSource,
    pub forge_version: Option<String>,
    pub desktop: artisan_api::desktop::Support,
    pub desktop_place: artisan_api::desktop::shared::Place,
    checkpoint: snapshot::Checkpoint,
    activity: Option<artisan_api::Activity>,
    pub platform: artisan_api::platform::Platform,
    rollback_notice: RollbackNotice,
    forge_update: ForgeUpdate,
    pub projects: BTreeMap<ProjectId, Project>,
    pub threads: HashMap<ThreadId, Thread>,
    pub runs: HashMap<ThreadId, Run>,
    stopping: HashMap<ThreadId, stopping::Stopping>,
    pub settings: HostSettings,
    pub engines: BTreeMap<EngineId, EngineStatus>,
    engine_models_load: Option<(u64, AbortOnDropHandle<()>)>,
    engine_commands_reads: HashMap<EngineId, (u64, AbortOnDropHandle<()>)>,
    engine_load_generation: u64,
    browsers: browsers::BrowserPanel,
    account: Option<Account>,
    pub global_prompt: Option<Arc<artisan_api::GlobalPrompt>>,
    prompt_load: Projection,
    catalog_load: Projection,
    projection_generation: u64,
    pending_events: HostEffects,
    prompt_revision: u64,
    catalog_revision: u64,
    skill_catalog: SkillCatalog,
    waiting: HashMap<ThreadId, BTreeSet<ItemId>>,
    turn_holders: HashMap<ThreadId, BTreeSet<ItemId>>,
    thread_pages: pages::ThreadPages,
    thread_overlay: overlay::ThreadOverlay,
    expected: expected::ExpectedThreads,
    sends: sending::Sends,
    preferences: preferences::Preferences,
    sent_runs: sent_runs::SentRuns,
    images: images::ImageCache,
    project_icons: project_icons::ProjectIcons,
    read_observed: Option<artisan_api::Seq>,
    pub wsl: Option<WslStatus>,
    wsl_target: wsl::WslTarget,
    wsl_probe: Option<AbortOnDropHandle<()>>,
    wsl_start: Option<AbortOnDropHandle<()>>,
    wsl_awake: Option<Box<dyn crate::core::wsl::WslAwake>>,
    wsl_control: crate::core::wsl::Wsl,
    wsl_generation: u64,
    wsl_attempted: Option<web_time::Instant>,
    remote: bool,
    last_fault: Option<crate::core::client::ForgeFault>,
    live: HashMap<ThreadId, HashMap<LiveTarget, LiveSnapshot>>,
    live_streams: u64,
    suggestions: HashMap<ThreadId, String>,
    observed: watch::Sender<Option<ThreadId>>,
    demand: watch::Sender<connection::Subscription>,
    permission_written: watch::Sender<BTreeMap<ThreadId, u64>>,
    permission_queue: HashMap<ThreadId, VecDeque<u64>>,
    permission_serial: u64,
    summary: Option<ObservedSummary>,
    summary_generation: u64,
    retry: Arc<Notify>,
    delivery: Delivery<HostMessage>,
    connection: AbortOnDropHandle<()>,
    repositories: HashMap<ProjectId, RepositoryEntry>,
    repository_reads: HashMap<ProjectId, (u64, AbortOnDropHandle<()>)>,
    repository_order: VecDeque<ProjectId>,
    repository_generation: u64,
    clock: crate::core::clock::Clock,
}

impl HostData {
    pub(crate) fn source_provider(&self) -> ScopedSourceProvider {
        ScopedSourceProvider {
            host: self.id.clone(),
            instance: self.instance,
            client: self.client.clone(),
            authority: Rc::downgrade(&self.source_authority.borrow()),
        }
    }
    pub(crate) fn revoke_source_providers(&self) {
        *self.source_authority.borrow_mut() = Rc::new(());
    }
    #[must_use]
    pub const fn has_cached_workspace(&self) -> bool {
        self.checkpoint.loaded() || self.forge_version.is_some()
    }
    pub(crate) fn new(
        config: &crate::core::HostConfig,
        snapshot: ThreadSnapshot,
        client: ForgeClient,
        wake: aqua::mailbox::Sender<()>,
        order: AdmissionOrder,
        effects: crate::core::store::Effects,
        services: &crate::core::services::Services,
    ) -> Self {
        let id = config.id.clone();
        let delivery = Delivery::with_order(
            NonZeroUsize::new(64).expect("invariant: the host delivery capacity is non-zero"),
            wake,
            order,
        );
        let retry = Arc::new(Notify::new());
        let (observed, observation) = watch::channel(None);
        let (demand, requested) =
            watch::channel(connection::Subscription::new(connection::Demand::Paused));
        let connection = connection::follow(
            &id,
            client.clone(),
            delivery.sender().map(HostMessage::Update),
            Arc::clone(&retry),
            observation,
            requested,
            connection::Cursor::restored(snapshot.cursor(), services.background.clone()),
        );
        let pending_events = HostEffects::new(id.clone(), effects);
        let settings = HostSettings::new(id.clone());
        let mut host = Self {
            instance: pending_events.instance,
            source_authority: RefCell::new(Rc::new(())),
            reported_live: false,
            id,
            name: config.name.clone(),
            client,
            status: ConnectionStatus::Connecting,
            notifications: connection::NotificationSource::Editor,
            forge_version: None,
            desktop: artisan_api::desktop::Support::Unreported,
            desktop_place: artisan_api::desktop::shared::Place::Unreported,
            checkpoint: snapshot::Checkpoint::Empty,
            activity: None,
            platform: artisan_api::platform::Platform::Unreported,
            rollback_notice: RollbackNotice::Hidden,
            forge_update: ForgeUpdate::Idle,
            projects: BTreeMap::new(),
            threads: HashMap::new(),
            runs: HashMap::new(),
            stopping: HashMap::new(),
            settings,
            engines: BTreeMap::new(),
            engine_models_load: None,
            engine_commands_reads: HashMap::new(),
            engine_load_generation: 0,
            browsers: browsers::BrowserPanel::default(),
            account: None,
            global_prompt: None,
            prompt_load: Projection::default(),
            catalog_load: Projection::default(),
            projection_generation: 0,
            pending_events,
            prompt_revision: 0,
            catalog_revision: 0,
            skill_catalog: SkillCatalog::Absent,
            waiting: HashMap::new(),
            turn_holders: HashMap::new(),
            thread_pages: pages::ThreadPages::default(),
            thread_overlay: overlay::ThreadOverlay::default(),
            expected: expected::ExpectedThreads::default(),
            sends: sending::Sends::default(),
            preferences: preferences::Preferences::default(),
            sent_runs: sent_runs::SentRuns::default(),
            images: images::ImageCache::default(),
            project_icons: project_icons::ProjectIcons::default(),
            read_observed: None,
            wsl: None,
            wsl_target: wsl::WslTarget::None,
            wsl_probe: None,
            wsl_start: None,
            wsl_awake: None,
            wsl_control: services.wsl.clone(),
            wsl_generation: 0,
            wsl_attempted: None,
            remote: false,
            last_fault: None,
            live: HashMap::new(),
            live_streams: 0,
            suggestions: HashMap::new(),
            observed,
            demand,
            permission_written: watch::Sender::new(BTreeMap::new()),
            permission_queue: HashMap::new(),
            permission_serial: 0,
            summary: None,
            summary_generation: 0,
            retry,
            delivery,
            connection,
            repositories: HashMap::new(),
            repository_reads: HashMap::new(),
            repository_order: VecDeque::new(),
            repository_generation: 0,
            clock: services.clock.clone(),
        };
        host.restore_snapshot(snapshot);
        host
    }
    pub fn instance(&self) -> HostInstance {
        self.instance
    }

    pub fn is_working(&self, thread: &ThreadId) -> bool {
        self.has_live_run(thread) || self.has_background_work(thread)
    }
    pub fn has_live_run(&self, thread: &ThreadId) -> bool {
        self.runs
            .get(thread)
            .is_some_and(|run| run.status().is_live())
    }
    pub fn has_background_work(&self, thread: &ThreadId) -> bool {
        self.threads
            .get(thread)
            .is_some_and(|thread| thread.background_work)
    }
    pub fn can_continue(&self, thread: &ThreadId) -> bool {
        self.runs
            .get(thread)
            .is_some_and(|run| run.status().is_stopped())
    }
    pub fn is_waiting(&self, thread: &ThreadId) -> bool {
        self.waiting
            .get(thread)
            .is_some_and(|items| !items.is_empty())
    }
    pub fn daemon_catalog(
        &self,
        role: artisan_api::daemon::Role,
        now: artisan_api::Timestamp,
    ) -> artisan_api::daemon::Catalog<'_> {
        let engines = EngineId::ALL
            .into_iter()
            .filter_map(|id| self.engines.get(&id))
            .filter(|status| {
                let key = status.engine.enabled_setting();
                artisan_api::switch_decl(key).switch(self.setting(key)).on()
            })
            .collect();
        artisan_api::daemon::Catalog::for_request(
            engines,
            self.settings.daemon_board(),
            self.settings.daemon_profile(),
            now,
            role.background(),
            false,
        )
    }

    pub fn can_open_conversation(&self, chat: &ThreadId) -> bool {
        self.threads.contains_key(chat)
            || self.is_live() && self.settings.daemon_board().activation != 0
    }

    pub fn pending_worker(&self, conversation: &ThreadId) -> Option<&Thread> {
        self.waiting
            .iter()
            .filter(|(_, items)| !items.is_empty())
            .filter_map(|(id, _)| self.threads.get(id))
            .filter(|thread| {
                !thread.archived
                    && (thread.parent_thread_id.as_ref() == Some(conversation)
                        || thread.delegated_to(conversation))
            })
            .min_by_key(|thread| thread.activity_at)
    }

    pub fn steer_interrupts(&self, thread: &ThreadId) -> bool {
        !thread.is_daemon()
            && self
                .runs
                .get(thread)
                .is_some_and(|run| run.status().is_live() && run.engine == EngineId::Claude)
            && self
                .turn_holders
                .get(thread)
                .is_some_and(|tools| !tools.is_empty())
    }
    pub fn sends_notifications(&self) -> bool {
        self.is_live() && self.notifications == connection::NotificationSource::Forge
    }
    pub fn is_live(&self) -> bool {
        self.status == ConnectionStatus::Live
    }
    pub fn setting(&self, key: &str) -> Option<&serde_json::Value> {
        self.settings.get(key)
    }
    pub fn switch(&self, switch: HostSwitch) -> bool {
        self.settings.switch(switch)
    }
    pub fn mcp_servers(&self) -> Result<&[artisan_api::McpServer], &McpServersError> {
        self.settings.mcp_servers()
    }
    pub(crate) fn close(self) {
        self.connection.abort();
        self.client.close_relay();
    }
    pub(super) fn set_demand(&self, demand: connection::Demand) {
        let previous = self.demand.borrow().demand;
        if previous == demand {
            return;
        }
        if demand.stopped() {
            self.client.close_relay();
        } else if previous.active() != demand.active() || previous.stopped() {
            self.client
                .route_demand(demand.active(), Arc::clone(&self.retry));
        }
        self.demand
            .send_modify(|subscription| subscription.change(demand));
    }
    pub(crate) fn retry_now(&self) {
        if self
            .client
            .relay()
            .is_none_or(|relay| !relay.redial_blocked())
        {
            self.retry.notify_one();
        }
    }
    pub(crate) fn retry_manually(&self) {
        if let Some(relay) = self.client.relay() {
            relay.allow_manual_retry();
        }
        self.retry.notify_one();
    }
    pub const fn fleet_activity(&self) -> Option<artisan_api::Activity> {
        self.activity
    }
    #[must_use]
    pub fn attention(&self) -> Attention {
        if let Some(activity) = self.activity {
            return Attention {
                questions: activity.questions,
                stopped: activity.stopped,
            };
        }
        self.threads
            .values()
            .filter(|thread| {
                !thread.archived
                    && thread.parent_thread_id.is_none()
                    && self.projects.contains_key(&thread.project_id)
            })
            .map(|thread| self.thread_attention(thread))
            .fold(Attention::default(), std::ops::Add::add)
    }
    fn thread_attention(&self, thread: &Thread) -> Attention {
        let settled = thread.settled_seq > 0 && thread.settled_seq >= thread.activity_seq;
        let questions = self.waiting.get(&thread.id).map_or(0, BTreeSet::len);
        if questions > 0 {
            Attention {
                questions,
                stopped: 0,
            }
        } else if !self.is_working(&thread.id)
            && thread.parked_until.is_none()
            && thread.is_unread()
            && !settled
        {
            Attention {
                questions: 0,
                stopped: 1,
            }
        } else {
            Attention::default()
        }
    }
    pub fn observe_thread(&mut self, thread: Option<ThreadId>) {
        if *self.observed.borrow() != thread {
            let left = self.observed.borrow().clone();
            if let Some(left) = left {
                self.leave_failed_creation(&left);
            }
            self.live.retain(|id, _| Some(id) == thread.as_ref());
            self.observed.send_replace(thread);
            self.read_observed = None;
            self.reset_thread_summary();
        }
    }
    pub fn suggestion(&self, thread: &ThreadId) -> Option<&str> {
        self.suggestions.get(thread).map(String::as_str)
    }
    pub fn live_snapshot(&self, thread: &ThreadId, target: &LiveTarget) -> Option<LiveSnapshot> {
        self.live.get(thread)?.get(target).cloned()
    }
    pub fn live_targets(
        &self,
        thread: &ThreadId,
    ) -> impl Iterator<Item = (&LiveTarget, &LiveSnapshot)> {
        self.live.get(thread).into_iter().flatten()
    }
    pub fn stop_optimistically(&mut self, thread: &ThreadId) {
        let Some(run) = self.runs.get_mut(thread) else {
            return;
        };
        let Some(stopping) = stopping::Stopping::begin(run, artisan_api::now()) else {
            return;
        };
        self.stopping.insert(thread.clone(), stopping);
        self.pending_events.push(HostEvent::ThreadChanged {
            thread_id: thread.clone(),
        });
        self.pending_events.push(HostEvent::Changed);
    }

    pub fn stop_failed(&mut self, thread: &ThreadId) {
        let Some(stopping) = self.stopping.remove(thread) else {
            return;
        };
        if let Some(run) = self.runs.get_mut(thread) {
            stopping.revert(run);
        }
        self.pending_events.push(HostEvent::ThreadChanged {
            thread_id: thread.clone(),
        });
        self.pending_events.push(HostEvent::Changed);
    }

    fn remember_run(&mut self, run: Run) -> bool {
        let thread = run.thread_id.clone();
        if self.is_deleted(&thread) {
            return false;
        }
        let stale = self.runs.get(&thread).is_some_and(|known| {
            if known.id == run.id {
                known.seq > run.seq
            } else {
                known.started_at > run.started_at
            }
        });
        if stale {
            return false;
        }
        let run = match self.stopping.get(&thread).cloned() {
            Some(stopping) => match stopping.hold(run) {
                stopping::Held::Stopping(held) => held,
                stopping::Held::Settled(settled) => {
                    self.stopping.remove(&thread);
                    settled
                }
                stopping::Held::Other(other) => {
                    self.stopping.remove(&thread);
                    other
                }
            },
            None => run,
        };
        self.sent_runs.saw(&run);
        self.runs.insert(thread, run);
        true
    }

    pub fn adopt_runs(&mut self, runs: &[Run]) {
        let mut changed = false;
        for run in runs {
            let previous = self.runs.get(&run.thread_id).cloned();
            if self.remember_run(run.clone()) && previous.as_ref() != self.runs.get(&run.thread_id)
            {
                self.pending_events.push(HostEvent::ThreadChanged {
                    thread_id: run.thread_id.clone(),
                });
                changed = true;
            }
        }
        if changed {
            self.pending_events.push(HostEvent::Changed);
        }
    }
    #[must_use]
    pub fn skill_catalog(&self) -> Option<&Arc<[artisan_api::CatalogSkill]>> {
        match &self.skill_catalog {
            SkillCatalog::Absent => None,
            SkillCatalog::Fresh { skills, .. } | SkillCatalog::Stale(skills) => Some(skills),
        }
    }

    #[must_use]
    pub const fn fresh_catalog_read(&self) -> Option<CatalogRead> {
        match &self.skill_catalog {
            SkillCatalog::Fresh { read, .. } => Some(*read),
            SkillCatalog::Absent | SkillCatalog::Stale(_) => None,
        }
    }

    #[must_use]
    pub const fn catalog_reads_issued(&self) -> CatalogRead {
        CatalogRead(self.projection_generation)
    }

    #[must_use]
    pub const fn catalog_mark(&self) -> CatalogMark {
        CatalogMark {
            revision: self.catalog_revision,
            read: self.catalog_reads_issued(),
        }
    }

    pub fn adopt_skill_catalog(
        &mut self,
        catalog: Vec<artisan_api::CatalogSkill>,
        mark: CatalogMark,
    ) -> Adoption {
        if mark.revision != self.catalog_revision {
            return Adoption::Overtaken;
        }
        if self
            .fresh_catalog_read()
            .is_some_and(|applied| applied > mark.read)
        {
            return Adoption::Older;
        }
        self.catalog_load = Projection::default();
        self.skill_catalog = SkillCatalog::Fresh {
            skills: Arc::from(catalog),
            read: mark.read,
        };
        self.pending_events.push(HostEvent::Changed);
        Adoption::Adopted
    }

    pub fn refresh_skill_catalog(&mut self) {
        self.catalog_load = Projection::default();
        self.catalog_revision = self.catalog_revision.saturating_add(1);
        self.skill_catalog = match std::mem::take(&mut self.skill_catalog) {
            SkillCatalog::Absent => SkillCatalog::Absent,
            SkillCatalog::Fresh { skills, .. } | SkillCatalog::Stale(skills) => {
                SkillCatalog::Stale(skills)
            }
        };
    }
    fn invalidate_prompt(&mut self) {
        self.prompt_load = Projection::default();
        self.global_prompt = None;
        self.prompt_revision = self.prompt_revision.saturating_add(1);
    }
    pub fn remember_prompt(&mut self, prompt: artisan_api::GlobalPrompt) -> bool {
        let expected = self
            .settings
            .get("global_prompt_version")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0);
        if prompt.version < expected {
            return false;
        }
        self.prompt_load = Projection::default();
        self.global_prompt = Some(Arc::new(prompt));
        self.pending_events.push(HostEvent::Changed);
        true
    }
    pub fn acknowledge_read(&mut self, thread: &ThreadId, observed_seq: artisan_api::Seq) {
        if self.observed.borrow().as_ref() != Some(thread) {
            return;
        }
        let Some(summary) = self.threads.get(thread) else {
            return;
        };
        let seq = observed_seq.min(summary.activity_seq);
        if self.read_observed.is_some_and(|previous| seq <= previous) {
            return;
        }
        if !self.reads_pending(thread) && self.read_lanes_full() {
            return;
        }
        self.read_observed = Some(seq);
        if seq <= summary.read_seq && !summary.marked_unread {
            return;
        }
        self.acknowledge(thread, seq);
    }

    #[must_use]
    pub fn has_requests_in_flight(&self) -> bool {
        self.thread_overlay.editing()
            || !self.repository_reads.is_empty()
            || self.project_icons_reading()
    }

    pub fn thread_summary(&self, thread: &ThreadId) -> Option<&ThreadSummary> {
        self.summary
            .as_ref()
            .filter(|summary| &summary.thread == thread)
            .map(|summary| &summary.state.view)
    }

    pub fn load_thread_summary(&mut self, thread: &ThreadId, retry: bool) {
        if !self.is_live() {
            return;
        }
        let Some(summary) = self
            .summary
            .as_mut()
            .filter(|summary| &summary.thread == thread)
        else {
            return;
        };
        let state = &mut summary.state;
        if state.view.loading
            || (!retry
                && (state.view.error.is_some() || (!state.dirty && state.view.value.is_some())))
        {
            return;
        }
        state.view.loading = true;
        state.view.error = None;
        let minimum = state.minimum_revision;
        let previous = state.view.value.clone();
        self.summary_generation = self.summary_generation.wrapping_add(1);
        let generation = self.summary_generation;
        state.generation = generation;
        let client = self.client.clone();
        let sender = self.delivery.sender().map(HostMessage::completion);
        let thread = thread.clone();
        let task_thread = thread.clone();
        let task = crate::core::runtime::runtime().spawn(async move {
            let result = client.inspector(&task_thread, previous.as_deref()).await;
            sender
                .offer(HostCompletion::Summary(
                    task_thread,
                    generation,
                    minimum,
                    result,
                ))
                .await;
        });
        state.task = Some(AbortOnDropHandle::new(task));
        self.pending_events
            .push(HostEvent::ThreadSummaryChanged { thread_id: thread });
    }

    fn reset_thread_summary(&mut self) {
        self.summary = self
            .observed
            .borrow()
            .clone()
            .map(|thread| ObservedSummary {
                thread,
                state: SummaryLoad {
                    dirty: true,
                    ..SummaryLoad::default()
                },
            });
        if let Some(thread) = self.summary.as_ref().map(|summary| summary.thread.clone()) {
            self.load_thread_summary(&thread, false);
        }
    }

    fn summary_connection_changed(&mut self) {
        let live = self.is_live();
        let Some(summary) = self.summary.as_mut() else {
            return;
        };
        summary.state.task = None;
        summary.state.view.loading = false;
        summary.state.dirty = true;
        if live {
            let thread = summary.thread.clone();
            self.load_thread_summary(&thread, true);
        }
    }

    fn invalidate_thread_summary(&mut self, event: &Event, seq: Option<artisan_api::Seq>) {
        use artisan_api::{ItemKind, NoticeKind, ToolKind};
        let relevant = match event {
            Event::Run { .. } | Event::ItemState { .. } => true,
            Event::Item { item } => matches!(
                item.kind,
                ItemKind::UserMessage { .. }
                    | ItemKind::Agent { .. }
                    | ItemKind::Plan { .. }
                    | ItemKind::Question { .. }
                    | ItemKind::Notice {
                        kind: NoticeKind::Goal { .. },
                        ..
                    }
                    | ItemKind::Tool {
                        tool: ToolKind::Shell { .. } | ToolKind::Edit { .. },
                        ..
                    }
            ),
            Event::Hello { .. }
            | Event::Project { .. }
            | Event::Thread { .. }
            | Event::ThreadRemoved { .. }
            | Event::RunUsage { .. }
            | Event::Setting { .. }
            | Event::Live { .. }
            | Event::Suggestion { .. }
            | Event::Engine { .. }
            | Event::EngineInstall { .. }
            | Event::EngineUsage { .. }
            | Event::EngineDiscovery { .. }
            | Event::EngineSignIn { .. }
            | Event::EditorCall { .. }
            | Event::Browsers { .. }
            | Event::Activity { .. }
            | Event::SettledThreads { .. }
            | Event::Reset => false,
        };
        if !relevant {
            return;
        }
        let Some(thread) = event.thread_id() else {
            return;
        };
        let Some(summary) = self
            .summary
            .as_mut()
            .filter(|summary| &summary.thread == thread)
        else {
            return;
        };
        let state = &mut summary.state;
        state.minimum_revision = state.minimum_revision.max(seq.unwrap_or(0));
        if state
            .view
            .value
            .as_ref()
            .is_some_and(|value| value.revision >= state.minimum_revision)
        {
            return;
        }
        state.dirty = true;
        state.view.error = None;
        self.load_thread_summary(thread, false);
    }

    pub const fn prompt_load(&self) -> &ProjectionLoad {
        &self.prompt_load.view
    }
    pub const fn catalog_load(&self) -> &ProjectionLoad {
        &self.catalog_load.view
    }

    pub fn load_prompt(&mut self, retry: bool) {
        if !self.is_live()
            || self.prompt_load.view.loading
            || (!retry && (self.global_prompt.is_some() || self.prompt_load.view.error.is_some()))
        {
            return;
        }
        self.projection_generation = self.projection_generation.wrapping_add(1);
        let generation = self.projection_generation;
        let client = self.client.clone();
        let sender = self.delivery.sender().map(HostMessage::completion);
        let task = crate::core::runtime::runtime().spawn(async move {
            let result = client.global_prompt().await;
            sender
                .offer(HostCompletion::Prompt(generation, result))
                .await;
        });
        self.prompt_load = Projection::loading(generation, Some(AbortOnDropHandle::new(task)));
        self.pending_events.push(HostEvent::Changed);
    }

    pub fn load_skill_catalog(&mut self, retry: bool) {
        if !self.is_live()
            || self.catalog_load.view.loading
            || (!retry
                && (matches!(self.skill_catalog, SkillCatalog::Fresh { .. })
                    || self.catalog_load.view.error.is_some()))
        {
            return;
        }
        self.projection_generation = self.projection_generation.wrapping_add(1);
        let generation = self.projection_generation;
        let client = self.client.clone();
        let sender = self.delivery.sender().map(HostMessage::completion);
        let task = crate::core::runtime::runtime().spawn(async move {
            let result = client.skill_catalog().await;
            sender
                .offer(HostCompletion::Catalog(generation, result))
                .await;
        });
        self.catalog_load = Projection::loading(generation, Some(AbortOnDropHandle::new(task)));
        self.pending_events.push(HostEvent::Changed);
    }

    pub fn load_engine_models(&mut self) {
        if !self.is_live()
            || self.engine_models_load.is_some()
            || !self.engines.values().any(|status| status.partial_models)
        {
            return;
        }
        self.engine_load_generation = self.engine_load_generation.wrapping_add(1);
        let generation = self.engine_load_generation;
        let client = self.client.clone();
        let sender = self.delivery.sender().map(HostMessage::completion);
        let task = crate::core::runtime::runtime().spawn(async move {
            let result = client.engines_compact().await;
            sender
                .offer(HostCompletion::EngineModels(generation, result))
                .await;
        });
        self.engine_models_load = Some((generation, AbortOnDropHandle::new(task)));
    }

    pub fn ensure_model_loaded(&mut self, engine: EngineId, model: &str) {
        if self.engines.get(&engine).is_some_and(|status| {
            status.partial_models && !status.models.iter().any(|known| known.id == model)
        }) {
            self.load_engine_models();
        }
    }

    pub fn load_engine_commands(&mut self, engine: EngineId) {
        if !self.is_live()
            || self.engine_commands_reads.contains_key(&engine)
            || !self
                .engines
                .get(&engine)
                .is_some_and(|status| status.partial_commands)
        {
            return;
        }
        self.engine_load_generation = self.engine_load_generation.wrapping_add(1);
        let generation = self.engine_load_generation;
        let client = self.client.clone();
        let sender = self.delivery.sender().map(HostMessage::completion);
        let task = crate::core::runtime::runtime().spawn(async move {
            let result = client.engine_commands(engine).await;
            sender
                .offer(HostCompletion::EngineCommands(engine, generation, result))
                .await;
        });
        self.engine_commands_reads
            .insert(engine, (generation, AbortOnDropHandle::new(task)));
    }

    pub fn repository(&self, project: &ProjectId) -> Option<&artisan_api::ProjectRepository> {
        self.repositories.get(project)?.value.as_ref()
    }

    #[must_use]
    pub fn repository_checked(&self, project: &ProjectId) -> bool {
        self.repositories.contains_key(project)
    }

    pub fn load_repository(&mut self, project: &ProjectId, refresh: bool) {
        if !self.projects.contains_key(project)
            || !self.is_live()
            || self.repository_reads.contains_key(project)
            || self.repository_reads.len() >= 4
        {
            return;
        }
        if self.repositories.contains_key(project) {
            self.repository_order.retain(|id| id != project);
            self.repository_order.push_back(project.clone());
        }
        if !refresh
            && self.repositories.get(project).is_some_and(|entry| {
                self.clock.now().saturating_duration_since(entry.checked)
                    < std::time::Duration::from_secs(if entry.failed { 5 } else { 2 })
            })
        {
            return;
        }
        self.repository_generation = self.repository_generation.wrapping_add(1);
        let generation = self.repository_generation;
        let client = self.client.clone();
        let sender = self.delivery.sender().map(HostMessage::completion);
        let project = project.clone();
        let key = project.clone();
        let task = crate::core::runtime::runtime().spawn(async move {
            let result = client.project_repository(&project).await;
            sender
                .offer(HostCompletion::Repository(project, generation, result))
                .await;
        });
        self.repository_reads
            .insert(key, (generation, AbortOnDropHandle::new(task)));
    }

    pub(crate) fn peek_order(&mut self) -> Option<u64> {
        self.delivery.peek_order()
    }
    pub(crate) fn admitted(&self) -> usize {
        self.delivery.admitted()
    }
    pub(crate) fn drain(&mut self) {
        let events = self.pending_events.clone();
        match self.delivery.drain_one() {
            Some(HostMessage::Update(update)) => self.apply_update(update, &events),
            Some(HostMessage::Completion(completion)) => {
                self.apply_completion(*completion, &events);
            }
            None => {}
        }
        if self.admitted() == 0 && self.checkpoint.dirty() {
            self.publish_snapshot();
        }
    }
    fn apply_update(&mut self, update: Update, events: &HostEffects) {
        match update {
            Update::Notifications(source) => self.notifications = source,
            Update::Status(status) => {
                if self.status != status {
                    if self.is_live() {
                        self.publish_snapshot();
                    }
                    match &status {
                        ConnectionStatus::Live => self.last_fault = None,
                        ConnectionStatus::Offline { fault, .. } => {
                            self.last_fault =
                                Some(fault.unwrap_or(crate::core::client::ForgeFault::Unreachable));
                        }
                        ConnectionStatus::Connecting | ConnectionStatus::Reconnecting { .. } => {}
                    }
                    self.status = status;
                    if !self.is_live() {
                        self.prompt_load = Projection::default();
                        self.catalog_load = Projection::default();
                        self.engine_models_load = None;
                        self.engine_commands_reads.clear();
                    }
                    self.summary_connection_changed();
                    self.forge_update_connection_changed();
                    self.wsl_connection_changed();
                    events.push(HostEvent::Changed);
                }
            }
            Update::State(state) => self.reset_to_state(*state, events, true),
            Update::Sidebar(state) => self.reset_to_state(*state, events, false),
            Update::Resume(state) => self.resume_workspace(*state, events),
            Update::Event(envelope, _permit) => {
                self.checkpoint.observe(&envelope);
                self.invalidate_thread_summary(&envelope.event, envelope.seq);
                self.apply_event(envelope.event, envelope.seq, events);
            }
        }
    }
    fn resume_workspace(&mut self, mut state: artisan_api::State, events: &HostEffects) {
        self.activity = None;
        self.waiting = by_thread(std::mem::take(&mut state.waiting));
        self.turn_holders = by_thread(std::mem::take(&mut state.turn_holders));
        self.install_metadata(state);
        events.push(HostEvent::Changed);
    }

    fn install_metadata(&mut self, state: artisan_api::State) {
        self.forge_version = Some(state.forge_version);
        self.desktop = state.desktop;
        self.desktop_place = state.desktop_place;
        self.platform = state.platform;
        self.rollback_notice = RollbackNotice::from_state(state.database_rollback);
        self.settings.replace(state.settings, state.head);
        self.invalidate_prompt();
        self.refresh_skill_catalog();
        self.learn_wsl_distro(
            state
                .account
                .as_ref()
                .and_then(|account| account.wsl_distro.as_deref()),
        );
        self.account = state.account;
        self.wsl_connection_changed();
        self.engine_models_load = None;
        self.engine_commands_reads.clear();
        self.engines = state
            .engines
            .into_iter()
            .map(|status| (status.engine, status))
            .collect();
        match state.browsers {
            Some(browsers) => self.learn_browsers(browsers),
            None => self.forget_browsers(),
        }
    }

    fn reset_to_state(
        &mut self,
        mut state: artisan_api::State,
        events: &HostEffects,
        workspace: bool,
    ) {
        self.checkpoint = snapshot::Checkpoint::Saved(state.head);
        self.activity = None;
        self.repositories.clear();
        self.repository_reads.clear();
        self.repository_order.clear();
        let paths: HashMap<_, _> = state
            .projects
            .iter()
            .map(|project| (project.id.clone(), project.path.clone()))
            .collect();
        let projects = &self.projects;
        self.project_icons.reset(|id| {
            projects
                .get(id)
                .is_some_and(|old| paths.get(id) == Some(&old.path))
        });
        self.forge_version = Some(state.forge_version.clone());
        self.projects = std::mem::take(&mut state.projects)
            .into_iter()
            .map(|project| (project.id.clone(), project))
            .collect();
        let mut threads: HashMap<ThreadId, Thread> = std::mem::take(&mut state.threads)
            .into_iter()
            .map(|thread| {
                self.expected.listed(&thread.id);
                self.sends.confirm_thread(&thread.id);
                let fresh = self.thread_overlay.freshest(thread);
                let shown = self.thread_overlay.shown(fresh);
                (shown.id.clone(), shown)
            })
            .collect();
        let unlisted = self.thread_overlay.unlisted(|id| threads.contains_key(id));
        for provisional in self.sends.provisional() {
            threads
                .entry(provisional.id.clone())
                .or_insert_with(|| self.thread_overlay.shown(provisional.clone()));
        }
        self.sends.reset();
        self.threads = threads;
        self.reset_thread_pages(state.threads_next.take());
        self.runs.clear();
        for run in std::mem::take(&mut state.runs) {
            self.remember_run(run);
        }
        let waiting = std::mem::take(&mut state.waiting);
        let turn_holders = std::mem::take(&mut state.turn_holders);
        if workspace {
            self.install_metadata(state);
        }
        self.waiting = by_thread(waiting);
        self.turn_holders = by_thread(turn_holders);
        self.live.clear();
        self.suggestions.clear();
        self.prune_threads();
        let observed = self.observed.borrow().clone();
        if let Some(thread) = observed {
            self.ensure_thread(&thread);
        }
        for thread in &unlisted {
            self.ensure_thread(thread);
        }
        let confirmed: Vec<ThreadId> = self
            .thread_overlay
            .kept()
            .filter(|id| !self.sends.creating(id))
            .cloned()
            .collect();
        for thread in &confirmed {
            self.release_creation_edits(thread);
        }
        self.reset_thread_summary();
        self.publish_snapshot();
        events.push(HostEvent::Reset);
        events.push(HostEvent::Changed);
    }
    fn apply_completion(&mut self, completion: HostCompletion, events: &HostEffects) {
        match completion {
            HostCompletion::BrowserPairCode(generation, result) => {
                if self.finish_browser_pairing(generation, result) {
                    events.push(HostEvent::Changed);
                }
            }
            HostCompletion::BrowserPairCodeExpired(generation) => {
                if self.expire_browser_pair_code(generation) {
                    events.push(HostEvent::Changed);
                }
            }
            HostCompletion::BrowserRemoved(browser, generation, result) => {
                if self.finish_browser_removal(browser, generation, result) {
                    events.push(HostEvent::Changed);
                }
            }
            HostCompletion::DecodedImage(hash, generation, result) => {
                if self.finish_decoded_image(hash, generation, result) {
                    events.push(HostEvent::ImagesChanged);
                }
            }
            HostCompletion::ProjectIcon(project, generation, result) => {
                if self.finish_project_icon(project, generation, result) {
                    events.push(HostEvent::ImagesChanged);
                }
            }
            HostCompletion::Image(hash, generation, result) => {
                if self.finish_image_download(hash, generation, result) {
                    events.push(HostEvent::ImagesChanged);
                }
            }
            HostCompletion::Preference(generation, choice, preference, result) => {
                if self.finish_preference(generation, choice, preference, result) {
                    events.push(HostEvent::Changed);
                }
            }
            HostCompletion::WslProbe(generation, target, result) => {
                if self.finish_wsl_probe(generation, &target, result) {
                    events.push(HostEvent::Changed);
                }
            }
            HostCompletion::WslStarted(distro, result) => {
                self.finish_wsl_start(&distro, result);
                events.push(HostEvent::Changed);
            }
            HostCompletion::RollbackDismissed(result) => {
                self.finish_rollback_dismissal(result);
                events.push(HostEvent::Changed);
            }
            HostCompletion::ForgeUpdate(result) => {
                self.finish_forge_update(result);
                events.push(HostEvent::Changed);
            }
            HostCompletion::ThreadPage {
                archived,
                direction,
                started_seq,
                generation,
                result,
            } => {
                if self.finish_thread_page(archived, direction, started_seq, generation, result) {
                    events.push(HostEvent::Changed);
                }
            }
            HostCompletion::ThreadLookup(id, generation, result) => {
                self.finish_thread_lookup(id, generation, result);
            }
            HostCompletion::ThreadEdit(id, ticket, result) => {
                self.finish_thread_edit(&id, ticket, result);
            }
            HostCompletion::SendSettled(attempt, settlement) => {
                self.settle_send(attempt, settlement);
            }
            HostCompletion::SettingReleased(key, stage) => {
                if self.settings.release(&key, stage) {
                    events.push(HostEvent::Changed);
                }
            }
            HostCompletion::Summary(thread, generation, minimum, result) => {
                self.finish_summary(thread, generation, minimum, result, events);
            }
            HostCompletion::Prompt(generation, result) => {
                self.finish_prompt(generation, result, events);
            }
            HostCompletion::Catalog(generation, result) => {
                self.finish_catalog(generation, result, events);
            }
            HostCompletion::EngineModels(generation, result) => {
                self.finish_engine_models(generation, result, events);
            }
            HostCompletion::EngineCommands(engine, generation, result) => {
                self.finish_engine_commands(engine, generation, result, events);
            }
            HostCompletion::Repository(project, generation, result) => {
                if self.finish_repository(project, generation, result) {
                    events.push(HostEvent::Changed);
                }
            }
        }
    }
    fn finish_summary(
        &mut self,
        thread: ThreadId,
        generation: u64,
        minimum: artisan_api::Seq,
        result: Result<artisan_api::InspectorSummary, crate::core::client::CallError>,
        events: &HostEffects,
    ) {
        let Some(summary) = self
            .summary
            .as_mut()
            .filter(|summary| summary.thread == thread && summary.state.generation == generation)
        else {
            return;
        };
        let state = &mut summary.state;
        state.view.loading = false;
        state.view.error = None;
        state.task = None;
        match result {
            Ok(value)
                if value.revision < state.minimum_revision && state.minimum_revision > minimum =>
            {
                self.load_thread_summary(&thread, true);
                return;
            }
            Ok(value) if value.revision < state.minimum_revision => {
                state.view.error = Some(crate::core::Problem::new(
                    "Forge returned thread details older than its latest update. Try again to refresh them.",
                ));
            }
            Ok(value) => {
                if state
                    .view
                    .value
                    .as_ref()
                    .is_none_or(|previous| value.revision >= previous.revision)
                {
                    state.minimum_revision = value.revision;
                    state.view.value = Some(Arc::new(value));
                    state.dirty = false;
                }
            }
            Err(error) => {
                state.view.error = Some(crate::core::Problem::calling_forge(
                    "Couldn't load thread details.",
                    &error,
                ));
            }
        }
        events.push(HostEvent::ThreadSummaryChanged { thread_id: thread });
    }
    fn finish_prompt(
        &mut self,
        generation: u64,
        result: Result<artisan_api::GlobalPrompt, crate::core::client::CallError>,
        events: &HostEffects,
    ) {
        if self.prompt_load.generation != generation || !self.prompt_load.view.loading {
            return;
        }
        self.prompt_load = Projection::default();
        match result {
            Ok(prompt) => {
                let expected = self
                    .settings
                    .get("global_prompt_version")
                    .and_then(serde_json::Value::as_u64)
                    .unwrap_or(0);
                if prompt.version < expected {
                    self.prompt_load.view.error = Some(crate::core::Problem::new(
                        "Forge returned an older version of the prompt. Try again to refresh it.",
                    ));
                } else {
                    self.global_prompt = Some(Arc::new(prompt));
                }
            }
            Err(error) => {
                self.prompt_load.view.error = Some(crate::core::Problem::calling_forge(
                    "Couldn't read the global prompt.",
                    &error,
                ));
            }
        }
        events.push(HostEvent::Changed);
    }
    fn finish_catalog(
        &mut self,
        generation: u64,
        result: Result<Vec<artisan_api::CatalogSkill>, crate::core::client::CallError>,
        events: &HostEffects,
    ) {
        if self.catalog_load.generation != generation || !self.catalog_load.view.loading {
            return;
        }
        self.catalog_load = Projection::default();
        match result {
            Ok(catalog) => {
                self.skill_catalog = SkillCatalog::Fresh {
                    skills: Arc::from(catalog),
                    read: CatalogRead(generation),
                };
            }
            Err(error) => {
                self.catalog_load.view.error = Some(crate::core::Problem::calling_forge(
                    "Couldn't list skills.",
                    &error,
                ));
            }
        }
        events.push(HostEvent::Changed);
    }
    fn finish_engine_models(
        &mut self,
        generation: u64,
        result: Result<Vec<EngineStatus>, crate::core::client::CallError>,
        events: &HostEffects,
    ) {
        if self
            .engine_models_load
            .as_ref()
            .is_none_or(|(active, _)| *active != generation)
        {
            return;
        }
        self.engine_models_load = None;
        match result {
            Ok(statuses) => {
                for status in statuses {
                    self.merge_engine_status(status);
                }
                events.push(HostEvent::Changed);
            }
            Err(error) => {
                tracing::info!(
                    host = %self.id,
                    error = diagnostics::chain(&error),
                    "load full engine models"
                );
            }
        }
    }
    fn finish_engine_commands(
        &mut self,
        engine: EngineId,
        generation: u64,
        result: Result<Vec<artisan_api::SlashCommand>, crate::core::client::CallError>,
        events: &HostEffects,
    ) {
        if self
            .engine_commands_reads
            .get(&engine)
            .is_none_or(|(active, _)| *active != generation)
        {
            return;
        }
        self.engine_commands_reads.remove(&engine);
        match result {
            Ok(commands) => {
                if let Some(status) = self.engines.get_mut(&engine) {
                    status.commands = Arc::from(commands);
                    status.partial_commands = false;
                    events.push(HostEvent::Changed);
                }
            }
            Err(error) => {
                tracing::info!(
                    host = %self.id,
                    %engine,
                    error = diagnostics::chain(&error),
                    "load engine slash commands"
                );
            }
        }
    }
    fn merge_engine_status(&mut self, mut status: EngineStatus) {
        if let Some(previous) = self.engines.get(&status.engine) {
            if status.partial_models
                && !previous.partial_models
                && previous.install == status.install
                && previous.discovery == status.discovery
                && previous.sign_in == status.sign_in
            {
                status.models = Arc::clone(&previous.models);
                status.partial_models = false;
            }
            if status.partial_commands
                && !previous.partial_commands
                && previous.install == status.install
            {
                status.commands = Arc::clone(&previous.commands);
                status.partial_commands = false;
            }
        }
        self.engines.insert(status.engine, status);
    }
    fn finish_repository(
        &mut self,
        project: ProjectId,
        generation: u64,
        result: Result<Option<artisan_api::ProjectRepository>, crate::core::client::CallError>,
    ) -> bool {
        if self
            .repository_reads
            .get(&project)
            .is_none_or(|(current, _)| *current != generation)
        {
            return false;
        }
        self.repository_reads.remove(&project);
        let failed = result.is_err();
        let value = match result {
            Ok(value) => value,
            Err(error) => {
                tracing::debug!(%project, "repository read failed: {}", ::diagnostics::chain(&error));
                self.repositories
                    .get(&project)
                    .and_then(|entry| entry.value.clone())
            }
        };
        let changed = self
            .repositories
            .get(&project)
            .is_none_or(|entry| entry.value != value || entry.failed != failed);
        self.repositories.insert(
            project.clone(),
            RepositoryEntry {
                value,
                checked: self.clock.now(),
                failed,
            },
        );
        self.repository_order.retain(|id| id != &project);
        self.repository_order.push_back(project);
        while self.repositories.len() > 128 {
            if let Some(oldest) = self.repository_order.pop_front() {
                self.repositories.remove(&oldest);
            }
        }
        changed
    }
    pub fn stage_setting(&mut self, key: &str, value: serde_json::Value) -> Staging {
        let sender = self.delivery.sender().map(HostMessage::completion);
        self.settings.staging(sender, self.instance, key, value)
    }

    fn apply_setting(
        &mut self,
        key: &str,
        value: serde_json::Value,
        seq: Option<artisan_api::Seq>,
    ) {
        if matches!(
            key,
            "global_prompt" | "global_prompt_version" | "prompt_revision"
        ) {
            self.invalidate_prompt();
        }
        if matches!(key, "disabled_skills" | "skills_revision") {
            self.refresh_skill_catalog();
        }
        self.settings.streamed(
            key,
            value,
            seq.expect("invariant: Forge streams every setting change under its revision"),
        );
    }

    fn remove_thread(&mut self, thread_id: ThreadId, events: &HostEffects) {
        self.forget_thread(&thread_id);
        self.waiting.remove(&thread_id);
        self.turn_holders.remove(&thread_id);
        self.live.remove(&thread_id);
        self.suggestions.remove(&thread_id);
        events.push(HostEvent::ThreadChanged { thread_id });
        events.push(HostEvent::Changed);
    }

    fn apply_event(&mut self, event: Event, seq: Option<artisan_api::Seq>, events: &HostEffects) {
        match event {
            Event::Hello { forge_version, .. } => {
                self.forge_version = Some(forge_version);
                if self.activity.take().is_some() {
                    events.push(HostEvent::Changed);
                }
            }
            Event::Activity { activity } => {
                self.activity = Some(activity);
                events.push(HostEvent::Changed);
            }
            Event::Project { project } => self.apply_project(project, events),
            Event::Thread { thread } => {
                let thread_id = thread.id.clone();
                if self.remember_thread(thread) {
                    events.push(HostEvent::ThreadChanged { thread_id });
                }
            }
            Event::ThreadRemoved { thread_id } => {
                self.remove_thread(thread_id, events);
            }
            Event::Run { run } => {
                if !run.status().is_live() {
                    self.live.remove(&run.thread_id);
                    self.turn_holders.remove(&run.thread_id);
                }
                let thread_id = run.thread_id.clone();
                self.remember_run(run);
                if self.is_working(&thread_id) && !self.threads.contains_key(&thread_id) {
                    self.ensure_thread(&thread_id);
                }
                events.push(HostEvent::ThreadChanged { thread_id });
            }
            Event::RunUsage {
                id,
                thread_id,
                usage,
            } => {
                if let Some(run) = self.runs.get_mut(&thread_id)
                    && run.id == id
                    && seq.is_none_or(|seq| seq >= run.seq)
                {
                    run.usage = usage;
                    if let Some(seq) = seq {
                        run.seq = seq;
                    }
                    events.push(HostEvent::ThreadChanged { thread_id });
                }
            }
            Event::Setting { key, value } => {
                self.apply_setting(&key, value, seq);
                events.push(HostEvent::Changed);
            }
            Event::EngineInstall {
                engine, install, ..
            } => self.apply_engine_install(engine, install, events),
            Event::EngineUsage { engine, usage, .. } => {
                self.apply_engine_field(engine, usage, |status| &mut status.usage, events);
            }
            Event::EngineDiscovery {
                engine, discovery, ..
            } => {
                self.apply_engine_field(engine, discovery, |status| &mut status.discovery, events);
            }
            Event::EngineSignIn {
                engine, sign_in, ..
            } => {
                self.apply_engine_field(engine, sign_in, |status| &mut status.sign_in, events);
            }
            Event::Engine { status, .. } => self.apply_engine_status(status, events),
            Event::Item { item } => self.apply_item(item, events),
            Event::ItemState {
                id,
                thread_id,
                status,
                holds_the_turn,
            } => self.apply_item_state(id, thread_id, status, holds_the_turn, events),
            Event::Live {
                thread_id,
                target,
                text,
                append,
                coverage,
            } => self.apply_live(thread_id, target, &text, append, coverage, events),
            Event::Suggestion { thread_id, text } => {
                match text {
                    Some(text) => self.suggestions.insert(thread_id.clone(), text),
                    None => self.suggestions.remove(&thread_id),
                };
                events.push(HostEvent::ThreadChanged { thread_id });
            }
            Event::EditorCall { id, call } => events.push(HostEvent::EditorCall { id, call }),
            Event::Browsers { browsers, .. } => {
                self.learn_browsers(browsers);
                events.push(HostEvent::Changed);
            }
            Event::SettledThreads { .. } | Event::Reset => {}
        }
    }
    fn apply_engine_install(
        &mut self,
        engine: EngineId,
        install: artisan_api::InstallState,
        events: &HostEffects,
    ) {
        if let Some(status) = self.engines.get_mut(&engine)
            && status.install != install
        {
            status.install = install;
            events.push(HostEvent::EngineInstall { engine });
        }
    }
    fn apply_engine_field<T: PartialEq>(
        &mut self,
        engine: EngineId,
        value: T,
        field: impl FnOnce(&mut EngineStatus) -> &mut T,
        events: &HostEffects,
    ) {
        if let Some(status) = self.engines.get_mut(&engine) {
            let slot = field(status);
            if *slot != value {
                *slot = value;
                events.push(HostEvent::Changed);
            }
        }
    }
    fn apply_engine_status(&mut self, status: EngineStatus, events: &HostEffects) {
        if self
            .engines
            .get(&status.engine)
            .is_none_or(|previous| previous.install != status.install)
        {
            self.invalidate_prompt();
            self.refresh_skill_catalog();
        }
        self.merge_engine_status(status);
        events.push(HostEvent::Changed);
    }
    fn apply_project(&mut self, project: Project, events: &HostEffects) {
        self.repositories.remove(&project.id);
        self.repository_reads.remove(&project.id);
        self.repository_order.retain(|id| id != &project.id);
        let moved = self
            .projects
            .get(&project.id)
            .is_none_or(|old| old.path != project.path);
        if project.removed || moved {
            self.project_icons.forget(&project.id);
        } else {
            self.project_icons.refresh(&project.id);
        }
        self.start_icon_reads();
        if project.removed {
            self.projects.remove(&project.id);
        } else {
            self.projects.insert(project.id.clone(), project);
        }
        events.push(HostEvent::Changed);
    }
    fn apply_item_state(
        &mut self,
        id: ItemId,
        thread_id: ThreadId,
        status: Status,
        holds_the_turn: Option<bool>,
        events: &HostEffects,
    ) {
        let waiting = self.waiting.entry(thread_id.clone()).or_default();
        let waiting_changed = if status == Status::AwaitingUser {
            waiting.insert(id.clone())
        } else {
            waiting.remove(&id)
        };
        let tool_changed = match (holds_the_turn, status) {
            (Some(true), _) => self
                .turn_holders
                .entry(thread_id.clone())
                .or_default()
                .insert(id),
            (None, Status::Running) => false,
            (Some(false) | None, _) => self
                .turn_holders
                .get_mut(&thread_id)
                .is_some_and(|tools| tools.remove(&id)),
        };
        if waiting_changed || tool_changed {
            if self.is_waiting(&thread_id) && !self.threads.contains_key(&thread_id) {
                self.ensure_thread(&thread_id);
            }
            events.push(HostEvent::ThreadChanged { thread_id });
        }
    }
    fn apply_item(&mut self, item: Item, events: &HostEffects) {
        if self.sends.confirm_item(&item.thread_id, &item.id) {
            events.push(HostEvent::ThreadChanged {
                thread_id: item.thread_id.clone(),
            });
        }
        let waiting = self.waiting.entry(item.thread_id.clone()).or_default();
        let waiting_changed = if item.status == Status::AwaitingUser {
            waiting.insert(item.id.clone())
        } else {
            waiting.remove(&item.id)
        };
        let tool_changed = if item.holds_the_turn() {
            self.turn_holders
                .entry(item.thread_id.clone())
                .or_default()
                .insert(item.id.clone())
        } else {
            self.turn_holders
                .get_mut(&item.thread_id)
                .is_some_and(|tools| tools.remove(&item.id))
        };
        if let Some(live) = self.live.get_mut(&item.thread_id)
            && item.status.is_terminal()
        {
            for target in [
                LiveTarget::Text {
                    item_id: item.id.clone(),
                },
                LiveTarget::Shell {
                    item_id: item.id.clone(),
                },
                LiveTarget::Progress {
                    item_id: item.id.clone(),
                },
            ] {
                live.remove(&target);
            }
        }
        if waiting_changed || tool_changed {
            events.push(HostEvent::ThreadChanged {
                thread_id: item.thread_id.clone(),
            });
        }
        events.push(HostEvent::Item(Arc::new(item)));
    }
    fn apply_live(
        &mut self,
        thread_id: ThreadId,
        target: LiveTarget,
        text: &str,
        append: bool,
        coverage: LiveCoverage,
        events: &HostEffects,
    ) {
        let streams = self.live.entry(thread_id.clone()).or_default();
        match streams.get_mut(&target) {
            Some(stream) if append => {
                let end = stream.text.len_chars();
                Arc::make_mut(&mut stream.text).insert(end, text);
                stream.coverage = coverage;
            }
            _ => {
                self.live_streams += 1;
                streams.insert(
                    target.clone(),
                    LiveSnapshot {
                        epoch: self.live_streams,
                        text: Arc::new(Rope::from_str(text)),
                        coverage,
                    },
                );
            }
        }
        events.push(HostEvent::Live { thread_id, target });
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReadAckFailure {
    Refused,
    Transient,
}

impl ReadAckFailure {
    const fn is_transient(self) -> bool {
        matches!(self, Self::Transient)
    }
}

fn read_ack_failure(error: &crate::core::client::CallError) -> ReadAckFailure {
    use artisan_api::{ErrorCode, Failure};
    match error.refused() {
        Some(
            Failure::Thread(_)
            | Failure::Run(_)
            | Failure::Draft(_)
            | Failure::Setting(_)
            | Failure::Project(_)
            | Failure::Mcp(_)
            | Failure::Agent(_)
            | Failure::Auth(_)
            | Failure::Resource(_)
            | Failure::Extension(_)
            | Failure::Engine(_)
            | Failure::Legacy {
                code:
                    ErrorCode::NotFound
                    | ErrorCode::BadRequest
                    | ErrorCode::Conflict
                    | ErrorCode::Unauthorized
                    | ErrorCode::VersionMismatch,
            },
        ) => ReadAckFailure::Refused,
        Some(
            Failure::Internal
            | Failure::Legacy {
                code: ErrorCode::Internal | ErrorCode::EngineUnavailable,
            },
        )
        | None => ReadAckFailure::Transient,
    }
}

fn by_thread(items: Vec<artisan_api::PendingItem>) -> HashMap<ThreadId, BTreeSet<ItemId>> {
    let mut threads: HashMap<ThreadId, BTreeSet<ItemId>> = HashMap::new();
    for item in items {
        threads.entry(item.thread_id).or_default().insert(item.id);
    }
    threads
}

impl std::fmt::Debug for HostData {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostData")
            .field("id", &self.id)
            .field("instance", &self.instance)
            .field("status", &self.status)
            .finish_non_exhaustive()
    }
}
