use super::{HostCompletion, HostData, HostEvent, HostMessage};
use crate::core::runtime::AbortOnDropHandle;
use crate::core::{client::CallError, hosts::HostId};
use artisan_api::{Thread, ThreadCursor, ThreadId, ThreadWindow, ThreadsQuery};
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::Duration;

const PAGE: u32 = 200;
const RETAINED: usize = 5 * PAGE as usize;
const CHANGES: usize = 600;
const QUIET_FAILURES: u32 = 2;
const FIRST_RETRY: Duration = Duration::from_millis(500);
const LONGEST_RETRY: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy)]
pub enum ThreadPageDirection {
    Latest,
    Older,
    Newer,
}

#[derive(Clone, Copy, Debug)]
pub(in crate::core) struct PageRetry {
    archived: bool,
    generation: u64,
}

#[derive(Debug)]
struct Unanswered {
    failures: u32,
    problem: crate::core::Problem,
}

impl Unanswered {
    const fn shown(&self) -> Option<&crate::core::Problem> {
        if self.failures > QUIET_FAILURES {
            Some(&self.problem)
        } else {
            None
        }
    }

    fn delay(&self) -> Duration {
        FIRST_RETRY
            .saturating_mul(2_u32.saturating_pow(self.failures.saturating_sub(1)))
            .min(LONGEST_RETRY)
    }
}

#[derive(Debug, Default)]
enum PageLoad {
    #[default]
    Unloaded,
    Loading {
        generation: u64,
        first: bool,
        changed: HashSet<ThreadId>,
        after: Option<Unanswered>,
        _task: AbortOnDropHandle<()>,
    },
    Retrying {
        generation: u64,
        first: bool,
        direction: ThreadPageDirection,
        after: Unanswered,
        _wait: AbortOnDropHandle<()>,
    },
    Ready,
    Failed(crate::core::Problem),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct WindowMark {
    page: usize,
    window: u64,
}

#[derive(Debug, Default)]
pub struct ThreadPage {
    window: u64,
    ids: Vec<ThreadId>,
    members: HashSet<ThreadId>,
    next: Option<ThreadCursor>,
    at_latest: bool,
    load: PageLoad,
}

fn newest_first(a: &Thread, b: &Thread) -> Ordering {
    b.activity_seq
        .cmp(&a.activity_seq)
        .then_with(|| b.id.cmp(&a.id))
}

impl ThreadPage {
    fn place(&self, thread: &Thread, threads: &HashMap<ThreadId, Thread>) -> usize {
        self.ids
            .partition_point(|id| newest_first(&threads[id], thread) == Ordering::Less)
    }

    fn insert(&mut self, id: &ThreadId, threads: &HashMap<ThreadId, Thread>) {
        if self.members.insert(id.clone()) {
            let at = self.place(&threads[id], threads);
            self.ids.insert(at, id.clone());
        }
    }

    fn remove(
        &mut self,
        id: &ThreadId,
        stored: Option<&Thread>,
        threads: &HashMap<ThreadId, Thread>,
    ) {
        if !self.members.remove(id) {
            return;
        }
        let at = stored
            .map(|thread| self.place(thread, threads))
            .filter(|at| self.ids.get(*at) == Some(id))
            .or_else(|| self.ids.iter().position(|known| known == id))
            .expect("invariant: every page member is listed in the page");
        self.ids.remove(at);
    }

    fn covers(&self, thread: &Thread, threads: &HashMap<ThreadId, Thread>) -> bool {
        let below_newest = self.at_latest
            || self
                .ids
                .first()
                .is_some_and(|first| newest_first(&threads[first], thread) != Ordering::Greater);
        let above_oldest = self.next.is_none()
            || self
                .ids
                .last()
                .is_some_and(|last| newest_first(thread, &threads[last]) != Ordering::Greater);
        self.is_loaded() && below_newest && above_oldest
    }

    fn retain(&mut self, mut keep: impl FnMut(&ThreadId) -> bool) {
        self.ids.retain(|id| keep(id));
        self.members = self.ids.iter().cloned().collect();
    }

    fn window(&mut self, older: bool, threads: &HashMap<ThreadId, Thread>) {
        let Some(excess) = self
            .ids
            .len()
            .checked_sub(RETAINED)
            .filter(|excess| *excess > 0)
        else {
            return;
        };
        let dropped: Vec<ThreadId> = if older {
            self.at_latest = false;
            self.ids.drain(..excess).collect()
        } else {
            let dropped = self.ids.split_off(RETAINED);
            self.next = self.ids.last().map(|id| ThreadCursor {
                activity_seq: threads[id].activity_seq,
                id: id.clone(),
            });
            dropped
        };
        for id in &dropped {
            self.members.remove(id);
        }
    }

    #[must_use]
    pub fn ids(&self) -> &[ThreadId] {
        &self.ids
    }
    #[must_use]
    pub const fn has_older(&self) -> bool {
        self.next.is_some()
    }
    #[must_use]
    pub const fn at_latest(&self) -> bool {
        self.at_latest
    }
    #[must_use]
    pub const fn is_loading(&self) -> bool {
        match &self.load {
            PageLoad::Loading { .. } => true,
            PageLoad::Retrying { after, .. } => after.shown().is_none(),
            PageLoad::Unloaded | PageLoad::Ready | PageLoad::Failed(_) => false,
        }
    }
    #[must_use]
    pub const fn is_loaded(&self) -> bool {
        match &self.load {
            PageLoad::Unloaded => false,
            PageLoad::Loading { first, .. } | PageLoad::Retrying { first, .. } => {
                !*first || self.error().is_some()
            }
            PageLoad::Ready | PageLoad::Failed(_) => true,
        }
    }
    #[must_use]
    pub const fn error(&self) -> Option<&crate::core::Problem> {
        match &self.load {
            PageLoad::Failed(error) => Some(error),
            PageLoad::Loading {
                after: Some(after), ..
            }
            | PageLoad::Retrying { after, .. } => after.shown(),
            PageLoad::Unloaded | PageLoad::Loading { after: None, .. } | PageLoad::Ready => None,
        }
    }
}

#[derive(Clone, Debug)]
pub enum ThreadUnavailable {
    Failed(Arc<LoadThreadError>),
    Missing,
    Deleted,
}

impl ThreadUnavailable {
    #[must_use]
    pub fn problem(&self) -> crate::core::Problem {
        match self {
            Self::Failed(error) => crate::core::Problem::caused_by(
                format!("Couldn't load this thread. {}", error.source.sentence()),
                &**error,
            ),
            Self::Missing => crate::core::Problem::new("This thread isn't on this Forge."),
            Self::Deleted => crate::core::Problem::new(
                "This thread was deleted after a long time without activity.",
            ),
        }
    }
}

#[derive(Debug, thiserror::Error)]
#[error("load thread {thread} from {host}")]
pub struct LoadThreadError {
    pub host: HostId,
    pub thread: ThreadId,
    #[source]
    pub source: CallError,
}

#[derive(Default)]
pub(super) struct ThreadPages {
    pages: [ThreadPage; 2],
    direct: HashMap<ThreadId, (u64, AbortOnDropHandle<()>)>,
    queued: VecDeque<ThreadId>,
    recent: VecDeque<ThreadId>,
    unavailable: HashMap<ThreadId, ThreadUnavailable>,
    removed: HashMap<ThreadId, u64>,
    generation: u64,
}

impl ThreadPages {
    fn retire_removed(&mut self) {
        let oldest = self
            .pages
            .iter()
            .filter_map(|page| match page.load {
                PageLoad::Loading { generation, .. } => Some(generation),
                PageLoad::Unloaded
                | PageLoad::Retrying { .. }
                | PageLoad::Ready
                | PageLoad::Failed(_) => None,
            })
            .chain(self.direct.values().map(|(generation, _)| *generation))
            .min();
        match oldest {
            Some(oldest) => self.removed.retain(|_, removed| oldest <= *removed),
            None => self.removed.clear(),
        }
    }

    fn deleted(&self, id: &ThreadId) -> bool {
        self.removed.contains_key(id)
            || matches!(self.unavailable.get(id), Some(ThreadUnavailable::Deleted))
    }
}

enum Accepted {
    Refused,
    New,
    Replaced(Box<Thread>),
}

fn listed_in(thread: &Thread, archived: bool) -> bool {
    thread.archived == archived && thread.parent_thread_id.is_none()
}

fn inbox_worthy(thread: &Thread) -> bool {
    let settled = thread.settled_seq > 0 && thread.settled_seq >= thread.activity_seq;
    listed_in(thread, false) && thread.is_unread() && !settled
}

impl HostData {
    pub fn thread_page(&self, archived: bool) -> &ThreadPage {
        &self.thread_pages.pages[usize::from(archived)]
    }
    pub fn thread_unavailable(&self, id: &ThreadId) -> Option<&ThreadUnavailable> {
        self.thread_pages.unavailable.get(id)
    }
    pub(super) fn store_thread(&mut self, thread: Thread) -> Option<Thread> {
        let id = thread.id.clone();
        self.thread_pages.unavailable.remove(&id);
        let mut placed = [false; 2];
        for (index, page) in self.thread_pages.pages.iter_mut().enumerate() {
            if page.members.contains(&id) {
                let stored = self.threads.get(&id);
                page.remove(&id, stored, &self.threads);
                placed[index] = true;
            }
        }
        let old = self.threads.insert(id.clone(), thread);
        for (index, page) in self.thread_pages.pages.iter_mut().enumerate() {
            if placed[index] {
                page.insert(&id, &self.threads);
            }
        }
        old
    }
    pub(super) fn reset_thread_pages(&mut self, next: Option<ThreadCursor>) {
        let generation = self.thread_pages.generation.wrapping_add(1);
        let windows = self
            .thread_pages
            .pages
            .each_ref()
            .map(|page| page.window.wrapping_add(1));
        self.thread_pages = ThreadPages {
            generation,
            ..ThreadPages::default()
        };
        self.thread_pages.pages[1].window = windows[1];
        let mut threads: Vec<&Thread> = self
            .threads
            .values()
            .filter(|thread| listed_in(thread, false))
            .collect();
        threads.sort_by(|a, b| newest_first(a, b));
        threads.truncate(PAGE as usize);
        let ids: Vec<ThreadId> = threads
            .into_iter()
            .map(|thread| thread.id.clone())
            .collect();
        let members = ids.iter().cloned().collect();
        self.thread_pages.pages[0] = ThreadPage {
            window: windows[0],
            ids,
            members,
            next,
            at_latest: true,
            load: PageLoad::Ready,
        };
    }
    pub fn load_threads(&mut self, archived: bool, direction: ThreadPageDirection) {
        let page = &self.thread_pages.pages[usize::from(archived)];
        if page.is_loading() && page.error().is_none() {
            return;
        }
        let first = !page.is_loaded();
        self.start_thread_page(archived, direction, first, None);
    }

    pub(super) fn retry_thread_page(&mut self, retry: PageRetry) {
        let PageRetry {
            archived,
            generation,
        } = retry;
        if !self.is_live() {
            return;
        }
        let load = &mut self.thread_pages.pages[usize::from(archived)].load;
        if !matches!(load, PageLoad::Retrying { generation: current, .. } if *current == generation)
        {
            return;
        }
        if let PageLoad::Retrying {
            first,
            direction,
            after,
            ..
        } = std::mem::replace(load, PageLoad::Ready)
        {
            self.start_thread_page(archived, direction, first, Some(after));
        }
    }

    pub(super) fn resume_thread_pages(&mut self) {
        for archived in [false, true] {
            let load = &mut self.thread_pages.pages[usize::from(archived)].load;
            match load {
                PageLoad::Loading { after, .. } => *after = None,
                PageLoad::Retrying {
                    first, direction, ..
                } => {
                    let (first, direction) = (*first, *direction);
                    *load = PageLoad::Ready;
                    self.start_thread_page(archived, direction, first, None);
                }
                PageLoad::Unloaded | PageLoad::Ready | PageLoad::Failed(_) => {}
            }
        }
    }

    fn start_thread_page(
        &mut self,
        archived: bool,
        direction: ThreadPageDirection,
        first: bool,
        after: Option<Unanswered>,
    ) {
        let page = &self.thread_pages.pages[usize::from(archived)];
        let window = match direction {
            ThreadPageDirection::Latest => ThreadWindow::Latest,
            ThreadPageDirection::Older => {
                let Some(cursor) = page.next.clone() else {
                    return;
                };
                ThreadWindow::Before(cursor)
            }
            ThreadPageDirection::Newer => {
                let Some(first) = page.ids.first().filter(|_| !page.at_latest) else {
                    return;
                };
                ThreadWindow::After(ThreadCursor {
                    activity_seq: self.threads[first].activity_seq,
                    id: first.clone(),
                })
            }
        };
        let started_seq = self
            .threads
            .values()
            .map(|thread| thread.seq)
            .max()
            .unwrap_or(0);
        self.thread_pages.generation = self.thread_pages.generation.wrapping_add(1);
        let generation = self.thread_pages.generation;
        let query = ThreadsQuery {
            archived,
            window,
            limit: Some(PAGE),
            query: None,
        };
        let client = self.client.clone();
        let sender = self.delivery.sender().map(HostMessage::completion);
        let task = crate::core::runtime::runtime().spawn(async move {
            let result = client.threads(&query).await;
            sender
                .offer(HostCompletion::ThreadPage {
                    archived,
                    direction,
                    started_seq,
                    generation,
                    result,
                })
                .await;
        });
        self.thread_pages.pages[usize::from(archived)].load = PageLoad::Loading {
            generation,
            first,
            changed: HashSet::new(),
            after,
            _task: AbortOnDropHandle::new(task),
        };
        self.pending_events.push(HostEvent::Changed);
    }
    pub(super) fn finish_thread_page(
        &mut self,
        archived: bool,
        direction: ThreadPageDirection,
        started_seq: artisan_api::Seq,
        generation: u64,
        result: Result<artisan_api::ThreadsPage, CallError>,
    ) -> bool {
        let page = &mut self.thread_pages.pages[usize::from(archived)];
        let (first, changed, failures) = match &mut page.load {
            PageLoad::Loading {
                generation: current,
                first,
                changed,
                after,
                ..
            } if *current == generation => (
                *first,
                std::mem::take(changed),
                after.as_ref().map_or(0, |after| after.failures),
            ),
            PageLoad::Loading { .. }
            | PageLoad::Retrying { .. }
            | PageLoad::Unloaded
            | PageLoad::Ready
            | PageLoad::Failed(_) => {
                return false;
            }
        };
        match result {
            Err(error) => {
                let problem = crate::core::Problem::calling_forge("Couldn't load threads.", &error);
                let failures = failures.saturating_add(1);
                tracing::warn!(
                    host = %self.id,
                    archived,
                    failures,
                    error = %::diagnostics::chain(&error),
                    "couldn't load a page of threads"
                );
                page.load = if error.lost_the_connection() {
                    let after = Unanswered { failures, problem };
                    let delay = after.delay();
                    let sender = self.delivery.sender().map(HostMessage::completion);
                    let wait = crate::core::runtime::runtime().spawn(async move {
                        match artisan_runtime::sleep(delay).await {
                            Ok(()) => {
                                sender
                                    .offer(HostCompletion::ThreadPageRetry(PageRetry {
                                        archived,
                                        generation,
                                    }))
                                    .await;
                            }
                            Err(error) => {
                                tracing::error!(
                                    archived,
                                    error = %::diagnostics::chain(&error),
                                    "waiting to load a page of threads again"
                                );
                            }
                        }
                    });
                    PageLoad::Retrying {
                        generation,
                        first,
                        direction,
                        after,
                        _wait: AbortOnDropHandle::new(wait),
                    }
                } else {
                    PageLoad::Failed(problem)
                };
            }
            Ok(result) => {
                page.load = PageLoad::Ready;
                self.merge_thread_page(archived, direction, started_seq, result, &changed);
            }
        }
        self.thread_pages.retire_removed();
        self.prune_threads();
        true
    }
    fn merge_thread_page(
        &mut self,
        archived: bool,
        direction: ThreadPageDirection,
        started_seq: artisan_api::Seq,
        result: artisan_api::ThreadsPage,
        changed: &HashSet<ThreadId>,
    ) {
        let older = matches!(direction, ThreadPageDirection::Older);
        let newer = matches!(direction, ThreadPageDirection::Newer);
        let index = usize::from(archived);
        let page = &mut self.thread_pages.pages[index];
        page.window = page.window.wrapping_add(1);
        if newer {
            page.at_latest = !result.newer;
        } else {
            if !older {
                let threads = &self.threads;
                page.retain(|id| {
                    threads
                        .get(id)
                        .is_some_and(|thread| thread.seq > started_seq)
                });
                page.at_latest = true;
            }
            page.next = result.next;
        }
        for thread in result.threads {
            let id = thread.id.clone();
            if self.thread_pages.deleted(&id) {
                continue;
            }
            self.expected.listed(&id);
            self.accept_thread(thread);
            if self
                .threads
                .get(&id)
                .is_some_and(|thread| listed_in(thread, archived))
            {
                self.thread_pages.pages[index].insert(&id, &self.threads);
            }
        }
        for run in result.runs {
            self.remember_run(run);
        }
        let page = &mut self.thread_pages.pages[index];
        if page.at_latest {
            let threads = &self.threads;
            changed
                .iter()
                .filter(|id| {
                    threads
                        .get(*id)
                        .is_some_and(|thread| listed_in(thread, archived))
                })
                .for_each(|id| page.insert(id, threads));
        }
        page.window(older, &self.threads);
    }

    pub fn ensure_thread(&mut self, id: &ThreadId) {
        if self.thread_pages.deleted(id) {
            return;
        }
        self.thread_pages.recent.retain(|known| known != id);
        self.thread_pages.recent.push_back(id.clone());
        while self.thread_pages.recent.len() > 32 {
            self.thread_pages.recent.pop_front();
        }
        if self.threads.contains_key(id) || self.thread_pages.direct.contains_key(id) {
            return;
        }
        self.thread_pages.unavailable.remove(id);
        self.thread_pages.queued.retain(|known| known != id);
        self.thread_pages.queued.push_back(id.clone());
        while self.thread_pages.queued.len() > 32 {
            self.thread_pages.queued.pop_front();
        }
        self.pump_thread_lookups();
    }
    fn pump_thread_lookups(&mut self) {
        while self.thread_pages.direct.len() < 4 {
            let Some(id) = self.thread_pages.queued.pop_back() else {
                break;
            };
            if self.threads.contains_key(&id) {
                continue;
            }
            self.thread_pages.generation = self.thread_pages.generation.wrapping_add(1);
            let generation = self.thread_pages.generation;
            let client = self.client.clone();
            let sender = self.delivery.sender().map(HostMessage::completion);
            let task_id = id.clone();
            let task = crate::core::runtime::runtime().spawn(async move {
                let result = client.thread(&task_id).await;
                sender
                    .offer(HostCompletion::ThreadLookup(task_id, generation, result))
                    .await;
            });
            self.thread_pages
                .direct
                .insert(id, (generation, AbortOnDropHandle::new(task)));
        }
    }
    pub(super) fn finish_thread_lookup(
        &mut self,
        id: ThreadId,
        generation: u64,
        result: Result<Thread, CallError>,
    ) -> bool {
        if self
            .thread_pages
            .direct
            .get(&id)
            .is_none_or(|(current, _)| *current != generation)
        {
            return false;
        }
        self.thread_pages.direct.remove(&id);
        match result {
            Ok(thread) => {
                let thread = self.thread_overlay.freshest(thread);
                self.accept_thread(thread);
            }
            Err(source) => {
                let missing = matches!(
                    source.refused(),
                    Some(artisan_api::Failure::Thread(artisan_api::ThreadFailure::NotFound { thread }))
                        if *thread == id
                );
                let error = LoadThreadError {
                    host: self.id.clone(),
                    thread: id.clone(),
                    source,
                };
                tracing::warn!(
                    host = %self.id,
                    thread = %id,
                    missing,
                    error = %::diagnostics::chain(&error),
                    "couldn't load a thread"
                );
                if missing {
                    self.forget_thread(&id);
                    self.thread_pages
                        .unavailable
                        .insert(id.clone(), ThreadUnavailable::Missing);
                } else if !self.threads.contains_key(&id) {
                    self.thread_pages
                        .unavailable
                        .insert(id.clone(), ThreadUnavailable::Failed(Arc::new(error)));
                }
            }
        }
        self.thread_pages.retire_removed();
        self.prune_threads();
        self.pump_thread_lookups();
        self.pending_events
            .push(HostEvent::ThreadChanged { thread_id: id });
        true
    }
    pub(super) fn is_deleted(&self, id: &ThreadId) -> bool {
        self.thread_pages.deleted(id)
    }
    fn accept_thread(&mut self, thread: Thread) -> Accepted {
        if self.thread_pages.deleted(&thread.id)
            || self
                .threads
                .get(&thread.id)
                .is_some_and(|old| old.seq > thread.seq)
            || self.thread_overlay.stale(&thread)
        {
            return Accepted::Refused;
        }
        self.thread_overlay.caught_up(&thread);
        self.sends.confirm_thread(&thread.id);
        let id = thread.id.clone();
        let shown = self.thread_overlay.shown(thread);
        let accepted = self
            .store_thread(shown)
            .map_or(Accepted::New, |old| Accepted::Replaced(Box::new(old)));
        self.release_creation_edits(&id);
        accepted
    }
    pub(super) fn remember_thread(&mut self, thread: Thread) -> bool {
        let id = thread.id.clone();
        let old = match self.accept_thread(thread) {
            Accepted::Refused => return false,
            Accepted::New => None,
            Accepted::Replaced(old) => Some(*old),
        };
        self.place_thread(&id, old.as_ref());
        true
    }
    pub(super) fn window_mark(&self, id: &ThreadId, page: usize) -> Option<WindowMark> {
        let listed = &self.thread_pages.pages[page];
        listed.members.contains(id).then_some(WindowMark {
            page,
            window: listed.window,
        })
    }
    pub(super) fn rejoin_page(&mut self, id: &ThreadId, mark: &WindowMark) {
        let page = &self.thread_pages.pages[mark.page];
        let back_in_window = self.threads.get(id).is_some_and(|thread| {
            thread.parent_thread_id.is_none()
                && usize::from(thread.archived) == mark.page
                && (page.window == mark.window || page.covers(thread, &self.threads))
        });
        if back_in_window {
            self.thread_pages.pages[mark.page].insert(id, &self.threads);
        }
    }
    pub(super) fn place_thread(&mut self, id: &ThreadId, old: Option<&Thread>) {
        let thread = self
            .threads
            .get(id)
            .unwrap_or_else(|| panic!("invariant: thread {id} is placed right after it is stored"));
        let index = usize::from(thread.archived);
        let top_level = thread.parent_thread_id.is_none();
        for page in &mut self.thread_pages.pages {
            if let PageLoad::Loading { changed, .. } = &mut page.load {
                changed.insert(id.clone());
                if changed.len() > CHANGES {
                    page.load = PageLoad::Failed(crate::core::Problem::new(
                        "The thread list changed while it loaded. Try again.",
                    ));
                }
            }
        }
        let moved = old.is_some_and(|old| usize::from(old.archived) != index);
        if moved {
            self.thread_pages.pages[1 - index].remove(id, None, &self.threads);
        }
        let page = &mut self.thread_pages.pages[index];
        let joined = top_level && page.is_loaded() && page.at_latest && !page.members.contains(id);
        if joined {
            page.insert(id, &self.threads);
        }
        if old.is_none() || moved || joined {
            self.prune_threads();
        }
    }
    pub(super) fn forget_thread(&mut self, id: &ThreadId) {
        let pages = &mut self.thread_pages;
        for page in &mut pages.pages {
            page.remove(id, None, &self.threads);
            if let PageLoad::Loading { changed, .. } = &mut page.load {
                changed.remove(id);
            }
        }
        pages.direct.remove(id);
        pages.queued.retain(|known| known != id);
        pages
            .unavailable
            .insert(id.clone(), ThreadUnavailable::Deleted);
        pages.removed.insert(id.clone(), pages.generation);
        pages.retire_removed();
        self.threads.remove(id);
        self.runs.remove(id);
        self.stopping.remove(id);
        self.drop_edits(id);
        self.expected.listed(id);
        self.sends.forget(id);
    }
    pub(super) fn drop_provisional(&mut self, id: &ThreadId) {
        for page in &mut self.thread_pages.pages {
            page.remove(id, None, &self.threads);
            if let PageLoad::Loading { changed, .. } = &mut page.load {
                changed.remove(id);
            }
        }
        self.drop_edits(id);
        self.expected.listed(id);
        self.threads.remove(id);
    }
    pub(super) fn prune_threads(&mut self) {
        let mut keep: HashSet<ThreadId> = self
            .thread_pages
            .pages
            .iter()
            .flat_map(|page| {
                let changed = match &page.load {
                    PageLoad::Loading { changed, .. } => Some(changed.iter()),
                    PageLoad::Unloaded
                    | PageLoad::Retrying { .. }
                    | PageLoad::Ready
                    | PageLoad::Failed(_) => None,
                };
                page.ids
                    .iter()
                    .chain(changed.into_iter().flatten())
                    .cloned()
            })
            .chain(self.thread_pages.recent.iter().cloned())
            .collect();
        keep.extend(
            self.threads
                .values()
                .filter(|thread| inbox_worthy(thread))
                .map(|thread| thread.id.clone()),
        );
        keep.extend(self.observed.borrow().iter().cloned());
        keep.extend(self.thread_overlay.kept().cloned());
        keep.extend(self.expected.kept().cloned());
        keep.extend(self.sends.kept().cloned());
        keep.extend(
            self.runs
                .iter()
                .filter(|(_, run)| run.status().is_live())
                .map(|(id, _)| id.clone()),
        );
        keep.extend(
            self.waiting
                .iter()
                .filter(|(_, waiting)| !waiting.is_empty())
                .map(|(id, _)| id.clone()),
        );

        self.threads.retain(|id, _| keep.contains(id));
        self.runs
            .retain(|id, run| self.threads.contains_key(id) || run.status().is_live());
        self.waiting
            .retain(|id, items| self.threads.contains_key(id) || !items.is_empty());
        self.thread_pages
            .unavailable
            .retain(|id, _| self.thread_pages.recent.contains(id));
    }
}
