use super::disclosure::{DisclosureState, Turn, Turning};
use super::fold::{self, Row, RowKey, RunSummary};
use super::shared::Shared;
use super::thread::{self, AnswerRequest, ItemAnswer, ThreadView};
use super::viewport::{Effect, Fetch, Input, Jump};
use artisan_api::{Answer, Item, ItemId, ItemKind, ItemsPage, RunId, Seq, ThreadId, Timestamp};
use editor_core::runtime::AbortOnDropHandle;
use editor_core::{
    Core, CoreEvent, HostChange, HostEvent, HostId, HostInstance, Problem, Screen, ThreadChange,
    client::CallError, delivery::Delivery, runtime::runtime,
};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::num::NonZeroUsize;
use std::rc::Rc;
use std::sync::Arc;
use web_time::Instant;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Origin {
    host: HostId,
    instance: HostInstance,
    generation: u64,
}

fn retire_echoes(core: &mut Core, origin: &Origin, thread: &ThreadId, items: &[Item]) {
    if let Some(host) = core.host_mut_if_instance(&origin.host, origin.instance) {
        host.retire_echoes(thread, items.iter().map(|item| &item.id));
    }
}

fn completion_is_current<I: Copy + Eq>(
    captured: (&HostId, I, u64),
    open: Option<(&HostId, I, u64)>,
    current: Option<I>,
) -> bool {
    let (host, instance, generation) = captured;
    matches!(open, Some((open_host, open_instance, open_generation)) if host == open_host && instance == open_instance && generation == open_generation)
        && current.as_ref() == Some(&instance)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoadFailure {
    Page { fetch: Fetch, problem: Problem },
    Work { first: Seq, problem: Problem },
    Agent { agent: ItemId, problem: Problem },
    Ancestry { problem: Problem },
}

impl LoadFailure {
    #[must_use]
    pub const fn problem(&self) -> &Problem {
        match self {
            Self::Page { problem, .. }
            | Self::Work { problem, .. }
            | Self::Agent { problem, .. }
            | Self::Ancestry { problem } => problem,
        }
    }

    #[must_use]
    pub const fn retryable(&self) -> bool {
        match self {
            Self::Page { .. } | Self::Work { .. } | Self::Agent { .. } => true,
            Self::Ancestry { .. } => false,
        }
    }

    const fn page_headline(fetch: Fetch) -> &'static str {
        match fetch {
            Fetch::Older { .. } => "Couldn't load earlier messages.",
            Fetch::Newer { .. } => "Couldn't load newer messages.",
            Fetch::Tail | Fetch::Refresh | Fetch::At { .. } => "Couldn't load this thread.",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Landing {
    Loading,
    Settling { since: Instant },
    Measuring,
}

const LANDING_SETTLE: std::time::Duration = std::time::Duration::from_millis(1500);
const REVEAL: std::time::Duration = editor_ui::motion::MotionDuration::Quick.as_duration();
const HOLD: std::time::Duration = std::time::Duration::from_millis(300);
const PARKED_THREADS: usize = 2;
const PARKED_BYTES: usize = 4 << 20;

type ParkedKey = (HostId, HostInstance, ThreadId);

struct ParkedThread {
    view: ThreadView,
    projections: super::projection::Projections,
    row_heights: HashMap<RowKey, f32>,
    _hold: Option<editor_core::ThreadHold>,
}

impl ParkedThread {
    fn bytes(&self) -> usize {
        self.view.parked_bytes()
            + self.projections.resident_bytes()
            + self.row_heights.capacity() * size_of::<(RowKey, f32)>()
    }
}

struct Pending {
    origin: Origin,
    thread: ThreadId,
    view: ThreadView,
    page: AbortOnDropHandle<()>,
    _timeout: AbortOnDropHandle<()>,
}
const SLOW_PAGE: std::time::Duration = std::time::Duration::from_secs(1);

enum Completion {
    Held {
        origin: Origin,
    },
    Page {
        origin: Origin,
        fetch: Fetch,
        validated: Option<Seq>,
        asked: Instant,
        result: Result<ItemsPage, CallError>,
    },
    Work {
        origin: Origin,
        first: Seq,
        result: Result<ItemsPage, CallError>,
    },
    Agent {
        origin: Origin,
        context: BTreeMap<ItemId, Arc<Item>>,
        error: Option<LoadFailure>,
        effects: Vec<Effect>,
    },
    Answer {
        origin: Origin,
        item: ItemId,
        request: AnswerRequest,
        result: Result<(), CallError>,
    },
    ReplyTail {
        origin: Origin,
        reply: super::announce::StoredReply,
        read: super::announce::TailRead,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScrollAction {
    End,
    Hold,
    Stay,
    Tail,
    To(Seq),
    Row(RowKey),
}

pub struct Conversation {
    pub open: Option<(HostId, ThreadId)>,
    host_instance: Option<HostInstance>,
    pub agent: Option<ItemId>,
    pub view: Option<ThreadView>,
    pub rows: Shared<Vec<(Row, u64)>>,
    pub(crate) work_boundaries: Vec<fold::WorkBoundary>,
    rows_epoch: u64,
    row_positions: RefCell<(u64, usize, HashMap<RowKey, usize>)>,
    pub(crate) runs: Shared<BTreeMap<RunId, RunSummary>>,
    frozen_at: Option<Timestamp>,
    pub(crate) turns: Shared<fold::Turns>,
    pub disclosures: DisclosureState,
    pub question_pages: super::questions::QuestionPages,
    question_collection: super::questions::QuestionCollection,
    pub sources: super::content::SourceOwners,
    projections: super::projection::Projections,
    body_versions: HashMap<super::presentation::BodyKey, u64>,
    pub reveal: Rc<RefCell<super::admission::RevealQueue>>,
    pub(crate) reveal_frontier: Option<RowKey>,
    pub(crate) arrivals: Rc<RefCell<HashMap<ItemId, super::admission::LiveBlockArrivals>>>,
    visible_items: HashSet<ItemId>,
    mounted_rows: HashSet<RowKey>,
    mounted_for: Option<(u64, usize, usize)>,
    pub row_heights: HashMap<RowKey, f32>,
    pub load_error: Option<LoadFailure>,
    pub landing: Option<Landing>,
    unread_after: Option<Seq>,
    reveal_started: Option<Instant>,
    away: bool,
    generation: u64,
    issued: u64,
    work_reading: Option<Seq>,
    page_task: Option<AbortOnDropHandle<()>>,
    awaiting_thread: Option<Fetch>,
    work_task: Option<AbortOnDropHandle<()>>,
    agent_task: Option<AbortOnDropHandle<()>>,
    next_answer: u64,
    delivery: Delivery<Completion>,
    scroll: Vec<ScrollAction>,
    parked: super::parked::Shelf<ParkedKey, ParkedThread>,
    hold: Option<editor_core::ThreadHold>,
    pending: Option<Pending>,
    pub(crate) reply_tail: Option<super::announce::ReplyTail>,
    pub(crate) settle: super::announce::SettleWatch,
    clock: editor_core::Clock,
    unfolded: Unfolded,
    mentioned: Mentioned,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Unfolded {
    #[default]
    Nothing,
    Rows,
    StoredItems,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Mentioned {
    skills: bool,
    threads: bool,
}

impl Mentioned {
    fn learn<'a>(&mut self, items: impl IntoIterator<Item = &'a Item>) {
        for item in items {
            if self.skills && self.threads {
                return;
            }
            let ItemKind::UserMessage { text, .. } = &item.kind else {
                continue;
            };
            match text {
                artisan_api::TextContent::Inline(text) => {
                    self.skills |= text.split_whitespace().any(|word| word.starts_with('$'));
                    self.threads |= text.contains('@');
                }
                artisan_api::TextContent::Stored(_) => {
                    self.skills = true;
                    self.threads = true;
                }
            }
        }
    }
}

impl std::fmt::Debug for Conversation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Conversation").finish_non_exhaustive()
    }
}

fn unread_after(core: &Core, host: &HostId, thread: &ThreadId) -> Option<Seq> {
    core.host(host)?
        .threads
        .get(thread)
        .filter(|summary| summary.is_unread())
        .map(|summary| summary.read_seq)
}

fn finished_run<'a>(
    shown: &BTreeMap<RunId, RunSummary>,
    next: &'a BTreeMap<RunId, RunSummary>,
) -> Option<(&'a RunId, Turn)> {
    next.iter()
        .rev()
        .filter(|(_, summary)| !summary.live())
        .find_map(|(run, summary)| {
            let before = shown.get(run).filter(|before| before.live())?;
            Some((
                run,
                Turn::Finish {
                    folds: before.open && !summary.open,
                },
            ))
        })
}

fn end_hold(view: &ThreadView, shown: &[(Row, u64)], next: &[(Row, u64)]) -> Option<ScrollAction> {
    (view.viewport.state().is_following() && folds_above_kept_rows(shown, next))
        .then_some(ScrollAction::Hold)
}

fn folds_above_kept_rows(shown: &[(Row, u64)], next: &[(Row, u64)]) -> bool {
    if next.len() >= shown.len() {
        return false;
    }
    let kept: HashSet<RowKey> = next.iter().map(|(row, _)| row.key()).collect();
    shown
        .iter()
        .rev()
        .skip_while(|(row, _)| !kept.contains(&row.key()))
        .any(|(row, _)| !kept.contains(&row.key()))
}

fn next_rows_epoch() -> u64 {
    static EPOCH: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    EPOCH.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

impl Conversation {
    pub const fn clock(&self) -> &editor_core::Clock {
        &self.clock
    }

    pub fn rows_epoch(&self) -> u64 {
        self.rows_epoch
    }

    pub(crate) fn row_position(&self, key: &RowKey) -> Option<usize> {
        let mut positions = self.row_positions.borrow_mut();
        if positions.0 != self.rows_epoch || positions.1 != self.rows.len() {
            positions.0 = self.rows_epoch;
            positions.1 = self.rows.len();
            positions.2 = self
                .rows
                .iter()
                .enumerate()
                .map(|(index, (row, _))| (row.key(), index))
                .collect();
        }
        positions.2.get(key).copied()
    }

    #[cfg(feature = "qualification")]
    pub fn work_in_flight(&self) -> bool {
        self.work_reading.is_some() || self.work_task.is_some()
    }

    pub fn new(core: &Core) -> Self {
        Self {
            open: None,
            host_instance: None,
            agent: None,
            view: None,
            rows: Shared::default(),
            work_boundaries: Vec::new(),
            rows_epoch: next_rows_epoch(),
            row_positions: RefCell::new((0, 0, HashMap::new())),
            runs: Shared::default(),
            frozen_at: None,
            turns: Shared::default(),
            disclosures: DisclosureState::default(),
            question_pages: super::questions::QuestionPages::default(),
            question_collection: super::questions::QuestionCollection::default(),
            sources: super::content::SourceOwners::default(),
            projections: super::projection::Projections::default(),
            body_versions: HashMap::new(),
            reveal: Rc::new(RefCell::new(super::admission::RevealQueue::default())),
            reveal_frontier: None,
            arrivals: Rc::new(RefCell::new(HashMap::new())),
            visible_items: HashSet::new(),
            mounted_rows: HashSet::new(),
            mounted_for: None,
            row_heights: HashMap::new(),
            load_error: None,
            landing: None,
            unread_after: None,
            reveal_started: None,
            away: false,
            generation: 0,
            issued: 0,
            work_reading: None,
            page_task: None,
            awaiting_thread: None,
            work_task: None,
            agent_task: None,
            next_answer: 0,
            delivery: Delivery::new(
                const { NonZeroUsize::new(64).expect("invariant: the delivery capacity 64 is nonzero") },
            ),
            scroll: Vec::new(),
            parked: super::parked::Shelf::new(PARKED_THREADS, PARKED_BYTES),
            hold: None,
            pending: None,
            reply_tail: None,
            settle: super::announce::SettleWatch::Unwatched,
            clock: core.clock().clone(),
            unfolded: Unfolded::Nothing,
            mentioned: Mentioned::default(),
        }
    }

    pub fn sync_screen(&mut self, core: &mut Core) {
        self.finish_events(core);
        match core.workspace_screen().clone() {
            Screen::Thread { host, thread } => {
                let current = core.host(&host).map(editor_core::HostData::instance);
                if current.is_none() {
                    if self.open.is_some() {
                        self.close(core);
                    }
                } else if self.open.as_ref() == Some(&(host.clone(), thread.clone()))
                    && self.host_instance == current
                {
                    let switched_back = self.pending.take().is_some();
                    if std::mem::take(&mut self.away) | switched_back {
                        self.unread_after = unread_after(core, &host, &thread);
                        self.land_at_latest(core, Vec::new());
                    }
                } else if !self.pending.as_ref().is_some_and(|pending| {
                    pending.origin.host == host
                        && pending.thread == thread
                        && Some(pending.origin.instance) == current
                }) {
                    self.open_thread(core, host, thread);
                }
            }
            Screen::NewThread { .. } => self.close(core),
            Screen::Settings(_) => {}
            Screen::Home
            | Screen::Marketplace
            | Screen::Computers
            | Screen::RemoteDesktop { .. }
            | Screen::Usage => {
                self.away = self.open.is_some();
            }
        }
    }

    pub fn open_thread(&mut self, core: &mut Core, host: HostId, thread: ThreadId) {
        let _span = tracing::info_span!("open_thread", %host, %thread).entered();
        self.away = false;
        let Some(instance) = core.host(&host).map(editor_core::HostData::instance) else {
            self.close(core);
            return;
        };
        if self.pending.is_some()
            && self.open.as_ref() == Some(&(host.clone(), thread.clone()))
            && self.host_instance == Some(instance)
        {
            self.pending = None;
            self.land_at_latest(core, Vec::new());
            return;
        }
        super::open_timing::begin();
        if let Some(parked) = self.parked.take(&(host.clone(), instance, thread.clone())) {
            self.close(core);
            self.resume(core, host, thread, instance, parked);
        } else if let Some((head, page)) = core.cached_conversation(&host, &thread) {
            self.close(core);
            let (mut view, _) = ThreadView::open(thread.clone());
            drop(view.apply_page(Fetch::Tail, page));
            view.validated = Some(head);
            let effects = view.resume();
            self.install(core, host, thread, instance, view, None);
            self.land_at_latest(core, effects);
        } else if self.holds()
            && !core
                .host_if_instance(&host, instance)
                .is_some_and(|data| data.is_provisional(&thread))
        {
            self.hold(core, host, thread, instance);
        } else {
            self.close(core);
            let (view, effects) = ThreadView::open(thread.clone());
            self.install(core, host, thread, instance, view, Some(Landing::Loading));
            self.perform(core, effects);
        }
    }

    fn install(
        &mut self,
        core: &mut Core,
        host: HostId,
        thread: ThreadId,
        instance: HostInstance,
        mut view: ThreadView,
        landing: Option<Landing>,
    ) {
        self.unread_after = unread_after(core, &host, &thread);
        let Some(host_data) = core.host_mut_if_instance(&host, instance) else {
            return;
        };
        host_data.observe_thread(Some(thread.clone()));
        self.hold = Some(host_data.hold_thread(&thread));
        view.sync_live(host_data);
        self.unfolded = Unfolded::Nothing;
        self.mentioned = Mentioned::default();
        self.mentioned.learn(view.items.values().map(Arc::as_ref));
        self.open = Some((host, thread));
        self.host_instance = Some(instance);
        self.view = Some(view);
        self.load_error = None;
        self.landing = landing;
        self.rebuild(core);
    }

    fn resume(
        &mut self,
        core: &mut Core,
        host: HostId,
        thread: ThreadId,
        instance: HostInstance,
        parked: ParkedThread,
    ) {
        let ParkedThread {
            mut view,
            projections,
            row_heights,
            _hold,
        } = parked;
        let effects = view.resume();
        self.projections = projections;
        self.row_heights = row_heights;
        self.install(core, host, thread, instance, view, None);
        self.land_at_latest(core, effects);
    }

    fn land_at_latest(&mut self, core: &Core, effects: Vec<Effect>) {
        let Some(view) = &mut self.view else {
            return;
        };
        let jump = match self.landing {
            Some(Landing::Loading) => Vec::new(),
            Some(Landing::Settling { .. } | Landing::Measuring) | None => view.jump(Jump::Latest),
        };
        if jump.iter().any(|effect| matches!(effect, Effect::Fetch(_))) {
            self.landing = Some(Landing::Loading);
        }
        if self.landing.is_none() && !self.rows.is_empty() {
            self.reveal_started = None;
            self.landing = Some(Landing::Settling {
                since: self.clock.now(),
            });
        }
        self.pin_to_end(core, effects.into_iter().chain(jump));
    }

    pub fn follow_sent(&mut self, core: &Core) {
        let Some(view) = &mut self.view else {
            return;
        };
        let effects = view.jump(Jump::Latest);
        self.pin_to_end(core, effects);
    }

    fn pin_to_end(&mut self, core: &Core, effects: impl IntoIterator<Item = Effect>) {
        for effect in effects {
            match effect {
                Effect::ScrollToEnd => self.scroll.push(ScrollAction::Tail),
                effect @ (Effect::Fetch(_) | Effect::ScrollTo(_)) => {
                    self.perform(core, vec![effect]);
                }
            }
        }
    }

    fn holds(&self) -> bool {
        self.open.is_some()
            && self.agent.is_none()
            && self.load_error.is_none()
            && self.landing.is_none()
    }

    fn issue_generation(issued: &mut u64) -> u64 {
        *issued = issued.wrapping_add(1);
        *issued
    }

    fn hold(&mut self, core: &Core, host: HostId, thread: ThreadId, instance: HostInstance) {
        let (view, effects) = ThreadView::open(thread.clone());
        let origin = Origin {
            host,
            instance,
            generation: Self::issue_generation(&mut self.issued),
        };
        let Some(page) = effects.into_iter().find_map(|effect| match effect {
            Effect::Fetch(fetch) => self.spawn_page(core, &origin, &thread, fetch),
            Effect::ScrollToEnd | Effect::ScrollTo(_) => None,
        }) else {
            return;
        };
        let sender = self.delivery.sender();
        let held = origin.clone();
        let timeout = AbortOnDropHandle::new(runtime().spawn(async move {
            editor_core::runtime::defer(HOLD).await;
            sender.offer(Completion::Held { origin: held }).await;
        }));
        self.pending = Some(Pending {
            origin,
            thread,
            view,
            page,
            _timeout: timeout,
        });
    }

    fn commit(&mut self, core: &mut Core) {
        let Some(Pending {
            origin,
            thread,
            view,
            page,
            ..
        }) = self.pending.take()
        else {
            return;
        };
        let superseded = self.issued != origin.generation;
        self.close(core);
        if superseded {
            self.open_thread(core, origin.host, thread);
            return;
        }
        self.generation = origin.generation;
        self.install(
            core,
            origin.host,
            thread,
            origin.instance,
            view,
            Some(Landing::Loading),
        );
        self.page_task = Some(page);
    }

    fn park(&mut self) {
        let parkable = self.agent.is_none() && self.load_error.is_none() && self.landing.is_none();
        let (Some((host, thread)), Some(instance)) = (&self.open, self.host_instance) else {
            return;
        };
        let Some(mut view) = self.view.take().filter(|_| parkable) else {
            return;
        };
        view.abandon_answers();
        let parked = ParkedThread {
            view,
            projections: std::mem::take(&mut self.projections),
            row_heights: std::mem::take(&mut self.row_heights),
            _hold: self.hold.take(),
        };
        let bytes = parked.bytes();
        self.parked
            .put((host.clone(), instance, thread.clone()), parked, bytes);
    }

    fn close(&mut self, core: &mut Core) {
        self.pending = None;
        self.park();
        self.hold = None;
        self.generation = Self::issue_generation(&mut self.issued);
        self.page_task = None;
        self.awaiting_thread = None;
        self.reply_tail = None;
        self.settle = super::announce::SettleWatch::Unwatched;
        self.work_task = None;
        self.agent_task = None;
        self.abandon_answers();
        self.work_reading = None;
        self.work_boundaries.clear();
        self.landing = None;
        self.reveal_started = None;
        self.away = false;
        self.scroll.clear();
        self.disclosures = DisclosureState::default();
        self.question_pages.clear();
        self.question_collection.clear();
        self.sources.clear();
        self.projections.clear();
        self.body_versions.clear();
        self.reveal = Rc::new(RefCell::new(super::admission::RevealQueue::default()));
        self.reveal_frontier = None;
        self.arrivals = Rc::new(RefCell::new(HashMap::new()));
        self.visible_items.clear();
        self.mounted_rows.clear();
        self.mounted_for = None;
        self.row_heights.clear();
        self.load_error = None;
        self.agent = None;
        if let Some((host, _)) = self.open.take() {
            if let Some(instance) = self.host_instance.take()
                && let Some(host) = core.host_mut_if_instance(&host, instance)
            {
                host.observe_thread(None);
            }
            self.view = None;
            self.rows = Shared::default();
            self.runs = Shared::default();
        }
    }

    pub fn sync_question_pages(
        &mut self,
        core: &Core,
        panel: &editor_composer::questionnaire::QuestionnairePanel,
    ) {
        self.question_pages.sync(
            core,
            self.open.as_ref().map(|(host, _)| host),
            self.host_instance,
            panel,
        );
    }

    #[cfg(feature = "qualification")]
    pub fn items(&self) -> impl Iterator<Item = &Item> {
        self.view
            .iter()
            .flat_map(|view| view.items.values().map(Arc::as_ref))
    }

    pub fn selection_scope(&self) -> Option<String> {
        let (host, thread) = self.open.as_ref()?;
        Some(format!(
            "{host}/{thread}/{}",
            self.agent.as_ref().map_or("root", ItemId::as_str)
        ))
    }

    #[must_use]
    pub fn wants_skill_catalog(&self) -> Option<(&HostId, HostInstance)> {
        let (host, _) = self.open.as_ref()?;
        let instance = self.host_instance?;
        self.mentioned.skills.then_some((host, instance))
    }

    #[must_use]
    pub const fn mentions_threads(&self) -> bool {
        self.mentioned.threads
    }

    pub(crate) fn work_idle(&self) -> bool {
        self.work_reading.is_none()
    }

    pub(crate) fn landed(&mut self) {
        if let Some(landing) = self.landing.take() {
            self.reveal_started = match landing {
                Landing::Loading => Some(self.clock.now()),
                Landing::Settling { since } => Some(since),
                Landing::Measuring => None,
            };
        }
    }

    pub fn skip_reveal(&mut self) {
        self.reveal_started = None;
    }

    pub fn reveal(&self, now: Instant) -> f32 {
        if self.is_landing() {
            return 0.0;
        }
        self.reveal_started.map_or(1.0, |at| {
            editor_ui::motion::MotionCurve::EaseOut
                .sample_f32(now.saturating_duration_since(at).as_secs_f64() / REVEAL.as_secs_f64())
        })
    }

    pub fn landing_deadline(&self) -> Option<Instant> {
        match self.landing {
            Some(Landing::Settling { since }) => Some(since + LANDING_SETTLE),
            Some(Landing::Loading | Landing::Measuring) | None => None,
        }
    }

    pub fn landing_wait(&self) -> Option<std::time::Duration> {
        self.landing_deadline()
            .map(|deadline| deadline.saturating_duration_since(self.clock.now()))
    }

    pub fn expire_landing(&mut self) -> bool {
        let now = self.clock.now();
        if self
            .landing_deadline()
            .is_some_and(|deadline| now >= deadline)
        {
            self.landing = Some(Landing::Measuring);
            return true;
        }
        false
    }

    pub fn is_landing(&self) -> bool {
        self.agent.is_none()
            && self.load_error.is_none()
            && self.view.is_some()
            && self.landing.is_some()
    }

    pub fn scroll_actions(&mut self) -> Vec<ScrollAction> {
        std::mem::take(&mut self.scroll)
    }

    pub fn viewport(&mut self, core: &Core, input: Input) {
        if let Some(view) = &mut self.view {
            let effects = view.handle(&input);
            self.perform(core, effects);
        }
    }

    pub fn jump(&mut self, core: &Core, jump: Jump) {
        if let Some(view) = &mut self.view {
            let effects = view.jump(jump);
            self.perform(core, effects);
        }
    }

    pub fn reveal_row(&mut self, index: usize) {
        if let Some((row, _)) = self.rows.get(index) {
            self.scroll.push(ScrollAction::Row(row.key()));
        }
    }

    pub(crate) fn jump_row(&self, position: Seq) -> Option<usize> {
        let view = self.view.as_ref()?;
        let starts: Vec<_> = self
            .rows
            .iter()
            .map(|(row, _)| row.anchor().and_then(|id| view.position_of(id)))
            .collect();
        let after = starts
            .iter()
            .position(|start| start.is_some_and(|start| start >= position));
        match after {
            Some(index) if starts[index] == Some(position) => Some(index),
            _ => starts[..after.unwrap_or(starts.len())]
                .iter()
                .rposition(Option::is_some)
                .or(after),
        }
    }

    #[track_caller]
    fn rebuild(&mut self, core: &Core) {
        let caller_line = std::panic::Location::caller().line();
        let _span = editor_core::diagnostics::rebuild_stats::span("conv_rebuild");
        self.catch_up(core);
        let run = self
            .open
            .as_ref()
            .and_then(|(host, thread)| {
                core.host_if_instance(host, self.host_instance?)?
                    .runs
                    .get(thread)
            })
            .cloned();
        if let (Some(view), Some(run)) = (&mut self.view, &run) {
            view.remember_run(run.clone());
        }
        let shown_at = self.landing.is_none().then(|| self.clock.now());
        if let (Some(view), Some((host, thread)), Some(instance)) =
            (&mut self.view, &self.open, self.host_instance)
            && let Some(host) = core.host_if_instance(host, instance)
        {
            view.sync_local(host.acknowledged_messages(thread), shown_at);
            view.set_background_work(host.has_background_work(thread));
        }
        if let Some(view) = &mut self.view {
            view.prune_answers();
        }
        if let Some(view) = &self.view {
            self.arrivals
                .borrow_mut()
                .retain(|id, _| view.item(id).is_some());
            self.sources.retain(core, |id| view.shared_item(id));
            self.question_collection
                .retain(core, |id| view.shared_item(id));
            let fold_started = Instant::now();
            let folded = fold::fold(view, run.as_ref(), self.agent.as_ref());
            let fold_time = fold_started.elapsed();
            if self.landing.is_none()
                && view.viewport.state().is_following()
                && let Some((run, turn)) = finished_run(&self.runs, &folded.runs)
            {
                self.disclosures
                    .toggle(self.rows.clone(), run.clone(), turn, self.clock.now());
            }
            let sections = fold::sections(&folded.rows, &self.disclosures.runs());
            let expand_started = Instant::now();
            let fold::Expansion {
                rows: expanded,
                work,
            } = fold::expand(view, folded.rows, &folded.runs);
            self.work_boundaries = work;
            let expanded = match self.unread_after.filter(|_| self.agent.is_none()) {
                Some(after) => fold::mark_unread(expanded, view, &folded.turns, after),
                None => expanded,
            };
            let expand_time = expand_started.elapsed();
            let project_started = Instant::now();
            self.body_versions = body_versions(&expanded);
            let projected = self.projections.expand(
                expanded,
                |id, slot| slot.inline_text(view.item(id)?).map(str::to_owned),
                |id, slot| shape_source(view, id, slot),
            );
            let rows =
                self.disclosures
                    .arrange(projected, &sections, &self.row_heights, self.clock.now());
            if self.rows != rows {
                self.scroll.extend(end_hold(view, &self.rows, &rows));
                self.rows = Shared::new(rows);
                self.rows_epoch = next_rows_epoch();
                self.retain_row_heights();
            }
            self.frozen_at = if self.reachable(core) {
                None
            } else {
                Some(self.frozen_at.unwrap_or_else(|| core.clock().timestamp()))
            };
            self.runs = Shared::new(match self.frozen_at {
                None => folded.runs,
                Some(at) => fold::frozen(folded.runs, at),
            });
            self.turns = Shared::new(folded.turns);
            super::open_timing::rebuilt(
                caller_line,
                fold_time,
                expand_time,
                project_started.elapsed(),
                self.rows.len(),
            );
        } else {
            if !self.rows.is_empty() {
                self.rows = Shared::default();
                self.rows_epoch = next_rows_epoch();
            }
            self.runs = Shared::default();
            self.turns = Shared::default();
        }
        self.follow_reply_tail(core);
    }

    fn follow_reply_tail(&mut self, core: &Core) {
        let now = self.clock.timestamp();
        self.settle = super::announce::observe_settle(&self.settle, self.view.as_ref(), now);
        let wanted = self
            .view
            .as_ref()
            .and_then(|view| super::announce::finished_stored_reply(view, &self.settle, now));
        let Some(reply) = wanted else {
            self.reply_tail = None;
            return;
        };
        if self
            .reply_tail
            .as_ref()
            .is_some_and(|tail| *tail.reply() == reply)
        {
            return;
        }
        let (Some((host, _)), Some(instance)) = (&self.open, self.host_instance) else {
            unreachable!(
                "invariant: a conversation showing a thread view has that thread open on a Forge instance"
            );
        };
        let (offset, limit) = reply.tail_query();
        let Some(read) = core
            .source_provider(host, instance)
            .and_then(|provider| provider.content_range(reply.source().clone(), offset, limit))
        else {
            let (_, thread) = self
                .open
                .as_ref()
                .expect("invariant: a conversation showing a thread view has that thread open");
            self.reply_tail = Some(super::announce::ReplyTail::settle(
                thread,
                reply,
                super::announce::TailRead::Unavailable,
            ));
            return;
        };
        let origin = Origin {
            host: host.clone(),
            instance,
            generation: self.generation,
        };
        let sender = self.delivery.sender();
        let reading = reply.clone();
        let task = AbortOnDropHandle::new(runtime().spawn(async move {
            let read = super::announce::TailRead::Fetched(read.await);
            sender
                .offer(Completion::ReplyTail {
                    origin,
                    reply: reading,
                    read,
                })
                .await;
        }));
        self.reply_tail = Some(super::announce::ReplyTail::Reading { reply, _task: task });
    }

    fn retain_row_heights(&mut self) {
        let current: HashSet<RowKey> = self.rows.iter().map(|(row, _)| row.key()).collect();
        self.row_heights.retain(|key, _| {
            current.contains(key)
                || self.mounted_rows.contains(key)
                || self.disclosures.disclosure_clips.contains_key(key)
        });
    }

    pub(crate) fn observe_visible_rows(
        &mut self,
        range: std::ops::Range<usize>,
        mounted: std::ops::Range<usize>,
    ) {
        if let Some(view) = &mut self.view {
            view.observe_density(self.rows.len());
        }
        self.visible_items.clear();
        for (row, _) in self
            .rows
            .iter()
            .skip(range.start)
            .take(range.end.saturating_sub(range.start))
        {
            if let Some(id) = row.anchor() {
                self.visible_items.insert(id.clone());
            }
        }
        let mounted_for = (self.rows_epoch, mounted.start, mounted.end);
        if self.mounted_for != Some(mounted_for) {
            self.mounted_for = Some(mounted_for);
            self.mounted_rows = self
                .rows
                .iter()
                .skip(mounted.start)
                .take(mounted.end.saturating_sub(mounted.start))
                .map(|(row, _)| row.key())
                .collect();
        }
    }

    pub fn advance_disclosure_frame(&mut self, core: &Core, now: Instant, reduce_motion: bool) {
        let frame = self.disclosures.advance_disclosures(
            &self.rows,
            &self.row_heights,
            self.view.as_ref().map(|view| (view, &*self.turns)),
            now,
            reduce_motion,
        );
        if frame.refold {
            self.rebuild(core);
        }
        if !frame.changed.is_empty() {
            let changed: HashSet<_> = frame.changed.iter().collect();
            for (row, version) in self.rows.make_mut() {
                if changed.contains(&row.key()) {
                    *version = version.wrapping_add(1);
                }
            }
            self.rows_epoch = next_rows_epoch();
        }
        for key in &frame.released {
            if !self.mounted_rows.contains(key)
                && !self.disclosures.disclosure_clips.contains_key(key)
            {
                self.row_heights.remove(key);
            }
        }
    }

    pub(crate) fn observe_live_preparation(
        &self,
        core: &Core,
        binding: &super::live::LiveBinding,
        blocks: usize,
    ) -> bool {
        if !binding.scope.current(self, core) {
            return false;
        }
        let Some(view) = self.view.as_ref() else {
            return false;
        };
        if view.item(&binding.item).is_none() {
            return false;
        }
        let now = self.clock.now();
        let fresh = view.ui.get(&binding.item).is_some_and(|ui| ui.fresh(now));
        let caught_up = binding.current(self, core);
        let mut arrivals = self.arrivals.borrow_mut();
        if !arrivals.contains_key(&binding.item) && arrivals.len() >= 128 {
            return false;
        }
        let arrival = arrivals
            .entry(binding.item.clone())
            .or_insert_with(|| super::admission::LiveBlockArrivals::baseline(0, now));
        arrival.prepared(blocks.max(1), caught_up, fresh, now);
        for (row, _) in self.rows.iter() {
            if self.mounted_rows.contains(&row.key())
                && let Row::Text {
                    id,
                    slot: fold::Slot::Prose,
                    block,
                    ..
                } = row.semantic()
                && *id == binding.item
            {
                arrival.claim(*block);
            }
        }
        true
    }

    fn observe_live_prose_arrival(&self, id: &ItemId) {
        if !self.visible_items.contains(id) {
            return;
        }
        let key = super::presentation::BodyKey {
            item: id.clone(),
            slot: fold::Slot::Prose,
        };
        let blocks = self.projections.leaf_count(&key).unwrap_or(0);
        let now = self.clock.now();
        let mut arrivals = self.arrivals.borrow_mut();
        if !arrivals.contains_key(id)
            && arrivals.len() >= 128
            && let Some(oldest) = arrivals
                .iter()
                .min_by_key(|(id, arrival)| (arrival.seen, (*id).clone()))
                .map(|(id, _)| id.clone())
        {
            arrivals.remove(&oldest);
        }
        arrivals
            .entry(id.clone())
            .or_insert_with(|| super::admission::LiveBlockArrivals::baseline(blocks, now))
            .observed(now);
    }

    pub(crate) fn publish_projections(
        &mut self,
        core: &Core,
        scope: &super::presentation::PresentationScope,
        batch: impl IntoIterator<
            Item = (
                super::presentation::BodyKey,
                super::projection::BodyProjection,
            ),
        >,
    ) -> bool {
        let mut published = false;
        let mut bodies = 0;
        for (key, projection) in batch {
            if !scope.current(self, core)
                || self.body_versions.get(&key) != Some(&projection.version)
                || projection.leaves.end < projection.leaves.start
            {
                continue;
            }
            let accepted = self.projections.publish(key, projection);
            bodies += usize::from(accepted);
            published |= accepted;
        }
        if published {
            self.rebuild(core);
            super::open_timing::projections_published(bodies, self.rows.len());
        }
        published
    }

    pub(crate) fn body_shape(
        &self,
        key: &super::presentation::BodyKey,
    ) -> Option<&Arc<editor_ui::markdown::ShapedSource>> {
        self.projections.shape_of(key)
    }

    pub fn body_version(&self, key: &super::presentation::BodyKey) -> Option<u64> {
        self.body_versions.get(key).copied()
    }

    fn perform(&mut self, core: &Core, effects: Vec<Effect>) {
        for effect in effects {
            match effect {
                Effect::Fetch(fetch) => self.fetch(core, fetch),
                Effect::ScrollToEnd => self.scroll.push(ScrollAction::End),
                Effect::ScrollTo(position) => self.scroll.push(ScrollAction::To(position)),
            }
        }
    }

    fn fetch(&mut self, core: &Core, fetch: Fetch) {
        let Some((host, thread)) = &self.open else {
            return;
        };
        let Some(instance) = self.host_instance else {
            return;
        };
        let origin = Origin {
            host: host.clone(),
            instance,
            generation: self.generation,
        };
        let thread = thread.clone();
        if core
            .host_if_instance(host, instance)
            .is_some_and(|data| data.is_provisional(&thread))
        {
            self.awaiting_thread = Some(fetch);
            self.landed();
            return;
        }
        self.awaiting_thread = None;
        if let Some(task) = self.spawn_page(core, &origin, &thread, fetch) {
            self.page_task = Some(task);
        }
    }

    fn spawn_page(
        &self,
        core: &Core,
        origin: &Origin,
        thread: &ThreadId,
        fetch: Fetch,
    ) -> Option<AbortOnDropHandle<()>> {
        let host = core.host_if_instance(&origin.host, origin.instance)?;
        let validated = host.snapshot_head();
        let cached = (fetch == Fetch::Refresh && self.agent.is_none())
            .then(|| core.cached_conversation(&origin.host, thread))
            .flatten();
        let client = host.client.clone();
        let thread = thread.clone();
        let agent = self.agent.clone();
        let origin = origin.clone();
        let limit = self.view.as_ref()?.page_limit(fetch, self.is_landing());
        let sender = self.delivery.sender();
        let asked = Instant::now();
        let span = tracing::info_span!("thread_page", host = %origin.host, %thread);
        Some(AbortOnDropHandle::new(runtime().spawn(
            tracing::Instrument::instrument(
                async move {
                    let result = match agent {
                        Some(agent) => {
                            client
                                .agent_items(&thread, &agent, &thread::query(fetch, thread::PAGE))
                                .await
                        }
                        None if let Some((since, previous)) = cached => client
                            .refresh_transcript(&thread, &thread::query(fetch, limit), since)
                            .await
                            .map(|fresh| {
                                fresh.map_or(previous, |page| thread::contiguous_page(fetch, page))
                            }),
                        None => client
                            .transcript(&thread, &thread::query(fetch, limit))
                            .await
                            .map(|page| thread::contiguous_page(fetch, page)),
                    };
                    sender
                        .offer(Completion::Page {
                            origin,
                            fetch,
                            validated,
                            asked,
                            result,
                        })
                        .await;
                },
                span,
            ),
        )))
    }

    pub fn load_activity(&mut self, core: &Core) {
        if self.load_error.is_none()
            && self.work_idle()
            && let Some(view) = &self.view
            && view.thread == artisan_api::ProjectId::scratch().conversation()
            && let Some((&first, span)) = view.work.last_key_value()
            && view.items.range(span.last..).take(100).count() < 100
        {
            self.load_work(core, first);
        }
    }

    pub(crate) fn load_work(&mut self, core: &Core, first: Seq) {
        if self.work_reading.is_some() || self.agent.is_some() {
            return;
        }
        let (Some((host, thread)), Some(view)) = (&self.open, &self.view) else {
            return;
        };
        let (Some(host), Some(span)) = (
            self.host_instance
                .and_then(|instance| core.host_if_instance(host, instance)),
            view.work.get(&first),
        ) else {
            return;
        };
        let client = host.client.clone();
        let thread = thread.clone();
        let query = thread::work_query(span);
        let origin = Origin {
            host: host.id.clone(),
            instance: host.instance(),
            generation: self.generation,
        };
        let sender = self.delivery.sender();
        self.work_reading = Some(first);
        self.work_task = Some(AbortOnDropHandle::new(runtime().spawn(async move {
            let result = client.work(&thread, &query).await;
            sender
                .offer(Completion::Work {
                    origin,
                    first,
                    result,
                })
                .await;
        })));
    }

    pub fn retry_load(&mut self, core: &Core) {
        let Some(failure) = self.load_error.take() else {
            return;
        };
        match failure {
            LoadFailure::Page { fetch, .. } => {
                let effects = match &mut self.view {
                    Some(view) => view.retry_page(fetch),
                    None => return,
                };
                self.perform(core, effects);
            }
            LoadFailure::Work { first, .. } => self.load_work(core, first),
            LoadFailure::Agent { agent, .. } => {
                self.agent = None;
                self.open_agent(core, Some(agent));
            }
            failure @ LoadFailure::Ancestry { .. } => self.load_error = Some(failure),
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "switching agents resets every per-agent task and reading in one place so none is left behind"
    )]
    pub fn open_agent(&mut self, core: &Core, agent: Option<ItemId>) {
        if self.agent == agent {
            return;
        }
        self.generation = Self::issue_generation(&mut self.issued);
        self.page_task = None;
        self.agent_task = None;
        self.work_task = None;
        self.work_reading = None;
        self.abandon_answers();
        self.load_error = None;
        self.disclosures = DisclosureState::default();
        self.question_pages.clear();
        self.question_collection.clear();
        self.sources.clear();
        self.projections.clear();
        self.body_versions.clear();
        self.reveal = Rc::new(RefCell::new(super::admission::RevealQueue::default()));
        self.reveal_frontier = None;
        self.arrivals = Rc::new(RefCell::new(HashMap::new()));
        self.visible_items.clear();
        self.mounted_rows.clear();
        self.mounted_for = None;
        self.row_heights.clear();
        let context = agent
            .as_ref()
            .and_then(|id| self.view.as_ref()?.shared_item(id));
        self.agent.clone_from(&agent);
        let effects = if let Some(view) = &mut self.view {
            view.context = Shared::new(
                context
                    .into_iter()
                    .map(|item| (item.id.clone(), item))
                    .collect(),
            );
            view.reset()
        } else {
            Vec::new()
        };
        self.rows = Shared::default();
        self.runs = Shared::default();
        if let (Some(agent), Some((host, thread))) = (agent, self.open.as_ref()) {
            if let Some(host) = self
                .host_instance
                .and_then(|instance| core.host_if_instance(host, instance))
            {
                let client = host.client.clone();
                let thread = thread.clone();
                let origin = Origin {
                    host: host.id.clone(),
                    instance: host.instance(),
                    generation: self.generation,
                };
                let sender = self.delivery.sender();
                self.agent_task = Some(AbortOnDropHandle::new(runtime().spawn(async move {
                    let mut context = BTreeMap::new();
                    let mut next = Some(agent.clone());
                    let mut error = None;
                    for _ in 0..16 {
                        let Some(id) = next.take() else { break };
                        if context.contains_key(&id) {
                            error = Some(LoadFailure::Ancestry {
                                problem: Problem::new(
                                    "This agent's ancestry loops back on itself, so it can't be shown.",
                                ),
                            });
                            break;
                        }
                        match client.item(&id).await {
                            Ok(item)
                                if item.thread_id == thread
                                    && matches!(item.kind, ItemKind::Agent { .. }) =>
                            {
                                next.clone_from(&item.parent_id);
                                context.insert(id, Arc::new(item));
                            }
                            Ok(_) => {
                                error = Some(LoadFailure::Ancestry {
                                    problem: Problem::new("This agent doesn't belong to this thread."),
                                });
                                break;
                            }
                            Err(err) => {
                                error = Some(LoadFailure::Agent {
                                    agent: agent.clone(),
                                    problem: Problem::calling_forge("Couldn't load this agent.", &err),
                                });
                                break;
                            }
                        }
                    }
                    if next.is_some() {
                        error = Some(LoadFailure::Ancestry {
                            problem: Problem::new(
                                "This agent is nested more than 16 levels deep, too deep to show.",
                            ),
                        });
                    }
                    sender
                        .offer(Completion::Agent {
                            origin,
                            context,
                            error,
                            effects,
                        })
                        .await;
                })));
            }
        } else {
            self.perform(core, effects);
        }
        self.rebuild(core);
        self.scroll.push(ScrollAction::End);
    }

    pub fn agent_trail(&self) -> Vec<(ItemId, String)> {
        let (Some(view), Some(agent)) = (&self.view, &self.agent) else {
            return Vec::new();
        };
        let mut trail = Vec::new();
        let mut next = Some(agent);
        while let Some(id) = next.take() {
            let Some(item) = view.item(id) else { break };
            if let Some(label) = item.agent_label() {
                trail.push((id.clone(), label));
            }
            next = item.parent_id.as_ref();
            if trail.len() > 16 {
                break;
            }
        }
        trail.reverse();
        trail
    }

    pub(crate) fn toggle_work(
        &mut self,
        core: &Core,
        run: &RunId,
        open: bool,
        reduce_motion: bool,
        now: Instant,
    ) {
        let turn = if open { Turn::Open } else { Turn::Close };
        if !reduce_motion {
            self.disclosures
                .toggle(self.rows.clone(), run.clone(), turn, now);
        }
        let in_place = open
            && self.runs.get(run).is_some_and(|summary| !summary.live())
            && self.read_in_place(core);
        self.disclosures.turning = if in_place {
            Turning::InPlace
        } else {
            Turning::Moving
        };
        if let Some(view) = &mut self.view {
            view.work_open.make_mut().insert(run.clone(), open);
            self.rebuild(core);
        }
        if in_place {
            self.scroll.push(ScrollAction::Stay);
        }
    }

    fn read_in_place(&mut self, core: &Core) -> bool {
        let Some(view) = &self.view else {
            return false;
        };
        let visible = || {
            self.visible_items
                .iter()
                .filter_map(|id| view.position_of(id))
        };
        let (Some(anchor), Some(through)) = (visible().min(), visible().max()) else {
            return false;
        };
        let following = view.viewport.state().is_following();
        if following {
            self.viewport(core, Input::ScrolledAway { anchor, through });
        }
        following || self.turns_in_place()
    }

    #[must_use]
    pub fn turns_in_place(&self) -> bool {
        self.disclosures.turning == Turning::InPlace
    }

    #[must_use]
    pub fn take_turned(&mut self) -> bool {
        if self.disclosures.turning == Turning::Settled
            || self.disclosures.moving()
            || self
                .work_boundaries
                .iter()
                .any(|boundary| boundary.demand == fold::WorkDemand::Visible)
        {
            return false;
        }
        self.disclosures.turning = Turning::Settled;
        self.view
            .as_ref()
            .is_some_and(|view| !view.viewport.state().is_following())
    }

    pub(crate) fn toggle_item(&mut self, core: &Core, id: &ItemId, open: bool) {
        if let Some(view) = &mut self.view {
            view.ui.make_mut().entry(id.clone()).or_default().expanded = Some(open);
            self.rebuild(core);
        }
    }

    fn abandon_answers(&mut self) {
        if let Some(view) = &mut self.view {
            view.abandon_answers();
        }
    }

    pub(crate) fn answer(&mut self, core: &Core, item: ItemId, answer: Answer) {
        let Some((host, _)) = &self.open else { return };
        let Some(host) = self
            .host_instance
            .and_then(|instance| core.host_if_instance(host, instance))
        else {
            return;
        };
        let Some(view) = &mut self.view else { return };
        if view.answer_blocks(&item) {
            return;
        }
        let asked = view.asked_seq(&item);
        let request = AnswerRequest(self.next_answer);
        self.next_answer = self.next_answer.wrapping_add(1);
        let client = host.client.clone();
        let origin = Origin {
            host: host.id.clone(),
            instance: host.instance(),
            generation: self.generation,
        };
        let sender = self.delivery.sender();
        let id = item.clone();
        let task = AbortOnDropHandle::new(runtime().spawn(async move {
            let result = client.answer(&id, &answer).await;
            sender
                .offer(Completion::Answer {
                    origin,
                    item: id,
                    request,
                    result,
                })
                .await;
        }));
        view.answers.make_mut().insert(
            item,
            ItemAnswer::Sending {
                request,
                asked,
                _task: Arc::new(task),
            },
        );
        self.rebuild(core);
    }

    pub fn core_event(&mut self, core: &mut Core, event: &CoreEvent, watched: bool) {
        match event {
            CoreEvent::ScreenChanged | CoreEvent::HostsChanged => self.sync_screen(core),
            CoreEvent::Host { host, event }
                if self.open.as_ref().is_some_and(|(open, _)| open == host) =>
            {
                self.host_event(core, event, watched);
            }
            CoreEvent::SettingsChanged
            | CoreEvent::AccessChanged
            | CoreEvent::McpSignInChanged
            | CoreEvent::OpenUrl(_)
            | CoreEvent::Account(_)
            | CoreEvent::Host { .. } => {}
        }
    }

    pub fn finish_events(&mut self, core: &Core) {
        if self.unfolded != Unfolded::Nothing {
            self.rebuild(core);
        }
    }

    fn catch_up(&mut self, core: &Core) {
        let unfolded = std::mem::take(&mut self.unfolded);
        let (Some((host_id, thread)), Some(view)) = (&self.open, &mut self.view) else {
            return;
        };
        let Some(host) = self
            .host_instance
            .and_then(|instance| core.host_if_instance(host_id, instance))
        else {
            return;
        };
        match unfolded {
            Unfolded::Nothing => {}
            Unfolded::Rows => view.sync_live(host),
            Unfolded::StoredItems => {
                view.sync_live(host);
                if self.agent.is_none()
                    && let Some(page) = view.latest_page()
                {
                    core.remember_conversation(host_id, thread, view.validated, page);
                }
            }
        }
    }

    fn unfold(&mut self, change: Unfolded) {
        self.unfolded = match (self.unfolded, change) {
            (Unfolded::StoredItems, _) | (_, Unfolded::StoredItems) => Unfolded::StoredItems,
            (Unfolded::Rows, _) | (_, Unfolded::Rows) => Unfolded::Rows,
            (Unfolded::Nothing, Unfolded::Nothing) => Unfolded::Nothing,
        };
    }

    fn fetch_once_created(&mut self, core: &Core, changed: &ThreadId) {
        if let (Some((host_id, thread)), Some(instance)) = (&self.open, self.host_instance)
            && changed == thread
            && self.awaiting_thread.is_some()
            && core
                .host_if_instance(host_id, instance)
                .is_some_and(|host| !host.is_provisional(thread))
            && let Some(fetch) = self.awaiting_thread.take()
        {
            self.fetch(core, fetch);
        }
    }

    fn connection_changed(&mut self, core: &Core) {
        if self.reachable(core) == self.frozen_at.is_some() {
            self.unfold(Unfolded::Rows);
        }
    }

    fn reachable(&self, core: &Core) -> bool {
        self.open
            .as_ref()
            .zip(self.host_instance)
            .is_some_and(|((host, _), instance)| {
                core.host_if_instance(host, instance)
                    .is_some_and(|host| host.status == editor_core::ConnectionStatus::Live)
            })
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one exhaustive list of the host events a conversation follows"
    )]
    fn host_event(&mut self, core: &Core, event: &HostEvent, watched: bool) {
        if let HostEvent::ThreadChanged { thread_id, .. } = event {
            self.fetch_once_created(core, thread_id);
        }
        let Some((host_id, thread)) = &self.open else {
            return;
        };
        let Some(host) = self
            .host_instance
            .and_then(|instance| core.host_if_instance(host_id, instance))
        else {
            return;
        };
        if matches!(event, HostEvent::Reset) && self.agent_task.is_some() && self.agent.is_some() {
            let agent = self.agent.take();
            self.open_agent(core, agent);
            return;
        }
        let Some(view) = &mut self.view else { return };
        let thread = thread.clone();
        match event {
            HostEvent::Item(item) => {
                let directed = matches!(&item.kind, ItemKind::Tool { tool: artisan_api::ToolKind::AgentMessage { target: Some(target), direction: artisan_api::MessageDirection::Sent, .. }, .. } if self.agent.as_ref() == Some(target));
                if item.thread_id != thread
                    || (item.parent_id != self.agent
                        && !view.context.contains_key(&item.id)
                        && !directed)
                {
                    return;
                }
                let now = self.clock.now();
                let changed = view.apply_item(
                    Arc::clone(item),
                    (watched && self.landing.is_none()).then_some(now),
                );
                if !changed {
                    return;
                }
                let sent = matches!(
                    item.kind,
                    ItemKind::UserMessage {
                        steer: false,
                        from_agent: None,
                        ..
                    }
                ) && view.ui.get(&item.id).is_some_and(|ui| ui.fresh(now));
                if watched && matches!(item.kind, ItemKind::AssistantMessage { .. }) {
                    self.observe_live_prose_arrival(&item.id);
                }
                if sent {
                    self.reveal.borrow_mut().rush(item.position);
                }
                self.mentioned.learn([item.as_ref()]);
                self.unfold(Unfolded::StoredItems);
            }
            HostEvent::Live { thread_id, target } if thread_id == &thread => {
                let text = host
                    .live_snapshot(&thread, target)
                    .map(|snapshot| thread::LiveText::of(&snapshot));
                if view.update_live(target, text) {
                    if watched && let artisan_api::LiveTarget::Text { item_id } = target {
                        self.observe_live_prose_arrival(item_id);
                    }
                    self.unfold(Unfolded::Rows);
                }
            }
            HostEvent::ThreadChanged {
                thread_id,
                change:
                    ThreadChange::Run
                    | ThreadChange::BackgroundWork
                    | ThreadChange::Presence
                    | ThreadChange::Sending,
            } if thread_id == &thread => self.unfold(Unfolded::Rows),
            HostEvent::Reset => {
                self.parked.retain(|(parked, _, _)| parked != host_id);
                self.generation = Self::issue_generation(&mut self.issued);
                self.page_task = None;
                self.work_task = None;
                self.agent_task = None;
                self.work_reading = None;
                self.landing = self.landing.map(|_| Landing::Loading);
                let effects = view.reset();
                view.sync_live(host);
                self.perform(core, effects);
                self.rebuild(core);
            }
            HostEvent::Changed(HostChange::Connection | HostChange::Metadata) => {
                self.connection_changed(core);
            }
            HostEvent::Changed(
                HostChange::Settings
                | HostChange::Activity
                | HostChange::Projects
                | HostChange::Repository
                | HostChange::Threads
                | HostChange::Engines
                | HostChange::EngineUsage
                | HostChange::Skills
                | HostChange::Prompt
                | HostChange::Browsers
                | HostChange::Wsl
                | HostChange::Preferences
                | HostChange::Rollback
                | HostChange::ForgeUpdate
                | HostChange::Icons,
            )
            | HostEvent::ImagesChanged
            | HostEvent::EngineInstall { .. }
            | HostEvent::ThreadSummaryChanged { .. }
            | HostEvent::WslDistro { .. }
            | HostEvent::ThreadChanged { .. }
            | HostEvent::Live { .. }
            | HostEvent::EditorCall { .. } => {}
        }
    }

    fn accepts(&self, core: &Core, origin: &Origin) -> bool {
        let open = self.open.as_ref().and_then(|(host, _)| {
            self.host_instance
                .map(|instance| (host, instance, self.generation))
        });
        let current = core.host(&origin.host).map(editor_core::HostData::instance);
        completion_is_current(
            (&origin.host, origin.instance, origin.generation),
            open,
            current,
        )
    }

    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }

    pub fn host_instance(&self) -> Option<HostInstance> {
        self.host_instance
    }

    pub fn host_is_current(&self, core: &Core) -> bool {
        self.open
            .as_ref()
            .zip(self.host_instance)
            .is_some_and(|((host, _), instance)| core.host_if_instance(host, instance).is_some())
    }

    pub fn wake_mailbox(&self) -> Option<&aqua::mailbox::Mailbox<()>> {
        self.delivery.wake_mailbox()
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one match routing every kind of completed delivery back into the conversation"
    )]
    pub fn drain(&mut self, core: &mut Core) -> bool {
        let mut changed = false;
        for completion in self.delivery.drain() {
            let committing = match &completion {
                Completion::Held { origin } | Completion::Page { origin, .. } => self
                    .pending
                    .as_ref()
                    .is_some_and(|pending| &pending.origin == origin),
                Completion::Work { .. }
                | Completion::Agent { .. }
                | Completion::Answer { .. }
                | Completion::ReplyTail { .. } => false,
            };
            if committing {
                self.commit(core);
                changed = true;
            }
            match completion {
                Completion::Page {
                    origin,
                    fetch,
                    validated,
                    asked,
                    result,
                } if self.accepts(core, &origin) => {
                    let Some(view) = &mut self.view else { continue };
                    if view.viewport.requested != Some(fetch) {
                        continue;
                    }
                    self.page_task = None;
                    changed = true;
                    let waited = asked.elapsed();
                    if waited >= SLOW_PAGE {
                        tracing::warn!(
                            thread = %view.thread,
                            ?fetch,
                            waited_ms = waited.as_millis(),
                            failed = result.is_err(),
                            "Forge took long to answer a transcript page"
                        );
                    }
                    let mut applied = None;
                    let effects = match result {
                        Ok(page) => {
                            self.load_error = None;
                            if self.landing == Some(Landing::Loading) {
                                self.landing = Some(Landing::Settling {
                                    since: self.clock.now(),
                                });
                            }
                            self.mentioned.learn(&page.items);
                            let (items, spans) = (page.items.len(), page.work.len());
                            if let Some(host) =
                                core.host_mut_if_instance(&origin.host, origin.instance)
                            {
                                host.adopt_runs(&page.runs);
                            }
                            retire_echoes(core, &origin, &view.thread, &page.items);
                            let apply_started = Instant::now();
                            if self.agent.is_none() {
                                view.make_room_for_page(fetch, items + spans, &self.rows);
                            }
                            let effects = view.apply_page(fetch, page);
                            if let Some(host) = core.host_if_instance(&origin.host, origin.instance)
                            {
                                view.sync_live(host);
                            }
                            if self.agent.is_none() && matches!(fetch, Fetch::Tail | Fetch::Refresh)
                            {
                                view.validated = validated;
                                if let Some(page) = view.latest_page() {
                                    core.remember_conversation(
                                        &origin.host,
                                        &view.thread,
                                        view.validated,
                                        page,
                                    );
                                }
                            }
                            applied = Some((items, spans, apply_started.elapsed()));
                            effects
                        }
                        Err(error) => {
                            tracing::warn!(
                                thread = %view.thread,
                                ?fetch,
                                error = %diagnostics::chain(&error),
                                "couldn't load a transcript page"
                            );
                            self.load_error = Some(LoadFailure::Page {
                                fetch,
                                problem: Problem::calling_forge(
                                    LoadFailure::page_headline(fetch),
                                    &error,
                                ),
                            });
                            view.page_failed()
                        }
                    };
                    let rebuild_started = Instant::now();
                    self.rebuild(core);
                    if let Some((items, spans, apply)) = applied {
                        if self.rows.is_empty() {
                            self.landed();
                        }
                        super::open_timing::page_applied(
                            items,
                            spans,
                            apply,
                            rebuild_started.elapsed(),
                            self.rows.len(),
                        );
                    }
                    self.perform(core, effects);
                }
                Completion::Work {
                    origin,
                    first,
                    result,
                } if self.accepts(core, &origin) && self.work_reading == Some(first) => {
                    changed = true;
                    self.work_task = None;
                    self.work_reading = None;
                    let Some(view) = &mut self.view else { continue };
                    match result {
                        Ok(page) => {
                            self.load_error = None;
                            if let Some(host) =
                                core.host_mut_if_instance(&origin.host, origin.instance)
                            {
                                host.adopt_runs(&page.runs);
                            }
                            retire_echoes(core, &origin, &view.thread, &page.items);
                            self.mentioned.learn(&page.items);
                            if view.apply_work(first, page) {
                                self.rebuild(core);
                            }
                        }
                        Err(error) => {
                            tracing::warn!(
                                thread = %view.thread,
                                error = %diagnostics::chain(&error),
                                "couldn't load a run's work"
                            );
                            self.load_error = Some(LoadFailure::Work {
                                first,
                                problem: Problem::calling_forge("Couldn't load this work.", &error),
                            });
                        }
                    }
                }
                Completion::Agent {
                    origin,
                    context,
                    error,
                    effects,
                } if self.accepts(core, &origin) => {
                    self.agent_task = None;
                    if let Some(view) = &mut self.view {
                        for (id, item) in context {
                            if view.context.get(&id).is_none_or(|old| old.seq < item.seq) {
                                view.context.make_mut().insert(id, item);
                                changed = true;
                            }
                        }
                    }
                    if error.is_some() {
                        changed |= self.load_error != error;
                        self.load_error = error;
                    }
                    self.rebuild(core);
                    if self.load_error.is_none() {
                        self.perform(core, effects);
                    }
                }
                Completion::Answer {
                    origin,
                    item,
                    request,
                    result,
                } if self.accepts(core, &origin) => {
                    if let Some(view) = self.view.as_mut().filter(|view| {
                        view.answers
                            .get(&item)
                            .is_some_and(|answer| answer.sent_by(request))
                    }) {
                        changed = true;
                        match result {
                            Ok(()) => view.answered(item),
                            Err(error) => {
                                view.answers
                                    .make_mut()
                                    .insert(item, ItemAnswer::Failed(answer_failure(&error)));
                            }
                        }
                    }
                    self.rebuild(core);
                }
                Completion::ReplyTail {
                    origin,
                    reply,
                    read,
                } if self.accepts(core, &origin)
                    && matches!(
                        &self.reply_tail,
                        Some(super::announce::ReplyTail::Reading { reply: reading, .. }) if *reading == reply
                    ) =>
                {
                    let (_, thread) = self
                        .open
                        .as_ref()
                        .expect("invariant: an accepted completion belongs to the open thread");
                    self.reply_tail = Some(super::announce::ReplyTail::settle(thread, reply, read));
                    changed = true;
                }
                Completion::Held { .. }
                | Completion::Page { .. }
                | Completion::Work { .. }
                | Completion::Agent { .. }
                | Completion::Answer { .. }
                | Completion::ReplyTail { .. } => {}
            }
        }
        changed
    }
}

fn answer_failure(error: &CallError) -> String {
    use artisan_api::Failure;
    let why = match error.refused() {
        Some(
            failure @ (Failure::Thread(_)
            | Failure::Run(_)
            | Failure::Draft(_)
            | Failure::Setting(_)
            | Failure::Project(_)
            | Failure::Mcp(_)
            | Failure::Agent(_)
            | Failure::Auth(_)
            | Failure::Resource(_)
            | Failure::Extension(_)
            | Failure::Engine(_)),
        ) => failure.to_string(),
        Some(Failure::Internal | Failure::Legacy { .. }) | None => diagnostics::chain(error),
    };
    format!("Couldn't send the answer: {why}")
}

fn body_versions(rows: &[(Row, u64)]) -> HashMap<super::presentation::BodyKey, u64> {
    let mut versions = HashMap::new();
    for (row, version) in rows {
        if let Row::Text { id, slot, .. } = row {
            versions.insert(
                super::presentation::BodyKey {
                    item: id.clone(),
                    slot: *slot,
                },
                *version,
            );
        }
    }
    versions
}

fn shape_source<'a>(
    view: &'a ThreadView,
    id: &ItemId,
    slot: fold::Slot,
) -> Option<super::projection::ShapeSource<'a>> {
    use super::projection::{ShapeRevision, ShapeSource, ShapeText};
    let item = view.item(id)?;
    let seq = match slot {
        fold::Slot::Text(fold::TextSection::User) => {
            use std::hash::{Hash, Hasher};
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            item.seq.hash(&mut hasher);
            hasher.finish()
        }
        fold::Slot::Prose | fold::Slot::Plain(_) | fold::Slot::Text(_) | fold::Slot::Answer => 0,
    };
    let saved = ShapeRevision::Saved(item.seq);
    match (slot, &item.kind) {
        (fold::Slot::Prose, ItemKind::AssistantMessage { text, .. }) => {
            let live = (item.status == artisan_api::Status::Running)
                .then(|| {
                    view.live.get(&artisan_api::LiveTarget::Text {
                        item_id: id.clone(),
                    })
                })
                .flatten();
            match (live, text) {
                (Some(live), _) => Some(ShapeSource {
                    text: ShapeText::Live(&live.text),
                    revision: ShapeRevision::Live {
                        epoch: live.epoch,
                        bytes: live.text.len_bytes(),
                    },
                    message: false,
                    seq,
                    running: item.status == artisan_api::Status::Running,
                }),
                (None, artisan_api::TextContent::Inline(source)) => Some(ShapeSource {
                    text: ShapeText::Inline(source),
                    revision: saved,
                    message: false,
                    seq,
                    running: item.status == artisan_api::Status::Running,
                }),
                (None, _) => None,
            }
        }
        (
            fold::Slot::Text(fold::TextSection::User),
            ItemKind::UserMessage {
                text: artisan_api::TextContent::Inline(source),
                ..
            },
        ) => Some(ShapeSource {
            text: ShapeText::Inline(source),
            revision: saved,
            message: true,
            seq,
            running: false,
        }),
        (fold::Slot::Text(_), _) => slot.inline_text(item).map(|source| ShapeSource {
            text: ShapeText::Inline(source),
            revision: saved,
            message: false,
            seq,
            running: false,
        }),
        _ => None,
    }
}

#[cfg(test)]
#[path = "../../tests/conversation/controller/reset.rs"]
mod reset_tests;

#[cfg(test)]
#[path = "../../tests/conversation/controller/agent.rs"]
mod agent_tests;

#[cfg(test)]
#[path = "../../tests/conversation/controller/switch.rs"]
mod switch_tests;

#[cfg(test)]
#[path = "../../tests/conversation/controller/batch.rs"]
mod batch_tests;

#[cfg(test)]
#[path = "../../tests/conversation/controller/arrival.rs"]
mod arrival_tests;

#[cfg(test)]
#[path = "../../tests/conversation/controller/answer.rs"]
mod answer_tests;

#[cfg(test)]
#[path = "../../tests/conversation/controller/memory.rs"]
mod memory_tests;

#[cfg(test)]
#[path = "../../tests/conversation/controller/load_failure.rs"]
mod load_failure_tests;

#[cfg(test)]
#[path = "../../tests/conversation/controller/sending.rs"]
mod sending_tests;
