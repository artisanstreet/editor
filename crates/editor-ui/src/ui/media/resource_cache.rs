use editor_core::runtime::AbortHandle;
use std::{
    any::{Any, TypeId},
    collections::VecDeque,
    marker::PhantomData,
    sync::{
        Arc, Mutex, MutexGuard, Weak,
        atomic::{AtomicU64, Ordering},
    },
};

static NEXT_CACHE: AtomicU64 = AtomicU64::new(1);

type Output = Box<dyn Any + Send>;
type Release = Box<dyn FnOnce(Output) + Send>;

struct Waiter {
    id: u64,
    wake: aqua::mailbox::Wake,
}

fn enlist(waiters: &mut Vec<Waiter>, id: u64, wake: aqua::mailbox::Wake) {
    if let Some(previous) = waiters.iter_mut().find(|known| known.id == id) {
        previous.wake = wake;
    } else {
        waiters.push(Waiter { id, wake });
    }
}

enum Slot {
    Pending {
        waiters: Vec<Waiter>,
        cancel: Option<AbortHandle>,
    },
    Ready {
        consumers: Vec<u64>,
        output: Output,
        release: Option<Release>,
    },
}

pub(crate) struct ViewLease {
    cache: Weak<ResourceCache>,
    waiter: u64,
    release: fn(&ResourceCache, u64),
}

impl Drop for ViewLease {
    fn drop(&mut self) {
        if let Some(cache) = self.cache.upgrade() {
            (self.release)(&cache, self.waiter);
        }
    }
}

struct Entry {
    loader: TypeId,
    owners: Vec<Arc<[u64]>>,
    source: Box<dyn Any + Send>,
    generation: u64,
    slot: Slot,
}

impl Entry {
    fn pending(&self) -> bool {
        matches!(self.slot, Slot::Pending { .. })
    }

    fn matches<L: ResourceLoader>(&self, source: &L::Source) -> bool {
        self.loader == TypeId::of::<L>() && self.source.downcast_ref::<L::Source>() == Some(source)
    }

    fn is_pending_ticket<L: ResourceLoader>(&self, ticket: &LoadTicket<L>) -> bool {
        self.generation == ticket.generation && self.pending() && self.matches::<L>(&ticket.source)
    }
}

impl Drop for Entry {
    fn drop(&mut self) {
        match &mut self.slot {
            Slot::Pending { waiters, cancel } => {
                if let Some(cancel) = cancel.take() {
                    cancel.abort();
                }
                for waiter in waiters.drain(..) {
                    (waiter.wake)();
                }
            }
            Slot::Ready {
                output, release, ..
            } => {
                if let Some(release) = release.take() {
                    release(std::mem::replace(output, Box::new(())));
                }
            }
        }
    }
}

struct State {
    closed: bool,
    generation: u64,
    entries: VecDeque<Entry>,
}

pub struct ResourceCache {
    id: u64,
    state: Mutex<State>,
}

impl std::fmt::Debug for ResourceCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResourceCache").finish_non_exhaustive()
    }
}

pub trait ResourceLoader: 'static {
    type Source: Clone + PartialEq + Send + 'static;
    type Output: Clone + Send + 'static;
}

pub(crate) enum Load<L: ResourceLoader> {
    Ready(L::Output),
    Pending,
    Start(LoadTicket<L>),
}

#[derive(Debug)]
pub struct LoadTicket<L: ResourceLoader> {
    cache: Weak<ResourceCache>,
    source: L::Source,
    generation: u64,
    marker: PhantomData<fn() -> L>,
}

impl Default for ResourceCache {
    fn default() -> Self {
        Self {
            id: NEXT_CACHE.fetch_add(1, Ordering::Relaxed),
            state: Mutex::new(State {
                closed: false,
                generation: 0,
                entries: VecDeque::new(),
            }),
        }
    }
}

impl ResourceCache {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub(crate) fn id(&self) -> u64 {
        self.id
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(crate) fn load<L: ResourceLoader>(
        self: &Arc<Self>,
        owner: &Arc<[u64]>,
        source: &L::Source,
        waiter: u64,
        wake: aqua::mailbox::Wake,
    ) -> Load<L> {
        let mut state = self.state();
        if state.closed {
            return Load::Pending;
        }
        if let Some(entry) = state
            .entries
            .iter_mut()
            .find(|entry| entry.matches::<L>(source))
        {
            if !entry.owners.iter().any(|known| known == owner) {
                entry.owners.push(Arc::clone(owner));
            }
            return match &mut entry.slot {
                Slot::Pending { waiters, .. } => {
                    enlist(waiters, waiter, wake);
                    Load::Pending
                }
                Slot::Ready {
                    consumers, output, ..
                } => {
                    if !consumers.contains(&waiter) {
                        consumers.push(waiter);
                    }
                    Load::Ready(
                        output
                            .downcast_ref::<L::Output>()
                            .expect("invariant: an entry's output has its loader's type")
                            .clone(),
                    )
                }
            };
        }
        state.generation = state.generation.wrapping_add(1);
        let generation = state.generation;
        state.entries.push_back(Entry {
            loader: TypeId::of::<L>(),
            owners: vec![Arc::clone(owner)],
            source: Box::new(source.clone()),
            generation,
            slot: Slot::Pending {
                waiters: vec![Waiter { id: waiter, wake }],
                cancel: None,
            },
        });
        drop(state);
        Load::Start(LoadTicket {
            cache: Arc::downgrade(self),
            source: source.clone(),
            generation,
            marker: PhantomData,
        })
    }

    fn remove(&self, mut removed: impl FnMut(&mut Entry) -> bool) -> bool {
        let mut state = self.state();
        let mut kept = VecDeque::with_capacity(state.entries.len());
        let mut gone = Vec::new();
        for mut entry in state.entries.drain(..) {
            if removed(&mut entry) {
                gone.push(entry);
            } else {
                kept.push_back(entry);
            }
        }
        state.entries = kept;
        let any = !gone.is_empty();
        drop(state);
        drop(gone);
        any
    }

    pub(crate) fn withdraw<L: ResourceLoader>(&self, source: &L::Source, waiter: u64) {
        self.withdraw_matching(waiter, |entry| entry.matches::<L>(source));
    }

    pub(crate) fn lease<L: ResourceLoader>(self: &Arc<Self>, waiter: u64) -> ViewLease {
        ViewLease {
            cache: Arc::downgrade(self),
            waiter,
            release: Self::release_view::<L>,
        }
    }

    fn release_view<L: ResourceLoader>(&self, waiter: u64) {
        self.withdraw_matching(waiter, |entry| entry.loader == TypeId::of::<L>());
    }

    fn withdraw_matching(&self, waiter: u64, matches: impl Fn(&Entry) -> bool) {
        self.remove(|entry| {
            if !matches(entry) {
                return false;
            }
            match &mut entry.slot {
                Slot::Pending { waiters, .. } => {
                    waiters.retain(|entry| entry.id != waiter);
                    waiters.is_empty()
                }
                Slot::Ready { consumers, .. } => {
                    consumers.retain(|id| *id != waiter);
                    consumers.is_empty()
                }
            }
        });
    }

    pub(crate) fn forget<L: ResourceLoader>(&self, source: &L::Source) {
        self.remove(|entry| entry.matches::<L>(source));
    }

    pub(crate) fn retain_owners(&self, owners: &[Vec<u64>]) {
        self.remove(|entry| {
            entry
                .owners
                .retain(|owner| owners.iter().any(|prefix| owner.starts_with(prefix)));
            entry.owners.is_empty()
        });
    }

    pub(crate) fn close(&self) {
        let mut state = self.state();
        state.closed = true;
        let entries = std::mem::take(&mut state.entries);
        drop(state);
        drop(entries);
    }
}

impl<L: ResourceLoader> LoadTicket<L> {
    pub(crate) fn current(&self) -> bool {
        let Some(cache) = self.cache.upgrade() else {
            return false;
        };
        let state = cache.state();
        state
            .entries
            .iter()
            .any(|entry| entry.is_pending_ticket(self))
    }

    pub(crate) fn cancel(&self) -> bool {
        let Some(cache) = self.cache.upgrade() else {
            return false;
        };
        let mut found = false;
        cache.remove(|entry| {
            let matched = !found && entry.is_pending_ticket(self);
            found |= matched;
            matched
        })
    }

    pub(crate) fn attach(&self, abort: AbortHandle) -> bool {
        let Some(cache) = self.cache.upgrade() else {
            abort.abort();
            return false;
        };
        let mut state = cache.state();
        let slot = state
            .entries
            .iter_mut()
            .find(|entry| entry.is_pending_ticket(self))
            .map(|entry| &mut entry.slot);
        match slot {
            Some(Slot::Pending { cancel, .. }) if cancel.is_none() => {
                *cancel = Some(abort);
                true
            }
            Some(_) | None => {
                drop(state);
                abort.abort();
                false
            }
        }
    }

    pub(crate) fn publish(
        self,
        output: L::Output,
        release: impl FnOnce(L::Output) + Send + 'static,
    ) -> bool {
        let Some(cache) = self.cache.upgrade() else {
            release(output);
            return false;
        };
        let mut state = cache.state();
        let Some(entry) = state
            .entries
            .iter_mut()
            .find(|entry| entry.is_pending_ticket(&self))
        else {
            drop(state);
            release(output);
            return false;
        };
        let Slot::Pending { waiters, .. } = &entry.slot else {
            unreachable!(
                "invariant: generation {} matched a pending entry",
                self.generation
            );
        };
        let generation = self.generation;
        let ready = Slot::Ready {
            consumers: waiters.iter().map(|waiter| waiter.id).collect(),
            output: Box::new(output),
            release: Some(Box::new(move |output: Output| {
                release(*output.downcast::<L::Output>().unwrap_or_else(|_| {
                    unreachable!("invariant: entry {generation} stores its loader's output type")
                }));
            })),
        };
        let Slot::Pending { waiters, .. } = std::mem::replace(&mut entry.slot, ready) else {
            unreachable!("invariant: generation {generation} matched a pending entry");
        };
        drop(state);
        for waiter in waiters {
            (waiter.wake)();
        }
        true
    }
}

#[cfg(test)]
#[path = "../../../tests/ui/media/resource_cache.rs"]
mod tests;
