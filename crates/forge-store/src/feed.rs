use artisan_api::{Envelope, Event, Seq};
use std::collections::{BTreeMap, VecDeque};
use std::ops::Deref;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::task::Poll;
use tokio::sync::Notify;
use tokio::sync::broadcast::error::{RecvError, TryRecvError};

#[derive(Clone, Copy, Debug)]
pub(crate) struct LiveLimit {
    pub bytes: usize,
    pub events: usize,
}

#[derive(Debug)]
pub struct Published {
    envelope: Envelope,
    json: OnceLock<Result<Arc<str>, Arc<serde_json::Error>>>,
}

impl Published {
    const fn new(envelope: Envelope) -> Self {
        Self {
            envelope,
            json: OnceLock::new(),
        }
    }

    pub fn json(&self) -> Result<Arc<str>, Arc<serde_json::Error>> {
        self.json
            .get_or_init(|| {
                serde_json::to_string(&self.envelope)
                    .map(Arc::from)
                    .map_err(Arc::new)
            })
            .clone()
    }

    fn live_bytes(&self) -> usize {
        if let Event::Live { text, .. } = &self.envelope.event {
            text.len()
        } else {
            0
        }
    }
}

impl serde::Serialize for Published {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.envelope.serialize(serializer)
    }
}

impl Deref for Published {
    type Target = Envelope;

    fn deref(&self) -> &Envelope {
        &self.envelope
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Origin {
    Local,
    Relayed,
}

pub(crate) enum Interest {
    Everything,
    LocalLive,
    PeerCommits,
    Only(Box<dyn Fn(&Event) -> bool + Send + Sync>),
}

impl std::fmt::Debug for Interest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Everything => "Everything",
            Self::LocalLive => "LocalLive",
            Self::PeerCommits => "PeerCommits",
            Self::Only(_) => "Only",
        })
    }
}

impl Interest {
    fn admits(&self, envelope: &Envelope, origin: Origin) -> bool {
        match self {
            Self::Everything => true,
            Self::LocalLive => envelope.seq.is_none() && origin == Origin::Local,
            Self::PeerCommits => envelope.seq.is_some() && origin == Origin::Relayed,
            Self::Only(wanted) => wanted(&envelope.event),
        }
    }
}

#[derive(Debug)]
enum Unread {
    Event(Arc<Published>),
    Missed { through: Seq },
}

#[derive(Clone, Copy, Debug)]
enum Attention {
    Reading,
    Away,
}

#[derive(Debug)]
struct Inbox {
    interest: Interest,
    attention: Attention,
    unread: VecDeque<Unread>,
    live: LiveLimit,
    lost: u64,
    arrived: Arc<Notify>,
}

impl Inbox {
    fn deliver(&mut self, event: &Arc<Published>, limit: LiveLimit) {
        match (event.seq, self.attention) {
            (Some(seq), Attention::Away) => self.miss(seq),
            (Some(_), Attention::Reading) => {
                self.unread.push_back(Unread::Event(Arc::clone(event)));
            }
            (None, Attention::Reading | Attention::Away) => {
                self.live.events += 1;
                self.live.bytes += event.live_bytes();
                self.unread.push_back(Unread::Event(Arc::clone(event)));
                if self.live.events > limit.events || self.live.bytes > limit.bytes {
                    self.lose_everything();
                }
            }
        }
        self.arrived.notify_one();
    }

    fn miss(&mut self, seq: Seq) {
        if let Some(Unread::Missed { through }) = self.unread.back_mut() {
            *through = seq;
        } else {
            self.unread.push_back(Unread::Missed { through: seq });
        }
    }

    fn lose_everything(&mut self) {
        self.lost += self.unread.len() as u64;
        self.unread = VecDeque::new();
        self.live = LiveLimit {
            bytes: 0,
            events: 0,
        };
    }

    fn step_away(&mut self) {
        self.attention = Attention::Away;
        for entry in std::mem::take(&mut self.unread) {
            match entry {
                Unread::Missed { through } => self.miss(through),
                Unread::Event(event) => match event.seq {
                    Some(seq) => self.miss(seq),
                    None => self.unread.push_back(Unread::Event(event)),
                },
            }
        }
    }

    fn take(&mut self) -> Option<Taken> {
        if self.lost > 0 {
            return Some(Taken::Lagged(std::mem::take(&mut self.lost)));
        }
        Some(match self.unread.pop_front()? {
            Unread::Missed { through } => Taken::Change(Change::Missed { through }),
            Unread::Event(event) => {
                if event.seq.is_none() {
                    self.live.events -= 1;
                    self.live.bytes -= event.live_bytes();
                }
                Taken::Change(Change::Event(event))
            }
        })
    }
}

#[derive(Debug)]
struct State {
    inboxes: BTreeMap<u64, Inbox>,
    next: u64,
    live_revision: u64,
    open: bool,
}

#[derive(Debug)]
struct Shared {
    limit: LiveLimit,
    state: Mutex<State>,
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn deliver(&self, state: &mut State, envelope: Envelope, origin: Origin) {
        let event = Arc::new(Published::new(envelope));
        for inbox in state.inboxes.values_mut() {
            if inbox.interest.admits(&event, origin) {
                inbox.deliver(&event, self.limit);
            }
        }
    }
}

struct Publishing(Arc<Shared>);

impl Drop for Publishing {
    fn drop(&mut self) {
        let mut state = self.0.state();
        state.open = false;
        for inbox in state.inboxes.values() {
            inbox.arrived.notify_one();
        }
    }
}

#[derive(Clone)]
pub(crate) struct Feed(Arc<Publishing>);

impl Feed {
    pub(crate) fn new(limit: LiveLimit) -> Self {
        Self(Arc::new(Publishing(Arc::new(Shared {
            limit,
            state: Mutex::new(State {
                inboxes: BTreeMap::new(),
                next: 0,
                live_revision: 0,
                open: true,
            }),
        }))))
    }

    fn shared(&self) -> &Arc<Shared> {
        &self.0.0
    }

    pub(crate) fn publish(&self, committed: Vec<Envelope>, origin: Origin) {
        let shared = self.shared();
        let mut state = shared.state();
        for envelope in committed {
            shared.deliver(&mut state, envelope, origin);
        }
    }

    pub(crate) fn publish_live(&self, event: Event, origin: Origin) {
        let shared = self.shared();
        let mut state = shared.state();
        state.live_revision += 1;
        let envelope = Envelope {
            seq: None,
            live_revision: state.live_revision,
            edits: None,
            event,
        };
        shared.deliver(&mut state, envelope, origin);
    }

    pub(crate) fn live_revision(&self) -> u64 {
        self.shared().state().live_revision
    }

    pub(crate) fn subscribe(&self, interest: Interest) -> Subscription {
        let shared = Arc::clone(self.shared());
        let arrived = Arc::new(Notify::new());
        let mut state = shared.state();
        let id = state.next;
        state.next += 1;
        state.inboxes.insert(
            id,
            Inbox {
                interest,
                attention: Attention::Reading,
                unread: VecDeque::new(),
                live: LiveLimit {
                    bytes: 0,
                    events: 0,
                },
                lost: 0,
                arrived: Arc::clone(&arrived),
            },
        );
        drop(state);
        Subscription {
            shared,
            id,
            arrived,
        }
    }

    pub(crate) fn follow(&self, interest: Interest) -> Follower {
        Follower(self.subscribe(interest))
    }

    pub(crate) fn unread_events(&self) -> usize {
        self.shared()
            .state()
            .inboxes
            .values()
            .flat_map(|inbox| &inbox.unread)
            .filter(|entry| matches!(entry, Unread::Event(_)))
            .count()
    }

    pub(crate) fn unread_live_bytes(&self) -> usize {
        self.shared()
            .state()
            .inboxes
            .values()
            .map(|inbox| inbox.live.bytes)
            .sum()
    }
}

enum Taken {
    Change(Change),
    Lagged(u64),
    Closed,
}

#[derive(Clone, Debug)]
pub enum Change {
    Event(Arc<Published>),
    Missed { through: Seq },
}

impl Change {
    fn kept(self) -> Arc<Published> {
        match self {
            Self::Event(event) => event,
            Self::Missed { through } => unreachable!(
                "invariant: only a follower steps away, yet a subscription missed changes through seq {through}"
            ),
        }
    }
}

#[derive(Debug)]
pub struct Subscription {
    shared: Arc<Shared>,
    id: u64,
    arrived: Arc<Notify>,
}

impl Subscription {
    fn with_inbox<T>(&self, work: impl FnOnce(&mut Inbox) -> T) -> (T, bool) {
        let mut state = self.shared.state();
        let open = state.open;
        let inbox = state.inboxes.get_mut(&self.id).unwrap_or_else(|| {
            unreachable!(
                "invariant: subscription {} keeps its inbox until it is dropped",
                self.id
            )
        });
        (work(inbox), open)
    }

    fn take(&self) -> Option<Taken> {
        match self.with_inbox(Inbox::take) {
            (Some(taken), _) => Some(taken),
            (None, false) => Some(Taken::Closed),
            (None, true) => None,
        }
    }

    async fn next(&self) -> Result<Change, RecvError> {
        loop {
            match self.take() {
                Some(Taken::Change(change)) => return Ok(change),
                Some(Taken::Lagged(missed)) => return Err(RecvError::Lagged(missed)),
                Some(Taken::Closed) => return Err(RecvError::Closed),
                None => self.arrived.notified().await,
            }
        }
    }

    #[expect(
        clippy::needless_pass_by_ref_mut,
        reason = "a second task receiving at the same time would take the first one's wakeups"
    )]
    pub async fn recv(&mut self) -> Result<Arc<Published>, RecvError> {
        self.next().await.map(Change::kept)
    }

    pub fn try_recv(&self) -> Result<Arc<Published>, TryRecvError> {
        match self.take() {
            Some(Taken::Change(change)) => Ok(change.kept()),
            Some(Taken::Lagged(missed)) => Err(TryRecvError::Lagged(missed)),
            Some(Taken::Closed) => Err(TryRecvError::Closed),
            None => Err(TryRecvError::Empty),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.with_inbox(|inbox| inbox.unread.is_empty()).0
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        let inbox = self.shared.state().inboxes.remove(&self.id);
        drop(inbox);
    }
}

#[derive(Debug)]
pub struct Follower(Subscription);

impl Follower {
    pub async fn next(&self) -> Result<Change, RecvError> {
        self.0.next().await
    }

    pub async fn while_blocked<T>(&self, blocked: impl Future<Output = T>) -> T {
        let mut blocked = std::pin::pin!(blocked);
        let first = std::future::poll_fn(|cx| Poll::Ready(blocked.as_mut().poll(cx))).await;
        if let Poll::Ready(done) = first {
            return done;
        }
        let _away = Away::leave(&self.0);
        blocked.await
    }
}

struct Away<'a>(&'a Subscription);

impl<'a> Away<'a> {
    fn leave(subscription: &'a Subscription) -> Self {
        subscription.with_inbox(Inbox::step_away);
        Self(subscription)
    }
}

impl Drop for Away<'_> {
    fn drop(&mut self) {
        self.0
            .with_inbox(|inbox| inbox.attention = Attention::Reading);
    }
}
