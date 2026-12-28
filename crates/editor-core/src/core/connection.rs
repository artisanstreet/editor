use crate::core::client::{CallError, ForgeClient, ForgeFault, ResponseError};
use crate::core::delivery::MappedSender;
use crate::core::host::HostMessage;
use crate::core::hosts::HostId;
use crate::core::runtime::AbortOnDropHandle;
use crate::core::runtime::runtime;
use artisan_account::relay_client::{Redial, RelayClose};
use artisan_api::{Envelope, Event, Seq, ThreadId};
use futures::StreamExt as _;
use sse_core::{SseDecoder, SseEvent, SseStream, SseStreamError};
use std::num::{NonZeroU32, NonZeroUsize};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tokio::sync::{Notify, watch};

const FRAME_LIMIT: NonZeroUsize = NonZeroUsize::new(4 * 1024 * 1024).unwrap();
const EVENT_BUDGET: usize = 16 * 1024 * 1024;
const HEALTHY_STREAM: Duration = Duration::from_secs(30);
const _: () = assert!(
    FRAME_LIMIT.get() <= EVENT_BUDGET,
    "an admitted event must fit the event budget"
);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotificationSource {
    Editor,
    Forge,
}

#[derive(Debug)]
pub enum Update {
    Notifications(NotificationSource),
    State(Box<artisan_api::State>),
    Sidebar(Box<artisan_api::State>),
    Resume(Box<artisan_api::State>),
    Event(Box<Envelope>, tokio::sync::OwnedSemaphorePermit),
    Status(ConnectionStatus),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConnectionStatus {
    Connecting,
    Reconnecting {
        attempt: u32,
    },
    Live,
    Offline {
        attempt: u32,
        reason: crate::core::Problem,
        fault: Option<ForgeFault>,
    },
}

enum End {
    Closed,
    Reset,
    Observation,
    Dropped,
}

#[derive(Clone, Copy, Debug)]
pub struct Deadlines {
    pub open: Duration,
    pub unannounced_silence: Duration,
}

impl Deadlines {
    pub const FORGE: Self = Self {
        open: Duration::from_secs(30),
        unannounced_silence: Duration::from_secs(45),
    };
}

const SILENCE_MARGIN: Duration = Duration::from_secs(5);

fn silence_cutoff(heartbeat: Duration) -> Duration {
    heartbeat.saturating_mul(2).saturating_add(SILENCE_MARGIN)
}

#[derive(Clone, Debug)]
struct Silence(Arc<AtomicU64>);

impl Silence {
    fn new(cutoff: Duration) -> Self {
        Self(Arc::new(AtomicU64::new(millis(cutoff))))
    }

    fn cutoff(&self) -> Duration {
        Duration::from_millis(self.0.load(Ordering::Relaxed))
    }

    fn learn(&self, event: &Event) {
        if let Event::Hello {
            heartbeat_ms: Some(heartbeat @ 1..),
            ..
        } = event
        {
            self.0.store(
                millis(silence_cutoff(Duration::from_millis(*heartbeat))),
                Ordering::Relaxed,
            );
        }
    }
}

fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

#[derive(Debug, thiserror::Error)]
pub enum SessionError {
    #[error("read Forge's state")]
    State(#[source] CallError),
    #[error("Forge did not open its event stream within {} seconds", within.as_secs_f32())]
    OpenTimedOut { within: Duration },
    #[error("open the event stream")]
    Open(#[source] reqwest::Error),
    #[error("Forge refused the event stream")]
    Refused(#[source] ResponseError),
    #[error("read Forge's event stream")]
    Read(#[source] reqwest::Error),
    #[error("Forge's event stream sent nothing, not even a heartbeat, for {} seconds", silent_for.as_secs())]
    Silent { silent_for: Duration },
    #[error("a Forge event exceeded the {limit}-byte frame limit; resnapshot required")]
    FrameTooLarge { limit: usize },
    #[error("Forge sent an invalid event; resnapshot required")]
    InvalidEvent(#[source] serde_json::Error),
    #[error("Forge streamed setting {key} without its revision; resnapshot required")]
    UnsequencedSetting { key: String },
    #[error("Forge's event protocol changed to {protocol}; update Forge or the Editor")]
    ProtocolChanged { protocol: u32 },
    #[error("subscribe to Forge's events through the Relay")]
    Subscribe(#[source] artisan_account::relay_client::RelayCallError),
    #[error("read Forge's events through the Relay")]
    RelayEvent(#[source] artisan_account::relay_client::EventStreamError),
    #[error("measure a Relay event")]
    Encode(#[source] serde_json::Error),
}

impl SessionError {
    fn timed_out(&self) -> bool {
        match self {
            Self::Silent { .. } | Self::OpenTimedOut { .. } => true,
            Self::Open(error) | Self::Read(error) => error.is_timeout(),
            Self::State(error) => error.fault() == ForgeFault::Unresponsive,
            Self::Refused(_)
            | Self::ProtocolChanged { .. }
            | Self::Subscribe(_)
            | Self::FrameTooLarge { .. }
            | Self::InvalidEvent(_)
            | Self::UnsequencedSetting { .. }
            | Self::RelayEvent(_)
            | Self::Encode(_) => false,
        }
    }

    fn relay_close(&self) -> Option<RelayClose> {
        match self {
            Self::State(error) => match &*error.failure {
                crate::core::client::CallFailure::Relay(error) => error.relay_close(),
                crate::core::client::CallFailure::Build(_)
                | crate::core::client::CallFailure::Reach(_)
                | crate::core::client::CallFailure::Answer(_)
                | crate::core::client::CallFailure::Read(_)
                | crate::core::client::CallFailure::Preview(_)
                | crate::core::client::CallFailure::ReserveResource { .. }
                | crate::core::client::CallFailure::WriteResource { .. }
                | crate::core::client::CallFailure::Decode(_)
                | crate::core::client::CallFailure::Inconsistent { .. }
                | crate::core::client::CallFailure::Incompatible { .. }
                | crate::core::client::CallFailure::StreamingBody
                | crate::core::client::CallFailure::EncodeBody(_)
                | crate::core::client::CallFailure::Task(_) => None,
            },
            Self::Subscribe(error) => error.relay_close(),
            Self::RelayEvent(error) => error.relay_close(),
            Self::OpenTimedOut { .. }
            | Self::Open(_)
            | Self::Refused(_)
            | Self::Read(_)
            | Self::Silent { .. }
            | Self::FrameTooLarge { .. }
            | Self::InvalidEvent(_)
            | Self::UnsequencedSetting { .. }
            | Self::ProtocolChanged { .. }
            | Self::Encode(_) => None,
        }
    }

    async fn diagnose(&self, client: &ForgeClient) -> Option<ForgeFault> {
        if !self.timed_out() {
            self.fault()
        } else if client.accepts_connections().await {
            Some(ForgeFault::Unresponsive)
        } else {
            Some(ForgeFault::Unreachable)
        }
    }

    fn fault(&self) -> Option<ForgeFault> {
        match self {
            Self::State(error) => Some(error.fault()),
            Self::Refused(error) => Some(error.fault()),
            Self::ProtocolChanged { protocol } => Some(ForgeFault::Incompatible(
                crate::core::client::Outdated::of(*protocol),
            )),
            Self::Subscribe(error) => match &*error.failure {
                artisan_account::relay_client::CallFailure::Refused(error) => {
                    Some(ForgeFault::of(&error.failure))
                }
                artisan_account::relay_client::CallFailure::Open(_)
                | artisan_account::relay_client::CallFailure::Exchange(_) => {
                    error.relay_close().and_then(ForgeFault::of_close)
                }
                artisan_account::relay_client::CallFailure::Closed
                | artisan_account::relay_client::CallFailure::TimedOut
                | artisan_account::relay_client::CallFailure::Decode(_)
                | artisan_account::relay_client::CallFailure::Bytes(_)
                | artisan_account::relay_client::CallFailure::TooLarge { .. } => None,
            },
            Self::RelayEvent(error) => error.relay_close().and_then(ForgeFault::of_close),
            Self::OpenTimedOut { .. }
            | Self::Open(_)
            | Self::Read(_)
            | Self::Silent { .. }
            | Self::FrameTooLarge { .. }
            | Self::InvalidEvent(_)
            | Self::UnsequencedSetting { .. }
            | Self::Encode(_) => None,
        }
    }
}

pub trait UpdateSink: Send + Sync {
    fn deliver(&self, update: Update) -> impl Future<Output = bool> + Send;
    fn receiver_gone(&self) -> bool;
}

impl<U: Send> UpdateSink for MappedSender<Update, U> {
    async fn deliver(&self, update: Update) -> bool {
        self.send(update).await.is_ok()
    }

    fn receiver_gone(&self) -> bool {
        self.is_closed()
    }
}

impl UpdateSink for tokio::sync::mpsc::Sender<Update> {
    async fn deliver(&self, update: Update) -> bool {
        self.send(update).await.is_ok()
    }

    fn receiver_gone(&self) -> bool {
        self.is_closed()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Demand {
    Paused,
    Offline,
    Activity,
    Sidebar,
    Workspace,
    #[default]
    Conversation,
    Desktop,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Subscription {
    pub(super) demand: Demand,
    network: u64,
}

impl Subscription {
    pub(super) const fn new(demand: Demand) -> Self {
        Self { demand, network: 0 }
    }

    pub(super) fn change(&mut self, demand: Demand) {
        if demand.stopped() {
            self.network += 1;
        }
        self.demand = demand;
    }
}

impl Demand {
    pub(super) const fn stopped(self) -> bool {
        matches!(self, Self::Paused | Self::Offline)
    }

    pub(super) const fn active(self) -> bool {
        matches!(self, Self::Workspace | Self::Conversation | Self::Desktop)
    }
}

pub(super) fn follow(
    host: &HostId,
    client: ForgeClient,
    updates: MappedSender<Update, HostMessage>,
    retry: Arc<Notify>,
    observed: watch::Receiver<Option<ThreadId>>,
    demand: watch::Receiver<Subscription>,
    cursor: Cursor,
) -> AbortOnDropHandle<()> {
    let span = tracing::info_span!("host_events", %host);
    AbortOnDropHandle::new(runtime().spawn(tracing::Instrument::instrument(
        run_scoped(
            client,
            updates,
            retry,
            observed,
            demand,
            Deadlines::FORGE,
            cursor,
        ),
        span,
    )))
}

pub async fn run(
    client: ForgeClient,
    updates: impl UpdateSink,
    retry: Arc<Notify>,
    observed: watch::Receiver<Option<ThreadId>>,
    deadlines: Deadlines,
) {
    let (_fixed, demand) = watch::channel(Subscription::new(Demand::Conversation));
    run_scoped(
        client,
        updates,
        retry,
        observed,
        demand,
        deadlines,
        Cursor::default(),
    )
    .await;
}

async fn ready(
    demand: &mut watch::Receiver<Subscription>,
    cursor: &mut Cursor,
    updates: &impl UpdateSink,
) -> Option<Subscription> {
    loop {
        let subscription = *demand.borrow_and_update();
        if !subscription.demand.stopped() {
            return Some(subscription);
        }
        cursor.stream = None;
        if subscription.demand == Demand::Offline
            && !updates
                .deliver(Update::Status(ConnectionStatus::Offline {
                    attempt: 1,
                    reason: crate::core::Problem::new("This device is offline."),
                    fault: Some(ForgeFault::Unreachable),
                }))
                .await
        {
            return None;
        }
        if demand.changed().await.is_err() {
            return None;
        }
    }
}

async fn run_scoped(
    client: ForgeClient,
    updates: impl UpdateSink,
    retry: Arc<Notify>,
    mut observed: watch::Receiver<Option<ThreadId>>,
    mut demand: watch::Receiver<Subscription>,
    deadlines: Deadlines,
    mut cursor: Cursor,
) {
    let budget = Arc::new(tokio::sync::Semaphore::new(EVENT_BUDGET));
    let mut opening = Opening::Fresh;
    let mut network = demand.borrow().network;
    loop {
        let Some(subscription) = ready(&mut demand, &mut cursor, &updates).await else {
            return;
        };
        if network != subscription.network {
            network = subscription.network;
            cursor.stream = None;
            opening = Opening::Observed { failures: 0 };
        }
        cursor.select(subscription.demand);
        if let Some(status) = opening.status()
            && !updates.deliver(Update::Status(status)).await
        {
            return;
        }
        cursor.live_since = None;
        let route = client.relay();
        let result = tokio::select! {
            biased;
            changed = demand.changed() => {
                if changed.is_err() { return; }
                Ok(End::Observation)
            }
            result = session(&client, &mut cursor, &updates, &retry, &mut observed, &budget, deadlines) => result,
        };
        if !matches!(result, Ok(End::Observation)) {
            cursor.stream = None;
        }
        if matches!(result, Err(_) | Ok(End::Closed)) && client.fallback(route.as_ref()) {
            opening = Opening::Observed {
                failures: opening.failures(),
            };
            continue;
        }
        if updates.receiver_gone() {
            return;
        }
        let failure = match result {
            Ok(End::Reset) => {
                cursor.since = None;
                cursor.engines_revision = None;
                cursor.browsers_revision = None;
                opening = Opening::Fresh;
                continue;
            }
            Ok(End::Observation) => {
                opening = Opening::Observed {
                    failures: opening.failures(),
                };
                continue;
            }
            Ok(End::Dropped) => return,
            Ok(End::Closed) => Failure::closed(&client),
            Err(error) => tokio::select! {
                biased;
                changed = demand.wait_for(|current| current.network != network) => {
                    if changed.is_err() { return; }
                    continue;
                }
                failure = Failure::diagnose(&client, &error) => failure,
            },
        };
        let attempt = opening.next_attempt(&cursor);
        opening = Opening::Failed { attempt };
        if !updates
            .deliver(Update::Status(ConnectionStatus::Offline {
                attempt: attempt.get(),
                reason: failure.reason,
                fault: failure.fault,
            }))
            .await
        {
            return;
        }
        let presence = route.as_ref().and_then(|client| client.take_presence());
        tokio::select! {
            () = retry.notified() => {},
            changed = demand.wait_for(|current| current.network != network) => {
                if changed.is_err() { return; }
            }
            () = wait_for_redial(attempt, failure.close, presence) => {},
        }
    }
}

struct Failure {
    reason: crate::core::Problem,
    fault: Option<ForgeFault>,
    close: Option<RelayClose>,
}

impl Failure {
    fn closed(client: &ForgeClient) -> Self {
        Self {
            reason: crate::core::Problem::new(format!(
                "{} closed its event stream.",
                client.name()
            )),
            fault: None,
            close: None,
        }
    }

    async fn diagnose(client: &ForgeClient, error: &SessionError) -> Self {
        let fault = error.diagnose(client).await;
        Self {
            reason: crate::core::Problem::caused_by(
                fault.map_or_else(
                    || format!("Lost the connection to {}.", client.name()),
                    |fault| fault.sentence(client.name()),
                ),
                error,
            ),
            fault,
            close: error.relay_close(),
        }
    }
}

async fn wait_for_redial(
    attempt: NonZeroU32,
    close: Option<RelayClose>,
    presence: Option<artisan_account::relay_client::Presence>,
) {
    let Some(wait) = redial_wait(attempt.get(), close) else {
        tracing::warn!(
            close = close.as_ref().map(tracing::field::display),
            "the Relay turned this computer away for good; waiting to be asked before reconnecting"
        );
        return std::future::pending().await;
    };
    if let Some(presence) = presence {
        match presence.online().await {
            Ok(()) => return,
            Err(error) => {
                tracing::debug!(error = %::diagnostics::chain(&error), "lost the Forge presence subscription");
            }
        }
    }
    if let Err(error) = artisan_runtime::sleep(wait).await {
        tracing::warn!(%error, "could not wait to resume the Forge subscription");
    }
}

#[must_use]
pub fn redial_wait(attempt: u32, close: Option<RelayClose>) -> Option<Duration> {
    Redial::after(close).delay(backoff(attempt))
}

enum Opening {
    Fresh,
    Observed { failures: u32 },
    Failed { attempt: NonZeroU32 },
}

impl Opening {
    fn next_attempt(&self, cursor: &Cursor) -> NonZeroU32 {
        if cursor
            .live_since
            .is_some_and(|live| live.elapsed() >= HEALTHY_STREAM)
        {
            NonZeroU32::MIN
        } else {
            NonZeroU32::MIN.saturating_add(self.failures())
        }
    }

    fn status(&self) -> Option<ConnectionStatus> {
        match self {
            Self::Fresh => Some(ConnectionStatus::Connecting),
            Self::Observed { .. } => None,
            Self::Failed { attempt } => Some(ConnectionStatus::Reconnecting {
                attempt: attempt.get(),
            }),
        }
    }

    fn failures(&self) -> u32 {
        match self {
            Self::Fresh => 0,
            Self::Observed { failures } => *failures,
            Self::Failed { attempt } => attempt.get(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Coverage {
    Sidebar,
    Workspace,
}

#[derive(Clone, Debug)]
pub(super) struct BackgroundStarts(Arc<tokio::sync::Semaphore>);

impl Default for BackgroundStarts {
    fn default() -> Self {
        Self(Arc::new(tokio::sync::Semaphore::new(3)))
    }
}

#[derive(Debug, Default)]
pub(super) struct Cursor {
    requested: Demand,
    background: BackgroundStarts,
    snapshot: Option<Coverage>,
    legacy: bool,
    stream: Option<artisan_account::relay_client::RelayEventStream>,
    since: Option<Seq>,
    engines_revision: Option<u64>,
    browsers_revision: Option<u64>,
    live_since: Option<crate::core::runtime::TimerInstant>,
}

impl Cursor {
    pub(super) fn restored(since: Option<Seq>, background: BackgroundStarts) -> Self {
        Self {
            background,
            snapshot: since.map(|_| Coverage::Sidebar),
            since,
            ..Self::default()
        }
    }

    fn needs_metadata(&self) -> bool {
        self.scope().active() && self.snapshot == Some(Coverage::Sidebar)
    }

    fn scope(&self) -> Demand {
        if self.legacy && !self.requested.active() {
            Demand::Workspace
        } else {
            self.requested
        }
    }

    async fn start(&self) -> Option<tokio::sync::OwnedSemaphorePermit> {
        if self.requested.active()
            || (self.stream.is_some()
                && (self.since.is_some() || self.requested == Demand::Activity))
        {
            return None;
        }
        Some(
            Arc::clone(&self.background.0)
                .acquire_owned()
                .await
                .expect("invariant: the background connection queue is never closed"),
        )
    }

    fn select(&mut self, requested: Demand) {
        self.requested = requested;
        if self.scope() == Demand::Sidebar && self.since.is_some() {
            self.snapshot = Some(Coverage::Sidebar);
        }
    }

    fn events_path(&self, head: Seq, observed: Option<&ThreadId>) -> String {
        let mut query = url::form_urlencoded::Serializer::new(String::new());
        query
            .append_pair("since", &head.to_string())
            .append_pair("summary", "true")
            .append_pair("deltas", "true");
        match self.scope() {
            Demand::Paused | Demand::Offline => {
                unreachable!("invariant: a paused Forge never opens a stream")
            }
            Demand::Activity => {
                query.append_pair("view", "activity");
            }
            Demand::Sidebar => {
                query.append_pair("view", "sidebar");
            }
            Demand::Workspace | Demand::Conversation | Demand::Desktop => {
                query.append_pair("browsers", "true");
                if self.scope() == Demand::Conversation
                    && let Some(thread) = observed
                {
                    query.append_pair("thread", &thread.to_string());
                }
                if let Some(revision) = self.engines_revision {
                    query.append_pair("engines_since", &revision.to_string());
                }
                if let Some(revision) = self.browsers_revision {
                    query.append_pair("browsers_since", &revision.to_string());
                }
            }
        }
        format!("/events?{}", query.finish())
    }

    fn needs_fallback(&mut self, supports_views: bool) -> bool {
        let fallback = !supports_views && !self.scope().active();
        self.legacy = !supports_views;
        fallback
    }

    fn note_revisions(&mut self, event: &Event) {
        if let Some(revision) = event.engines_revision() {
            self.engines_revision = Some(revision);
        }
        if let Some(revision) = event.browsers_revision() {
            self.browsers_revision = Some(revision);
        }
    }
}

fn backoff(attempt: u32) -> Duration {
    Duration::from_millis(250 * 2_u64.saturating_pow(attempt.min(6))).min(Duration::from_secs(15))
}

async fn open_events(
    client: &ForgeClient,
    head: Seq,
    cursor: &Cursor,
    observed: &mut watch::Receiver<Option<ThreadId>>,
    deadlines: Deadlines,
) -> Result<reqwest::Response, SessionError> {
    let observation = observed.borrow_and_update().clone();
    let path = cursor.events_path(head, observation.as_ref());
    artisan_runtime::timeout(deadlines.open, async {
        let response = client
            .raw()
            .get(client.url(&path))
            .header("accept", "text/event-stream")
            .send()
            .await
            .map_err(SessionError::Open)?;
        crate::core::client::check(response)
            .await
            .map_err(SessionError::Refused)
    })
    .await
    .map_err(|_elapsed| SessionError::OpenTimedOut {
        within: deadlines.open,
    })?
}

async fn load_snapshot(
    client: &ForgeClient,
    cursor: &mut Cursor,
    updates: &impl UpdateSink,
) -> Result<Option<Seq>, SessionError> {
    if cursor.since.is_some() || !cursor.scope().active() {
        client.discard_prefetched_state();
    }
    if cursor.scope() == Demand::Activity {
        return Ok(Some(Seq::MAX));
    }
    let (state, coverage, resume) = match cursor.since {
        Some(since) if cursor.needs_metadata() => {
            let (state, resumed) = client
                .resume_state(since)
                .await
                .map_err(SessionError::State)?;
            (state, Coverage::Workspace, resumed.then_some(since))
        }
        Some(head) => return Ok(Some(head)),
        None if cursor.scope() == Demand::Sidebar => (
            client.sidebar_state().await.map_err(SessionError::State)?,
            Coverage::Sidebar,
            None,
        ),
        None => (
            client.state().await.map_err(SessionError::State)?,
            Coverage::Workspace,
            None,
        ),
    };
    let head = resume.unwrap_or(state.head);
    let engines_revision = state.engines_revision;
    let browsers_revision = state.browsers_revision;
    let update = match coverage {
        Coverage::Sidebar => Update::Sidebar(Box::new(state)),
        Coverage::Workspace if resume.is_some() => Update::Resume(Box::new(state)),
        Coverage::Workspace => Update::State(Box::new(state)),
    };
    if !updates.deliver(update).await {
        return Ok(None);
    }
    cursor.snapshot = Some(coverage);
    cursor.since = Some(head);
    cursor.engines_revision = engines_revision;
    cursor.browsers_revision = browsers_revision;
    Ok(Some(head))
}

async fn live(updates: &impl UpdateSink, push: bool) -> bool {
    let source = if push {
        NotificationSource::Forge
    } else {
        NotificationSource::Editor
    };
    updates.deliver(Update::Notifications(source)).await
        && updates
            .deliver(Update::Status(ConnectionStatus::Live))
            .await
}

async fn session(
    client: &ForgeClient,
    cursor: &mut Cursor,
    updates: &impl UpdateSink,
    retry: &Notify,
    observed: &mut watch::Receiver<Option<ThreadId>>,
    budget: &Arc<tokio::sync::Semaphore>,
    deadlines: Deadlines,
) -> Result<End, SessionError> {
    if client.is_relay() {
        return relay_session(client, cursor, updates, retry, observed, budget, deadlines).await;
    }
    let Some(head) = load_snapshot(client, cursor, updates).await? else {
        return Ok(End::Dropped);
    };
    let response = open_events(client, head, cursor, observed, deadlines).await?;
    if cursor.needs_fallback(response.headers().contains_key("x-artisan-event-views")) {
        return Ok(End::Reset);
    }
    if !live(updates, response.headers().contains_key("x-artisan-push")).await {
        return Ok(End::Dropped);
    }
    cursor.live_since = Some(crate::core::runtime::TimerInstant::now());
    let silence = Silence::new(deadlines.unannounced_silence);
    let mut stream = SseStream::with_decoder(SseDecoder::with_limit(FRAME_LIMIT));
    stream.attach(with_heartbeat(response.bytes_stream(), silence.clone()));
    loop {
        let event = tokio::select! {
            event = stream.next() => event,
            () = retry.notified() => return Ok(End::Observation),
            _ = observed.changed(), if cursor.scope() == Demand::Conversation => return Ok(End::Observation),
        };
        let Some(event) = event else {
            return Ok(End::Closed);
        };
        let event = match event {
            Ok(event) => event,
            Err(SseStreamError::Inner(Transport::Read(error))) => {
                return Err(SessionError::Read(error));
            }
            Err(SseStreamError::Inner(Transport::Silent)) => {
                return Err(SessionError::Silent {
                    silent_for: silence.cutoff(),
                });
            }
            Err(SseStreamError::PayloadTooLarge(_)) => {
                cursor.since = None;
                return Err(SessionError::FrameTooLarge {
                    limit: FRAME_LIMIT.get(),
                });
            }
        };
        let SseEvent::Message(message) = event else {
            continue;
        };
        let envelope = decode_envelope(&message.data, &mut cursor.since)?;
        silence.learn(&envelope.event);
        let Some(admitted) = admit(
            envelope,
            message.data.len(),
            cursor,
            budget,
            retry,
            observed,
        )
        .await?
        else {
            return Ok(End::Observation);
        };
        match admitted {
            Admitted::Reset => return Ok(End::Reset),
            Admitted::Event(envelope, permit) => {
                let seq = envelope.seq;
                cursor.note_revisions(&envelope.event);
                if !updates.deliver(Update::Event(envelope, permit)).await {
                    return Ok(End::Dropped);
                }
                if let Some(seq) = seq {
                    cursor.since = Some(seq);
                }
            }
        }
    }
}

enum Transport {
    Read(reqwest::Error),
    Silent,
}

impl std::fmt::Display for Transport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Read(error) => error.fmt(f),
            Self::Silent => f.write_str("no heartbeat"),
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn with_heartbeat<B: Send + 'static>(
    bytes: impl futures::Stream<Item = reqwest::Result<B>> + Send + 'static,
    silence: Silence,
) -> futures::stream::BoxStream<'static, Result<B, Transport>> {
    futures::stream::unfold(Some(Box::pin(bytes)), move |bytes| {
        let cutoff = silence.cutoff();
        async move {
            let mut bytes = bytes?;
            match tokio::time::timeout(cutoff, bytes.next()).await {
                Ok(Some(Ok(chunk))) => Some((Ok(chunk), Some(bytes))),
                Ok(Some(Err(error))) => Some((Err(Transport::Read(error)), Some(bytes))),
                Ok(None) => None,
                Err(_elapsed) => Some((Err(Transport::Silent), None)),
            }
        }
    })
    .boxed()
}

#[cfg(target_arch = "wasm32")]
fn with_heartbeat<B: 'static>(
    bytes: impl futures::Stream<Item = reqwest::Result<B>> + 'static,
    silence: Silence,
) -> futures::stream::LocalBoxStream<'static, Result<B, Transport>> {
    futures::stream::unfold(Some(Box::pin(bytes)), move |bytes| {
        let cutoff = silence.cutoff();
        async move {
            let mut bytes = bytes?;
            match artisan_runtime::timeout(cutoff, bytes.next()).await {
                Ok(Some(Ok(chunk))) => Some((Ok(chunk), Some(bytes))),
                Ok(Some(Err(error))) => Some((Err(Transport::Read(error)), Some(bytes))),
                Ok(None) => None,
                Err(_elapsed) => Some((Err(Transport::Silent), None)),
            }
        }
    })
    .boxed_local()
}

enum Admitted {
    Reset,
    Event(Box<Envelope>, tokio::sync::OwnedSemaphorePermit),
}

pub fn admission_bytes(bytes: usize) -> Result<u32, SessionError> {
    if bytes > FRAME_LIMIT.get() {
        return Err(SessionError::FrameTooLarge {
            limit: FRAME_LIMIT.get(),
        });
    }
    Ok(u32::try_from(bytes.max(1))
        .expect("invariant: an admitted event fits the 4 MiB frame limit"))
}

async fn admit(
    envelope: Envelope,
    bytes: usize,
    cursor: &mut Cursor,
    budget: &Arc<tokio::sync::Semaphore>,
    retry: &Notify,
    observed: &mut watch::Receiver<Option<ThreadId>>,
) -> Result<Option<Admitted>, SessionError> {
    if matches!(envelope.event, Event::Reset) {
        return Ok(Some(Admitted::Reset));
    }
    if let Event::Hello { protocol, .. } = &envelope.event
        && *protocol != artisan_api::PROTOCOL_VERSION
    {
        cursor.since = None;
        return Err(SessionError::ProtocolChanged {
            protocol: *protocol,
        });
    }
    if let (Event::Setting { key, .. }, None) = (&envelope.event, envelope.seq) {
        cursor.since = None;
        return Err(SessionError::UnsequencedSetting { key: key.clone() });
    }
    let permits = admission_bytes(bytes).inspect_err(|_too_large| cursor.since = None)?;
    let permit = tokio::select! {
        permit = Arc::clone(budget).acquire_many_owned(permits) => {
            permit.expect("invariant: the event budget semaphore is never closed")
        }
        () = retry.notified() => return Ok(None),
        _ = observed.changed(), if cursor.scope() == Demand::Conversation => return Ok(None),
    };
    Ok(Some(Admitted::Event(Box::new(envelope), permit)))
}

async fn relay_session(
    client: &ForgeClient,
    cursor: &mut Cursor,
    updates: &impl UpdateSink,
    retry: &Notify,
    observed: &mut watch::Receiver<Option<ThreadId>>,
    budget: &Arc<tokio::sync::Semaphore>,
    deadlines: Deadlines,
) -> Result<End, SessionError> {
    let opening = cursor.start().await;
    let Some(head) = load_snapshot(client, cursor, updates).await? else {
        return Ok(End::Dropped);
    };
    let relay = client
        .relay()
        .expect("invariant: a relay session runs only for a Relay client");
    let observation = observed.borrow_and_update().clone();
    let path = cursor.events_path(head, observation.as_ref());
    let stream = relay
        .subscribe_reusing(&path, cursor.stream.take())
        .await
        .map_err(SessionError::Subscribe)?;
    drop(opening);
    if cursor.needs_fallback(stream.supports_views()) {
        return Ok(End::Reset);
    }
    let supports_push = stream.supports_push();
    cursor.stream = Some(stream);
    if !live(updates, supports_push).await {
        return Ok(End::Dropped);
    }
    cursor.live_since = Some(crate::core::runtime::TimerInstant::now());
    let silence = Silence::new(deadlines.unannounced_silence);
    loop {
        let next = tokio::select! {
            next = cursor.stream.as_mut().expect("invariant: a live session has an open stream").next_event(silence.cutoff()) => next,
            () = retry.notified() => {
                return Ok(End::Observation);
            },
            _ = observed.changed(), if cursor.scope() == Demand::Conversation => {
                return Ok(End::Observation);
            },
        };
        let Some(envelope) = next.map_err(SessionError::RelayEvent)? else {
            return Ok(End::Closed);
        };
        silence.learn(&envelope.event);
        let bytes = serde_json::to_vec(&envelope)
            .map_err(SessionError::Encode)?
            .len();
        let Some(admitted) = admit(envelope, bytes, cursor, budget, retry, observed).await? else {
            return Ok(End::Observation);
        };
        match admitted {
            Admitted::Reset => return Ok(End::Reset),
            Admitted::Event(envelope, permit) => {
                let seq = envelope.seq;
                cursor.note_revisions(&envelope.event);
                if !updates.deliver(Update::Event(envelope, permit)).await {
                    return Ok(End::Dropped);
                }
                if let Some(seq) = seq {
                    cursor.since = Some(seq);
                }
            }
        }
    }
}

fn decode_envelope(data: &str, since: &mut Option<Seq>) -> Result<Envelope, SessionError> {
    serde_json::from_str(data).map_err(|error| {
        *since = None;
        SessionError::InvalidEvent(error)
    })
}

#[cfg(test)]
#[path = "../../tests/core/connection/subscriptions.rs"]
mod subscriptions;
