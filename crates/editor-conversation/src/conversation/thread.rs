use super::shared::Shared;
use super::viewport::{Effect, Fetch, Input, Jump, State, Viewport};
use artisan_api::{
    Item, ItemId, ItemsPage, ItemsQuery, LiveTarget, Run, RunId, Seq, Status, ThreadId, WorkSpan,
};
use editor_core::ResidentBytes as _;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

mod summaries;

pub(crate) const PAGE: u32 = 100;
pub(crate) const ROWS_PAGE: u32 = 40;

const FRESH_FOR: std::time::Duration = std::time::Duration::from_secs(2);

#[derive(Clone, Copy, Debug)]
enum Density {
    Normal,
    Compact,
}

impl Density {
    const fn page(self) -> u32 {
        match self {
            Self::Normal => ROWS_PAGE,
            Self::Compact => PAGE,
        }
    }
}

#[derive(Clone, Copy)]
enum Growth {
    Earlier,
    Later,
    Update,
}

#[derive(Clone, Debug)]
pub struct LiveText {
    pub(crate) epoch: u64,
    pub(crate) text: Arc<ropey::Rope>,
}

impl LiveText {
    pub(crate) fn of(snapshot: &editor_core::LiveSnapshot) -> Self {
        Self {
            epoch: snapshot.epoch,
            text: Arc::clone(&snapshot.text),
        }
    }

    fn same(&self, other: &Self) -> bool {
        self.epoch == other.epoch && Arc::ptr_eq(&self.text, &other.text)
    }
}

#[derive(Clone, Debug, Default, Hash)]
pub struct ItemUi {
    pub expanded: Option<bool>,
    pub arrived: Option<web_time::Instant>,
    pub chain_open: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum AnswerState {
    Sending,
    Failed(String),
}

impl AnswerState {
    #[must_use]
    pub(crate) const fn sending(&self) -> bool {
        matches!(self, Self::Sending)
    }

    #[must_use]
    pub(crate) fn error(&self) -> Option<&str> {
        match self {
            Self::Sending => None,
            Self::Failed(error) => Some(error),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct AnswerRequest(pub(crate) u64);

#[derive(Clone, Debug)]
pub(crate) enum ItemAnswer {
    Sending {
        request: AnswerRequest,
        asked: Option<Seq>,
        _task: Arc<editor_core::runtime::AbortOnDropHandle<()>>,
    },
    Answered {
        at: Seq,
    },
    Failed(String),
}

impl ItemAnswer {
    #[must_use]
    pub(crate) fn sent_by(&self, sent: AnswerRequest) -> bool {
        matches!(self, Self::Sending { request, .. } if *request == sent)
    }
}

impl ItemUi {
    pub(crate) fn fresh(&self, now: web_time::Instant) -> bool {
        self.arrived
            .is_some_and(|arrived| now.saturating_duration_since(arrived) < FRESH_FOR)
    }
}

#[derive(Debug, Clone)]
pub struct ThreadView {
    pub(crate) thread: ThreadId,
    pub(crate) validated: Option<Seq>,
    pub context: Shared<HashMap<ItemId, Arc<Item>>>,
    pub items: Shared<BTreeMap<Seq, Arc<Item>>>,
    pub(crate) work: Shared<BTreeMap<Seq, WorkSpan>>,
    summaries: Shared<BTreeMap<Seq, summaries::Summary>>,
    positions: Shared<HashMap<ItemId, Seq>>,
    local: Shared<BTreeMap<Seq, Arc<Item>>>,
    density: Density,
    pub(crate) live: Shared<HashMap<LiveTarget, LiveText>>,
    pub viewport: Viewport,
    pub ui: Shared<HashMap<ItemId, ItemUi>>,
    pub(crate) answers: Shared<HashMap<ItemId, ItemAnswer>>,
    pub(crate) work_open: Shared<HashMap<RunId, bool>>,
    pub runs: Shared<HashMap<RunId, Run>>,
    streamed_while_loading: Shared<HashSet<ItemId>>,
    pub(crate) background_work: bool,
}

impl ThreadView {
    pub fn open(thread: ThreadId) -> (Self, Vec<Effect>) {
        let mut view = Self {
            thread,
            validated: None,
            context: Shared::default(),
            items: Shared::default(),
            work: Shared::default(),
            summaries: Shared::default(),
            positions: Shared::default(),
            local: Shared::default(),
            density: Density::Normal,
            live: Shared::default(),
            viewport: Viewport::default(),
            ui: Shared::default(),
            answers: Shared::default(),
            work_open: Shared::default(),
            runs: Shared::default(),
            streamed_while_loading: Shared::default(),
            background_work: false,
        };
        let effects = view.handle(&Input::Open);
        (view, effects)
    }

    pub(crate) fn handle(&mut self, input: &Input) -> Vec<Effect> {
        let mut effects = Vec::new();
        self.viewport.handle_with_context(input, &mut effects);
        effects
    }

    pub(crate) fn reset(&mut self) -> Vec<Effect> {
        self.validated = None;
        self.items = Shared::default();
        self.work = Shared::default();
        self.summaries = Shared::default();
        self.positions = Shared::default();
        self.local = Shared::default();
        self.density = Density::Normal;
        self.live = Shared::default();
        self.ui = Shared::default();
        self.answers = Shared::default();
        self.work_open = Shared::default();
        self.runs = Shared::default();
        self.streamed_while_loading = Shared::default();
        self.handle(&Input::Open)
    }

    pub(crate) fn abandon_answers(&mut self) {
        self.drop_answers(|view, id, answer| match answer {
            ItemAnswer::Sending { .. } => true,
            ItemAnswer::Answered { at } => !view.awaits_answer_from(id, *at),
            ItemAnswer::Failed(_) => false,
        });
    }

    pub(crate) fn prune_answers(&mut self) {
        self.drop_answers(|view, id, answer| match answer {
            ItemAnswer::Answered { at } => !view.awaits_answer_from(id, *at),
            ItemAnswer::Sending { .. } | ItemAnswer::Failed(_) => false,
        });
    }

    fn drop_answers(&mut self, settled: impl Fn(&Self, &ItemId, &ItemAnswer) -> bool) {
        let settled: Vec<ItemId> = self
            .answers
            .iter()
            .filter(|(id, answer)| settled(self, id, answer))
            .map(|(id, _)| id.clone())
            .collect();
        if !settled.is_empty() {
            let answers = self.answers.make_mut();
            for id in &settled {
                answers.remove(id);
            }
        }
    }

    pub(crate) fn asked_seq(&self, id: &ItemId) -> Option<Seq> {
        self.item(id)
            .filter(|item| item.status == Status::AwaitingUser)
            .map(|item| item.seq)
    }

    pub(crate) fn answered(&mut self, id: ItemId) {
        let asked = match self.answers.get(&id) {
            Some(ItemAnswer::Sending { asked, .. }) => *asked,
            Some(ItemAnswer::Answered { .. } | ItemAnswer::Failed(_)) | None => None,
        };
        match asked.filter(|at| self.awaits_answer_from(&id, *at)) {
            Some(at) => {
                self.answers
                    .make_mut()
                    .insert(id, ItemAnswer::Answered { at });
            }
            None => {
                self.answers.make_mut().remove(&id);
            }
        }
    }

    #[must_use]
    pub(crate) fn answer_state(&self, id: &ItemId) -> Option<AnswerState> {
        match self.answers.get(id)? {
            ItemAnswer::Sending { .. } => Some(AnswerState::Sending),
            ItemAnswer::Answered { at } => self
                .awaits_answer_from(id, *at)
                .then_some(AnswerState::Sending),
            ItemAnswer::Failed(error) => Some(AnswerState::Failed(error.clone())),
        }
    }

    #[must_use]
    pub(crate) fn answer_blocks(&self, id: &ItemId) -> bool {
        self.answer_state(id).is_some_and(|state| state.sending())
    }

    fn awaits_answer_from(&self, id: &ItemId, at: Seq) -> bool {
        self.item(id).is_some_and(|item| {
            item.seq <= at
                && item.status == Status::AwaitingUser
                && item
                    .run_id
                    .as_ref()
                    .and_then(|run| self.runs.get(run))
                    .is_none_or(Run::is_live)
        })
    }

    pub(crate) fn resume(&mut self) -> Vec<Effect> {
        self.handle(&Input::Resume)
    }

    pub(crate) fn latest_page(&self) -> Option<ItemsPage> {
        if self.viewport.gap.is_some() || self.items.is_empty() || !self.viewport.loaded() {
            return None;
        }
        let mut budget = 384 * 1024_usize;
        let mut items = self.items.values().rev().peekable();
        let mut spans = self.work.values().rev().peekable();
        let mut ids = HashSet::new();
        let mut page = ItemsPage {
            items: Vec::new(),
            work: Vec::new(),
            runs: Vec::new(),
            more: false,
        };
        while page.items.len() + page.work.len() < ROWS_PAGE as usize {
            match (items.peek(), spans.peek()) {
                (None, None) => break,
                (item, Some(span)) if item.is_none_or(|item| item.position < span.first) => {
                    ids.extend(span.run_id.iter());
                    page.work.push((*span).clone());
                    spans.next();
                }
                (Some(item), _) => {
                    let Some(left) = budget.checked_sub(item.resident_bytes()) else {
                        break;
                    };
                    budget = left;
                    ids.extend(item.run_id.iter());
                    page.items.push(item.as_ref().clone());
                    items.next();
                }
                (None, Some(_)) => unreachable!(
                    "invariant: a remaining work span precedes the end of the transcript"
                ),
            }
        }
        if page.items.is_empty() {
            return None;
        }
        page.more = !self.viewport.exhausted || items.peek().is_some() || spans.peek().is_some();
        page.items.reverse();
        page.work.reverse();
        page.runs = ids
            .into_iter()
            .filter_map(|id| self.runs.get(id).cloned())
            .map(|mut run| {
                run.session_id = None;
                run.config = None;
                run
            })
            .collect();
        Some(page)
    }

    pub(crate) fn parked_bytes(&self) -> usize {
        let items = self.items.len() + self.context.len();
        self.items
            .values()
            .chain(self.context.values())
            .map(|item| item.resident_bytes())
            .sum::<usize>()
            + self
                .live
                .values()
                .map(|live| live.text.capacity())
                .sum::<usize>()
            + items * size_of::<Item>()
            + self.items.len() * size_of::<(Seq, Arc<Item>)>()
            + self.context.capacity() * size_of::<(ItemId, Arc<Item>)>()
            + self.work.len() * size_of::<(Seq, WorkSpan)>()
            + self.summary_bytes()
            + self.positions.capacity() * size_of::<(ItemId, Seq)>()
            + self.ui.capacity() * size_of::<(ItemId, ItemUi)>()
            + self.answers.capacity() * size_of::<(ItemId, ItemAnswer)>()
            + self.work_open.capacity() * size_of::<(RunId, bool)>()
            + self.runs.capacity() * size_of::<(RunId, Run)>()
    }

    pub(crate) fn set_background_work(&mut self, running: bool) {
        self.background_work = running;
    }

    pub(crate) fn remember_run(&mut self, run: Run) {
        if run.thread_id == self.thread
            && self.runs.get(&run.id).is_none_or(|old| old.seq < run.seq)
        {
            self.runs.make_mut().insert(run.id.clone(), run);
        }
    }

    pub const fn window(&self) -> &Viewport {
        &self.viewport
    }

    pub(crate) const fn compact(&self) -> bool {
        matches!(self.density, Density::Compact)
    }

    pub(crate) const fn page_limit(&self, fetch: Fetch, landing: bool) -> u32 {
        match fetch {
            Fetch::Tail | Fetch::Refresh | Fetch::At { .. } => ROWS_PAGE,
            Fetch::Older { .. } if landing => 2 * self.density.page(),
            Fetch::Older { .. } | Fetch::Newer { .. } => self.density.page(),
        }
    }

    pub(crate) fn observe_density(&mut self, rows: usize) {
        self.density = if self.entries() >= ROWS_PAGE as usize && rows * 4 <= self.entries() {
            Density::Compact
        } else {
            Density::Normal
        };
    }

    pub(crate) fn can_buffer_history(&self) -> bool {
        self.viewport.loaded()
            && !self.viewport.exhausted
            && self.viewport.state().is_following()
            && self.viewport.gap.is_none()
            && self.entries() >= ROWS_PAGE as usize
    }

    pub(crate) fn shown(&self) -> impl DoubleEndedIterator<Item = &Item> {
        let gap = self.window().gap;
        let end = gap.unwrap_or(Seq::MAX);
        let local = gap
            .is_none()
            .then(|| self.local.values())
            .into_iter()
            .flatten();
        self.items
            .range(..=end)
            .map(|(_, item)| item.as_ref())
            .chain(local.map(Arc::as_ref))
    }

    pub(crate) fn sync_local<'a>(
        &mut self,
        pending: impl Iterator<Item = &'a Arc<Item>>,
        shown_at: Option<web_time::Instant>,
    ) {
        let local: BTreeMap<Seq, Arc<Item>> = pending
            .filter(|item| item.thread_id == self.thread && !self.positions.contains_key(&item.id))
            .map(|item| (item.position, Arc::clone(item)))
            .collect();
        if *self.local == local {
            return;
        }
        if let Some(at) = shown_at {
            let appeared: Vec<ItemId> = local
                .values()
                .filter(|item| self.local_item(&item.id).is_none())
                .map(|item| item.id.clone())
                .collect();
            let ui = self.ui.make_mut();
            for id in appeared {
                ui.entry(id).or_default().arrived.get_or_insert(at);
            }
        }
        self.local = Shared::new(local);
    }

    fn local_item(&self, id: &ItemId) -> Option<&Arc<Item>> {
        self.local.values().find(|item| &item.id == id)
    }

    pub(crate) fn shown_work(&self) -> impl DoubleEndedIterator<Item = &WorkSpan> {
        let end = self.window().gap.unwrap_or(Seq::MAX);
        self.work
            .range(..=end)
            .filter(|(first, _)| !self.summaries.contains_key(first))
            .map(|(_, span)| span)
    }

    fn unloaded_at(&self, position: Seq) -> Option<&WorkSpan> {
        self.work
            .range(..=position)
            .next_back()
            .map(|(_, span)| span)
            .filter(|span| position <= span.last)
    }

    fn represents(&self, position: Seq) -> bool {
        self.items.contains_key(&position)
            || self
                .unloaded_at(position)
                .is_some_and(|span| self.summaries.contains_key(&span.first))
    }

    pub fn item(&self, id: &ItemId) -> Option<&Item> {
        self.positions
            .get(id)
            .and_then(|position| self.items.get(position))
            .or_else(|| self.context.get(id))
            .or_else(|| self.local_item(id))
            .map(Arc::as_ref)
    }

    pub fn shared_item(&self, id: &ItemId) -> Option<Arc<Item>> {
        self.positions
            .get(id)
            .and_then(|position| self.items.get(position))
            .or_else(|| self.context.get(id))
            .or_else(|| self.local_item(id))
            .cloned()
    }

    pub(crate) fn position_of(&self, id: &ItemId) -> Option<Seq> {
        self.positions
            .get(id)
            .copied()
            .or_else(|| self.local_item(id).map(|item| item.position))
    }

    fn upsert(&mut self, item: Arc<Item>) -> bool {
        if let Some(&position) = self.positions.get(&item.id) {
            match self.items.get(&position) {
                Some(known) if known.seq > item.seq || *known == item => return false,
                _ => {}
            }
            self.items.make_mut().remove(&position);
        }
        self.positions
            .make_mut()
            .insert(item.id.clone(), item.position);
        self.items.make_mut().insert(item.position, item);
        true
    }

    pub fn apply_item(
        &mut self,
        item: impl Into<Arc<Item>>,
        watched_at: Option<web_time::Instant>,
    ) -> bool {
        let item = item.into();
        if item.thread_id != self.thread {
            return false;
        }
        if self.context.contains_key(&item.id) {
            if self
                .context
                .get(&item.id)
                .is_some_and(|known| known.seq >= item.seq)
            {
                return false;
            }
            self.context.make_mut().insert(item.id.clone(), item);
            return true;
        }
        let known = self.positions.contains_key(&item.id);
        let window = self.window();
        if !known && !window.exhausted && window.oldest.is_some_and(|oldest| item.position < oldest)
        {
            return false;
        }
        if !known
            && window.gap.is_some_and(|last| item.position > last)
            && !matches!(window.requested, Some(Fetch::Tail | Fetch::Newer { .. }))
        {
            return false;
        }
        if !known && item.folds_into_work() && self.unloaded_at(item.position).is_some() {
            return false;
        }
        let arrived = watched_at.filter(|_| !known);
        let id = item.id.clone();
        if !self.upsert(item) {
            return false;
        }
        if self.viewport.requested.is_some() {
            self.streamed_while_loading.make_mut().insert(id.clone());
        }
        if let Some(at) = arrived {
            self.ui
                .make_mut()
                .entry(id)
                .or_default()
                .arrived
                .get_or_insert(at);
        }
        self.trim_window(Growth::Update);
        true
    }

    pub fn apply_page(&mut self, fetch: Fetch, page: ItemsPage) -> Vec<Effect> {
        if self.viewport.requested != Some(fetch) {
            return Vec::new();
        }
        if let Fetch::Older { before } = fetch {
            self.keep_chain_key(before);
        }
        for run in page.runs {
            self.remember_run(run);
        }
        let first = page
            .items
            .first()
            .map(|item| item.position)
            .into_iter()
            .chain(page.work.first().map(|span| span.first))
            .min();
        let last = page
            .items
            .last()
            .map(|item| item.position)
            .into_iter()
            .chain(page.work.last().map(|span| span.last))
            .max();
        let newest = self
            .items
            .last_key_value()
            .map(|(position, _)| *position)
            .into_iter()
            .chain(self.work.last_key_value().map(|(_, span)| span.last))
            .max();
        let fetch = match fetch {
            Fetch::Refresh if !refreshes(first, newest, page.more) => Fetch::Tail,
            fetch @ (Fetch::Tail
            | Fetch::Refresh
            | Fetch::Older { .. }
            | Fetch::Newer { .. }
            | Fetch::At { .. }) => fetch,
        };
        let newer: Vec<Arc<Item>> = page
            .items
            .iter()
            .filter_map(|item| {
                let known = self.items.get(self.positions.get(&item.id)?)?;
                (known.seq > item.seq).then(|| Arc::clone(known))
            })
            .collect();
        if fetch == Fetch::Refresh {
            let kept = |position: Seq| {
                first.is_none_or(|first| position < first)
                    || last.is_some_and(|last| position > last)
            };
            self.items.retain(|position, _| kept(*position));
            self.work
                .retain(|_, span| kept(span.first) && kept(span.last));
            self.positions.retain(|_, position| kept(*position));
        }
        let streamed = std::mem::take(&mut self.streamed_while_loading);
        if matches!(fetch, Fetch::Tail | Fetch::At { .. }) {
            self.replace_window(fetch, first, last, &streamed);
        }
        if let Fetch::Newer { after } = fetch
            && page.more
        {
            self.drop_beyond(last.unwrap_or(after));
        }
        for span in page.work {
            self.work.make_mut().insert(span.first, span);
        }
        for item in page.items {
            if item.thread_id == self.thread {
                self.upsert(Arc::new(item));
            }
        }
        for item in newer {
            self.upsert(item);
        }
        let mut effects = self.handle(&Input::Loaded {
            fetch,
            first,
            last,
            more: page.more,
        });
        self.trim_window(match fetch {
            Fetch::Older { .. } => Growth::Earlier,
            Fetch::Newer { .. } => Growth::Later,
            Fetch::Tail | Fetch::Refresh | Fetch::At { .. } => Growth::Update,
        });
        if !matches!(fetch, Fetch::Older { .. }) {
            self.prune_window();
        }
        if let State::Jumping {
            target: Jump::To(position),
            ..
        } = self.viewport.state().clone()
        {
            let loaded = self.represents(position);
            effects.extend(self.handle(&Input::Present { position, loaded }));
        }
        effects
    }

    pub(crate) fn apply_work(&mut self, first: Seq, page: ItemsPage) -> bool {
        let Some(span) = self.work.make_mut().get_mut(&first) else {
            return false;
        };
        let after = span.last.saturating_add(1);
        let oldest = page.items.first().map(|item| item.position);
        match oldest.filter(|_| page.more) {
            Some(oldest) => {
                span.last = oldest.saturating_sub(1);
                span.count = span
                    .count
                    .saturating_sub(u32::try_from(page.items.len()).unwrap_or(u32::MAX))
                    .max(1);
            }
            None => {
                self.work.make_mut().remove(&first);
            }
        }
        if !self.restore_summary(first, &page) {
            self.keep_chain_key(after);
        }
        for run in page.runs {
            self.remember_run(run);
        }
        for item in page.items {
            if item.thread_id == self.thread {
                self.upsert(Arc::new(item));
            }
        }
        self.trim_window(Growth::Earlier);
        true
    }

    fn drop_beyond(&mut self, end: Seq) {
        self.items.retain(|position, _| *position <= end);
        self.positions.retain(|_, position| *position <= end);
    }

    fn keep_chain_key(&mut self, from: Seq) {
        if let Some((_, item)) = self.items.range(from..).next()
            && super::activity::category(item).is_some()
        {
            self.ui
                .make_mut()
                .entry(item.id.clone())
                .or_default()
                .chain_open
                .get_or_insert(false);
        }
    }

    fn replace_window(
        &mut self,
        fetch: Fetch,
        first: Option<Seq>,
        last: Option<Seq>,
        streamed: &HashSet<ItemId>,
    ) {
        let tail = matches!(fetch, Fetch::Tail);
        let kept = |position: Seq| tail && last.is_some_and(|last| position > last);
        let survives = |id: &ItemId, position: Seq| {
            kept(position)
                || (tail && streamed.contains(id) && first.is_none_or(|first| position >= first))
        };
        self.items
            .retain(|position, item| survives(&item.id, *position));
        self.work
            .retain(|_, span| kept(span.first) && kept(span.last));
        self.positions
            .retain(|id, position| survives(id, *position));
    }

    pub(crate) fn page_failed(&mut self) -> Vec<Effect> {
        self.streamed_while_loading = Shared::default();
        self.handle(&Input::LoadFailed)
    }

    pub(crate) fn retry_page(&mut self, fetch: Fetch) -> Vec<Effect> {
        self.handle(&Input::Retry(fetch))
    }

    pub(crate) fn jump(&mut self, jump: Jump) -> Vec<Effect> {
        let mut effects = self.handle(&Input::Jump(jump));
        if let Jump::To(position) = jump {
            let loaded = self.represents(position);
            effects.extend(self.handle(&Input::Present { position, loaded }));
        }
        effects
    }

    fn trim_window(&mut self, growth: Growth) {
        let page = self.density.page() as usize;
        let keep = page * 3;
        let maximum = page * 4;
        if self.entries() <= maximum {
            return;
        }
        let shown = match self.viewport.state() {
            State::Reading { anchor, through } => Some(*anchor..=(*through).max(*anchor)),
            State::Jumping {
                target: Jump::To(position),
                ..
            } => Some(*position..=*position),
            State::Following { .. } | State::Jumping { .. } => None,
        };
        let mut before = shown.as_ref().map_or_else(
            || self.entries(),
            |shown| {
                self.items.range(..*shown.start()).count()
                    + self
                        .work
                        .range(..*shown.start())
                        .filter(|(_, span)| span.last < *shown.start())
                        .count()
            },
        );
        let mut after = shown.as_ref().map_or(0, |shown| {
            let later = (
                std::ops::Bound::Excluded(*shown.end()),
                std::ops::Bound::Unbounded,
            );
            self.items.range(later).count() + self.work.range(later).count()
        });
        let (mut older, mut newer) = (false, false);
        let visible_limit = if self.compact() && shown.is_some() {
            maximum + PAGE as usize
        } else {
            maximum
        };
        let visible = self.entries() - before - after;
        let reserve = if visible < maximum {
            page.min(visible_limit - visible)
        } else {
            page
        };
        let (left, right) = (before.min(reserve), after.min(reserve));
        match growth {
            Growth::Earlier if shown.is_some() => before -= left,
            Growth::Later => after -= right,
            Growth::Earlier | Growth::Update => {}
        }
        while self.entries() > keep {
            let take_older = if before + after > 0 {
                before > after
            } else if self.entries() > visible_limit {
                match growth {
                    Growth::Earlier if self.entries() > left + 1 => false,
                    Growth::Later if self.entries() > right + 1 => true,
                    Growth::Earlier | Growth::Later | Growth::Update => break,
                }
            } else {
                break;
            };
            if !self.evict(take_older) {
                break;
            }
            if take_older {
                older = true;
                before = before.saturating_sub(1);
            } else {
                newer = true;
                after = after.saturating_sub(1);
            }
        }
        let first_item = self.items.keys().next().copied();
        let first_span = self.work.keys().next().copied();
        if older && let Some(oldest) = first_item.into_iter().chain(first_span).min() {
            self.handle(&Input::EvictedOlder { oldest });
        }
        let last_item = self.items.keys().next_back().copied();
        let last_span = self.work.values().next_back().map(|span| span.last);
        if newer && let Some(last) = last_item.into_iter().chain(last_span).max() {
            self.handle(&Input::EvictedNewer { last });
        }
        self.prune_window();
    }

    fn prune_window(&mut self) {
        self.prune_summaries();
        self.ui.retain(|id, _| {
            self.positions.contains_key(id)
                || self.context.contains_key(id)
                || self.local.values().any(|item| &item.id == id)
        });
        let runs: HashSet<_> = self
            .items
            .values()
            .chain(self.context.values())
            .chain(self.local.values())
            .filter_map(|item| item.run_id.as_ref())
            .chain(self.work.values().filter_map(|span| span.run_id.as_ref()))
            .collect();
        self.work_open.retain(|run, _| runs.contains(run));
        self.runs
            .retain(|run, record| runs.contains(run) || record.is_live());
    }

    fn entries(&self) -> usize {
        self.items.len() + self.work.len()
    }

    fn evict(&mut self, older: bool) -> bool {
        let (item, span) = if older {
            (
                self.items.keys().next().copied(),
                self.work.keys().next().copied(),
            )
        } else {
            (
                self.items.keys().next_back().copied(),
                self.work.keys().next_back().copied(),
            )
        };
        let from_items = match (item, span) {
            (Some(item), Some(span)) => (item < span) == older,
            (Some(_), None) => true,
            (None, Some(_)) => false,
            (None, None) => return false,
        };
        if !from_items {
            if older {
                self.work.make_mut().pop_first();
            } else {
                self.work.make_mut().pop_last();
            }
            return true;
        }
        let removed = if older {
            self.items.make_mut().pop_first()
        } else {
            self.items.make_mut().pop_last()
        };
        if let Some((_, item)) = removed {
            self.forget_item(&item);
        }
        true
    }

    fn forget_item(&mut self, item: &Item) {
        self.positions.remove(&item.id);
        self.ui.remove(&item.id);
        if self.streamed_while_loading.contains(&item.id) {
            self.streamed_while_loading.make_mut().remove(&item.id);
        }
    }

    fn shows_live_target(&self, target: &LiveTarget) -> bool {
        self.viewport.gap.is_none_or(|last| match target {
            LiveTarget::Text { item_id }
            | LiveTarget::Shell { item_id }
            | LiveTarget::Progress { item_id } => {
                self.positions.get(item_id).is_some_and(|at| *at <= last)
                    || self.context.contains_key(item_id)
            }
            LiveTarget::Reasoning { .. } | LiveTarget::Status { .. } => false,
        })
    }

    pub(crate) fn update_live(&mut self, target: &LiveTarget, text: Option<LiveText>) -> bool {
        if !self.shows_live_target(target) {
            return false;
        }
        match (self.live.get(target), &text) {
            (Some(old), Some(next)) if old.same(next) => return false,
            (None, None) => return false,
            _ => {}
        }
        if let Some(text) = text {
            self.live.make_mut().insert(target.clone(), text);
        } else {
            self.live.remove(target);
        }
        true
    }

    pub(crate) fn sync_live(&mut self, host: &editor_core::HostData) {
        let live: HashMap<LiveTarget, LiveText> = host
            .live_targets(&self.thread)
            .filter(|(target, _)| self.shows_live_target(target))
            .map(|(target, snapshot)| (target.clone(), LiveText::of(snapshot)))
            .collect();
        if live.len() == self.live.len()
            && live
                .iter()
                .all(|(target, text)| self.live.get(target).is_some_and(|old| old.same(text)))
        {
            return;
        }
        self.live = Shared::new(live);
    }
}

#[must_use]
fn refreshes(first: Option<Seq>, newest: Option<Seq>, more: bool) -> bool {
    !more || matches!((first, newest), (Some(first), Some(newest)) if first <= newest)
}

pub(crate) const fn work_query(span: &WorkSpan) -> ItemsQuery {
    ItemsQuery {
        before: Some(span.last.saturating_add(1)),
        after: Some(span.first.saturating_sub(1)),
        limit: Some(PAGE),
    }
}

pub(crate) fn contiguous_page(fetch: Fetch, mut page: ItemsPage) -> ItemsPage {
    if page.work.is_empty() {
        return page;
    }
    let detailed: HashSet<_> = page
        .items
        .iter()
        .filter(|item| item.folds_into_work())
        .filter_map(|item| item.run_id.as_ref())
        .collect();
    let expanded: HashSet<_> = page
        .runs
        .iter()
        .filter(|run| {
            run.is_live() || (run.expands_transcript_work() && detailed.contains(&run.id))
        })
        .map(|run| &run.id)
        .collect();
    let mut gaps = page
        .work
        .iter()
        .filter(|span| span.run_id.as_ref().is_some_and(|id| expanded.contains(id)));
    let forward = matches!(fetch, Fetch::Newer { .. } | Fetch::At { .. });
    let boundary = if forward {
        gaps.next().map(|span| span.last)
    } else {
        gaps.next_back().map(|span| span.first)
    };
    if let Some(boundary) = boundary {
        let count = page.items.len() + page.work.len();
        let keep = |position| {
            if forward {
                position <= boundary
            } else {
                position >= boundary
            }
        };
        page.items.retain(|item| keep(item.position));
        page.work.retain(|span| keep(span.first));
        page.more |= page.items.len() + page.work.len() < count;
    }
    page
}

pub(crate) const fn query(fetch: Fetch, limit: u32) -> ItemsQuery {
    let (before, after) = match fetch {
        Fetch::Tail | Fetch::Refresh => (None, None),
        Fetch::Older { before } => (Some(before), None),
        Fetch::Newer { after } => (None, Some(after)),
        Fetch::At { position } => (None, Some(position.saturating_sub(1))),
    };
    ItemsQuery {
        before,
        after,
        limit: Some(limit),
    }
}

#[cfg(test)]
#[path = "../../tests/conversation/thread.rs"]
mod tests;
