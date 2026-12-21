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

#[derive(Debug)]
pub enum Update {
    State(Box<artisan_api::State>),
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

pub(super) fn follow(
    host: &HostId,
    client: ForgeClient,
    updates: MappedSender<Update, HostMessage>,
    retry: Arc<Notify>,
    observed: watch::Receiver<Option<ThreadId>>,
) -> AbortOnDropHandle<()> {
    let span = tracing::info_span!("host_events", %host);
    AbortOnDropHandle::new(runtime().spawn(tracing::Instrument::instrument(
        run(client, updates, retry, observed, Deadlines::FORGE),
        span,
    )))
}

pub async fn run(
    client: ForgeClient,
    updates: impl UpdateSink,
    retry: Arc<Notify>,
    mut observed: watch::Receiver<Option<ThreadId>>,
    deadlines: Deadlines,
) {
    let budget = Arc::new(tokio::sync::Semaphore::new(EVENT_BUDGET));
    let mut cursor = Cursor::default();
    let mut opening = Opening::Fresh;
    loop {
        if let Some(status) = opening.status()
            && !updates.deliver(Update::Status(status)).await
        {
            return;
        }
        cursor.live_since = None;
        let result = session(
            &client,
            &mut cursor,
            &updates,
            &retry,
            &mut observed,
            &budget,
            deadlines,
        )
        .await;
        if updates.receiver_gone() {
            return;
        }
        let (reason, fault, close) = match result {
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
            Ok(End::Closed) => (
                crate::core::Problem::new("Forge closed its event stream."),
                None,
                None,
            ),
            Err(error) => {
                let fault = if error.timed_out() {
                    Some(if client.accepts_connections().await {
                        ForgeFault::Unresponsive
                    } else {
                        ForgeFault::Unreachable
                    })
                } else {
                    error.fault()
                };
                (
                    crate::core::Problem::caused_by(
                        fault.map_or("Lost the connection to Forge.", ForgeFault::sentence),
                        &error,
                    ),
                    fault,
                    error.relay_close(),
                )
            }
        };
        let failures_before = if cursor
            .live_since
            .is_some_and(|live| live.elapsed() >= HEALTHY_STREAM)
        {
            0
        } else {
            opening.failures()
        };
        let attempt = NonZeroU32::MIN.saturating_add(failures_before);
        opening = Opening::Failed { attempt };
        if !updates
            .deliver(Update::Status(ConnectionStatus::Offline {
                attempt: attempt.get(),
                reason,
                fault,
            }))
            .await
        {
            return;
        }
        if let Some(wait) = redial_wait(attempt.get(), close) {
            tokio::select! {
                Ok(()) = artisan_runtime::sleep(wait) => {},
                () = retry.notified() => {},
                _ = observed.changed(), if Redial::after(close) == Redial::Backoff => {},
            }
        } else {
            tracing::warn!(
                close = close.as_ref().map(tracing::field::display),
                "the Relay turned this computer away for good; waiting to be asked before reconnecting"
            );
            retry.notified().await;
        }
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

#[derive(Debug, Default)]
struct Cursor {
    since: Option<Seq>,
    engines_revision: Option<u64>,
    browsers_revision: Option<u64>,
    live_since: Option<crate::core::runtime::TimerInstant>,
}

impl Cursor {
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
    let mut query = vec![
        ("summary", "true".to_owned()),
        ("deltas", "true".to_owned()),
    ];
    if let Some(thread) = observation {
        query.push(("thread", thread.to_string()));
    }
    if let Some(revision) = cursor.engines_revision {
        query.push(("engines_since", revision.to_string()));
    }
    if let Some(revision) = cursor.browsers_revision {
        query.push(("browsers_since", revision.to_string()));
    }
    artisan_runtime::timeout(deadlines.open, async {
        let response = client
            .raw()
            .get(client.events_url(head))
            .query(&query)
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

async fn session(
    client: &ForgeClient,
    cursor: &mut Cursor,
    updates: &impl UpdateSink,
    retry: &Notify,
    observed: &mut watch::Receiver<Option<ThreadId>>,
    budget: &Arc<tokio::sync::Semaphore>,
    deadlines: Deadlines,
) -> Result<End, SessionError> {
    let head = if let Some(head) = cursor.since {
        head
    } else {
        let state = client.state().await.map_err(SessionError::State)?;
        let head = state.head;
        let engines_revision = state.engines_revision;
        let browsers_revision = state.browsers_revision;
        if !updates.deliver(Update::State(Box::new(state))).await {
            return Ok(End::Dropped);
        }
        cursor.since = Some(head);
        cursor.engines_revision = engines_revision;
        cursor.browsers_revision = browsers_revision;
        head
    };
    if client.is_relay() {
        return relay_session(
            client, &head, cursor, updates, retry, observed, budget, deadlines,
        )
        .await;
    }
    let response = open_events(client, head, cursor, observed, deadlines).await?;
    if !updates
        .deliver(Update::Status(ConnectionStatus::Live))
        .await
    {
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
            _ = observed.changed() => return Ok(End::Observation),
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
            &mut cursor.since,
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
    since: &mut Option<Seq>,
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
        *since = None;
        return Err(SessionError::ProtocolChanged {
            protocol: *protocol,
        });
    }
    if let (Event::Setting { key, .. }, None) = (&envelope.event, envelope.seq) {
        *since = None;
        return Err(SessionError::UnsequencedSetting { key: key.clone() });
    }
    let permits = admission_bytes(bytes).inspect_err(|_too_large| *since = None)?;
    let permit = tokio::select! {
        permit = Arc::clone(budget).acquire_many_owned(permits) => {
            permit.expect("invariant: the event budget semaphore is never closed")
        }
        () = retry.notified() => return Ok(None),
        _ = observed.changed() => return Ok(None),
    };
    Ok(Some(Admitted::Event(Box::new(envelope), permit)))
}

#[expect(
    clippy::too_many_arguments,
    reason = "session, cursor, channels, and budget travel together; boxing them would churn the hot reconnect path"
)]
async fn relay_session(
    client: &ForgeClient,
    head: &Seq,
    cursor: &mut Cursor,
    updates: &impl UpdateSink,
    retry: &Notify,
    observed: &mut watch::Receiver<Option<ThreadId>>,
    budget: &Arc<tokio::sync::Semaphore>,
    deadlines: Deadlines,
) -> Result<End, SessionError> {
    let relay = Arc::clone(
        client
            .relay()
            .expect("invariant: a relay session runs only for a Relay client"),
    );
    let observation = observed.borrow_and_update().clone();
    let mut path = format!("/events?since={head}&summary=true&browsers=true&deltas=true");
    if let Some(thread) = observation {
        path.push_str("&thread=");
        path.push_str(&thread.to_string());
    }
    if let Some(revision) = cursor.engines_revision {
        path.push_str("&engines_since=");
        path.push_str(&revision.to_string());
    }
    if let Some(revision) = cursor.browsers_revision {
        path.push_str("&browsers_since=");
        path.push_str(&revision.to_string());
    }
    let mut stream = relay
        .subscribe(&path)
        .await
        .map_err(SessionError::Subscribe)?;
    if !updates
        .deliver(Update::Status(ConnectionStatus::Live))
        .await
    {
        return Ok(End::Dropped);
    }
    cursor.live_since = Some(crate::core::runtime::TimerInstant::now());
    let silence = Silence::new(deadlines.unannounced_silence);
    loop {
        let next = tokio::select! {
            next = stream.next_event(silence.cutoff()) => next,
            () = retry.notified() => {
                unsubscribe(&mut stream).await;
                return Ok(End::Observation);
            },
            _ = observed.changed() => {
                unsubscribe(&mut stream).await;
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
        let Some(admitted) =
            admit(envelope, bytes, &mut cursor.since, budget, retry, observed).await?
        else {
            unsubscribe(&mut stream).await;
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

async fn unsubscribe(stream: &mut artisan_account::relay_client::RelayEventStream) {
    if let Err(error) = stream.unsubscribe().await {
        tracing::debug!(
            error = %::diagnostics::chain(&error),
            "unsubscribe from Forge's events through the Relay"
        );
    }
}

fn decode_envelope(data: &str, since: &mut Option<Seq>) -> Result<Envelope, SessionError> {
    serde_json::from_str(data).map_err(|error| {
        *since = None;
        SessionError::InvalidEvent(error)
    })
}
