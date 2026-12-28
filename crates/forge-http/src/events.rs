use crate::query::Query;
use crate::routes::App;
use artisan_api::{DeviceId, Envelope, Event, LiveTarget, Seq, ThreadId};
use axum::body::{Body, Bytes};
use axum::extract::{Extension, State};
use axum::http::{HeaderMap, HeaderValue, header};
use axum::response::sse::{Event as SseEvent, Sse};
use axum::response::{IntoResponse as _, Response};
use forge_runs::LivePreviews;
use forge_store::{Change, Follower, Published};
use futures::{Stream, StreamExt as _};
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::convert::Infallible;
use std::io::Write as _;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc};

const BACKLOG_LIMIT: usize = 20_000;

const QUEUE_BYTES: usize = 8 * 1024 * 1024;
const HEARTBEAT: Duration = Duration::from_secs(5);
const HEARTBEAT_READ: Duration = Duration::from_secs(8);

#[derive(Clone, Debug, serde::Serialize)]
#[serde(untagged)]
pub(crate) enum Outgoing {
    Shared(Arc<Published>),
    Own(Box<Envelope>),
}

impl From<Envelope> for Outgoing {
    fn from(envelope: Envelope) -> Self {
        Self::Own(Box::new(envelope))
    }
}

impl std::ops::Deref for Outgoing {
    type Target = Envelope;

    fn deref(&self) -> &Envelope {
        match self {
            Self::Shared(published) => published,
            Self::Own(envelope) => envelope,
        }
    }
}

impl Outgoing {
    fn with(&self, event: Event) -> Self {
        Self::from(Envelope {
            seq: self.seq,
            live_revision: self.live_revision,
            edits: None,
            event,
        })
    }

    pub(crate) fn reset() -> Self {
        Self::from(Envelope {
            seq: None,
            live_revision: 0,
            edits: None,
            event: Event::Reset,
        })
    }

    pub(crate) fn json(&self) -> Result<Arc<str>, SinkError> {
        match self {
            Self::Shared(published) => published.json(),
            Self::Own(envelope) => serde_json::to_string(envelope)
                .map(Arc::from)
                .map_err(Arc::new),
        }
        .map_err(|source| SinkError::Encode {
            seq: self.seq,
            source,
        })
    }
}

struct Queued {
    seq: Option<Seq>,
    data: Arc<str>,
    _bytes: OwnedSemaphorePermit,
}
struct Queue {
    sender: mpsc::Sender<Queued>,
    bytes: Arc<Semaphore>,
}
#[derive(Debug, thiserror::Error)]
pub(crate) enum SinkError {
    #[error("encode an event at seq {seq:?} for the stream")]
    Encode {
        seq: Option<Seq>,
        #[source]
        source: Arc<serde_json::Error>,
    },
    #[error("wait for room in the stream's byte budget")]
    Budget(#[source] tokio::sync::AcquireError),
    #[error("the stream's reader went away")]
    Gone,
    #[error(
        "an event of {bytes} bytes at seq {seq:?} exceeds the stream's byte budget; the client resets"
    )]
    Oversized { seq: Option<Seq>, bytes: usize },
}

impl EnvelopeSink for Queue {
    async fn send(&self, envelope: Outgoing) -> Result<(), SinkError> {
        let data = envelope.json()?;
        let oversized = (data.len() > QUEUE_BYTES).then_some(data.len());
        let data = if oversized.is_some() {
            Outgoing::reset().json()?
        } else {
            data
        };
        let budget = u32::try_from(data.len())
            .expect("invariant: a queued event fits the 8 MiB stream budget");
        let bytes = Arc::clone(&self.bytes)
            .acquire_many_owned(budget)
            .await
            .map_err(SinkError::Budget)?;
        let queued = Queued {
            seq: if oversized.is_some() {
                None
            } else {
                envelope.seq
            },
            data,
            _bytes: bytes,
        };
        if self.sender.send(queued).await.is_err() {
            return Err(SinkError::Gone);
        }
        match oversized {
            Some(bytes) => Err(SinkError::Oversized {
                seq: envelope.seq,
                bytes,
            }),
            None => Ok(()),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum ForwardError {
    #[error("send the event stream's {step}")]
    Send {
        step: &'static str,
        #[source]
        source: SinkError,
    },
    #[error(transparent)]
    Backlog(#[from] forge_store::ChangesSinceError),
    #[error(transparent)]
    CatchUp(#[from] forge_store::ChangesPageError),
    #[error(transparent)]
    Replay(#[from] forge_store::StreamReplayError),
    #[error(transparent)]
    Snapshot(#[from] forge_runs::runtime::SnapshotError),
    #[error(transparent)]
    SettledThreads(#[from] forge_store::SettledThreadsError),
    #[error(transparent)]
    Activity(#[from] forge_store::ActivityError),
}

fn sent(step: &'static str) -> impl FnOnce(SinkError) -> ForwardError {
    move |source| ForwardError::Send { step, source }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum View {
    Activity,
    Sidebar,
    #[default]
    Workspace,
}

#[derive(Clone, Deserialize)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each flag is an independent opt-in query parameter"
)]
pub(crate) struct Since {
    #[serde(default)]
    view: View,
    #[serde(default)]
    #[expect(
        clippy::struct_field_names,
        reason = "the field is the `since` query parameter"
    )]
    since: Seq,
    #[serde(default)]
    summary: bool,
    thread: Option<ThreadId>,
    #[serde(default)]
    browsers: bool,
    #[serde(default)]
    settled: bool,
    #[serde(default)]
    deltas: bool,
    #[serde(rename = "engines_since")]
    engines_revision: Option<u64>,
    #[serde(rename = "browsers_since")]
    browsers_revision: Option<u64>,
}

impl Since {
    fn sidebar(&self) -> Option<Self> {
        (self.view == View::Sidebar).then(|| Self {
            summary: true,
            thread: None,
            browsers: false,
            settled: false,
            deltas: true,
            ..self.clone()
        })
    }

    fn live_previews(&self) -> LivePreviews<'_> {
        if self.summary {
            self.thread
                .as_ref()
                .map_or(LivePreviews::None, LivePreviews::Conversation)
        } else {
            LivePreviews::All
        }
    }

    fn sends(&self, event: &Event) -> bool {
        let in_view = match self.view {
            View::Activity => activity_effect(event) != ActivityEffect::Nothing,
            View::Sidebar => matches!(
                event,
                Event::Project { .. }
                    | Event::Thread { .. }
                    | Event::ThreadRemoved { .. }
                    | Event::Item { .. }
                    | Event::ItemState { .. }
                    | Event::Run { .. }
                    | Event::EditorCall { .. }
                    | Event::Reset
            ),
            View::Workspace => true,
        };
        in_view
            && match event {
                Event::Browsers { .. } => self.browsers,
                Event::Live {
                    thread_id, target, ..
                } => self.live_previews().includes(thread_id, target),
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
                | Event::Activity { .. }
                | Event::SettledThreads { .. }
                | Event::EditorCall { .. }
                | Event::Reset => true,
            }
    }

    fn hello(&self, app: &App) -> Event {
        Event::Hello {
            head: app.hub.store().head(),
            protocol: artisan_api::PROTOCOL_VERSION,
            forge_version: app.forge_version.clone(),
            heartbeat_ms: Some(
                u64::try_from(self.heartbeat().as_millis())
                    .expect("invariant: the heartbeat interval fits in u64 milliseconds"),
            ),
        }
    }

    pub(crate) const fn heartbeat(&self) -> Duration {
        match self.view {
            View::Activity => Duration::from_secs(90),
            View::Sidebar => Duration::from_secs(30),
            View::Workspace => HEARTBEAT,
        }
    }

    pub(crate) fn from_events_path(path: &str) -> Option<Self> {
        let uri: axum::http::Uri = path.parse().ok()?;
        (uri.path() == "/events")
            .then(|| axum::extract::Query::<Self>::try_from_uri(&uri).ok())
            .flatten()
            .map(|axum::extract::Query(since)| since)
    }
}

pub(crate) trait EnvelopeSink: Sync {
    fn send(&self, envelope: Outgoing) -> impl Future<Output = Result<(), SinkError>> + Send;
}

struct Paced<'a, S> {
    changes: &'a Follower,
    reader: &'a S,
}

impl<S: EnvelopeSink> EnvelopeSink for Paced<'_, S> {
    async fn send(&self, envelope: Outgoing) -> Result<(), SinkError> {
        self.changes.while_blocked(self.reader.send(envelope)).await
    }
}

#[derive(Clone, Copy)]
struct SettledSnapshot {
    seq: Seq,
    count: u32,
}

#[derive(Default)]
struct SettledState {
    subscribers: usize,
    cached: Option<SettledSnapshot>,
    in_flight: bool,
}

pub(crate) struct SettledThreads {
    state: std::sync::Mutex<SettledState>,
    changed: tokio::sync::watch::Sender<u64>,
    #[cfg(test)]
    refreshes: std::sync::atomic::AtomicUsize,
}

impl Default for SettledThreads {
    fn default() -> Self {
        let (changed, _) = tokio::sync::watch::channel(0);
        Self {
            state: std::sync::Mutex::new(SettledState::default()),
            changed,
            #[cfg(test)]
            refreshes: std::sync::atomic::AtomicUsize::new(0),
        }
    }
}

pub(crate) struct SettledSubscription<'a> {
    publisher: &'a SettledThreads,
}

impl Drop for SettledSubscription<'_> {
    fn drop(&mut self) {
        let mut state = self
            .publisher
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.subscribers = state.subscribers.saturating_sub(1);
        if state.subscribers == 0 {
            state.cached = None;
        }
    }
}

struct InFlightGuard<'a> {
    publisher: &'a SettledThreads,
    armed: bool,
}

impl Drop for InFlightGuard<'_> {
    fn drop(&mut self) {
        if self.armed {
            let mut state = self
                .publisher
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state.in_flight = false;
            self.publisher.changed.send_modify(|version| {
                *version = version.wrapping_add(1);
            });
            drop(state);
        }
    }
}

impl SettledThreads {
    pub(crate) fn subscribe(&self) -> SettledSubscription<'_> {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.subscribers += 1;
        drop(state);
        SettledSubscription { publisher: self }
    }

    #[cfg(test)]
    pub(crate) fn refreshes(&self) -> usize {
        self.refreshes.load(std::sync::atomic::Ordering::Acquire)
    }

    pub(crate) async fn count_at_least(
        &self,
        store: &forge_store::Store,
        min_seq: Option<Seq>,
    ) -> Result<u32, forge_store::SettledThreadsError> {
        loop {
            let wait = {
                let mut state = self
                    .state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if let (Some(target), Some(cached)) = (min_seq, state.cached)
                    && cached.seq >= target
                {
                    return Ok(cached.count);
                }
                if state.in_flight {
                    Some(self.changed.subscribe())
                } else {
                    state.in_flight = true;
                    None
                }
            };
            if let Some(mut rx) = wait {
                drop(rx.changed().await);
                continue;
            }
            let mut guard = InFlightGuard {
                publisher: self,
                armed: true,
            };
            let before_seq = store.head();
            let snapshot_seq = min_seq.map_or(before_seq, |target| before_seq.max(target));
            #[cfg(test)]
            self.refreshes
                .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
            let result = store.settled_threads().await;
            {
                let mut state = self
                    .state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                guard.armed = false;
                state.in_flight = false;
                if let Ok(count) = result
                    && state.subscribers > 0
                {
                    state.cached = Some(SettledSnapshot {
                        seq: snapshot_seq,
                        count,
                    });
                }
                self.changed.send_modify(|version| {
                    *version = version.wrapping_add(1);
                });
            }
            return result;
        }
    }
}

enum StreamFrame {
    Event(Queued),
    Heartbeat,
}

pub(crate) async fn stream(
    State(app): State<App>,
    Query(scope): Query<Since>,
    headers: HeaderMap,
    Extension(client): Extension<crate::routes::Client>,
    Extension(device): Extension<DeviceId>,
) -> Response {
    let (sender, receiver) = mpsc::channel(64);
    let sender = Queue {
        sender,
        bytes: Arc::new(Semaphore::new(QUEUE_BYTES)),
    };
    let stop = app.shutdown.child_token();
    let stream_stop = stop.clone();
    let heartbeat_stop = stop.clone();
    let heartbeat_store = app.hub.store().clone();
    let interval = scope.heartbeat();
    let heartbeat_device = device.clone();
    let tasks = app.tasks.clone();
    tasks.spawn(async move {
        let store = app.hub.store();
        let revocations = store.subscribe_revocations();
        let changes = store.subscribe_device_changes();
        if !still_authorized(store, &client.certificate).await {
            stop.cancel();
            return;
        }
        tokio::select! {
            biased;
            () = stop.cancelled() => {},
            () = watch_authorization(store, &device, &client.certificate, revocations, changes) => { stop.cancel(); },
            () = sender.sender.closed() => {},
            result = async {
                if let Err(error) = store.touch_device(&device).await {
                    tracing::warn!(%device, error = diagnostics::chain(&error), "recording when the device was last seen");
                }
                forward(&app, &scope, &sender).await
            } => {
                if let Err(error) = result {
                    tracing::debug!(%device, error = diagnostics::chain(&error), "event stream ended");
                }
            },
        }
    });
    let events =
        futures::stream::unfold((receiver, stream_stop), |(mut receiver, stop)| async move {
            let queued = tokio::select! {
                biased;
                () = stop.cancelled() => return None,
                queued = receiver.recv() => queued,
            };
            let Some(queued) = queued else {
                stop.cancel();
                return None;
            };
            Some((StreamFrame::Event(queued), (receiver, stop)))
        });
    let heartbeats = futures::stream::unfold(
        (heartbeat_store, heartbeat_stop, heartbeat_device),
        move |(store, stop, device)| async move {
            loop {
                tokio::select! {
                    biased;
                    () = stop.cancelled() => return None,
                    () = tokio::time::sleep(interval) => {},
                }
                match tokio::time::timeout(HEARTBEAT_READ, store.reads_get_through()).await {
                    Ok(Ok(())) => {
                        return Some((StreamFrame::Heartbeat, (store, stop, device)));
                    }
                    Ok(Err(error)) => tracing::warn!(
                        %device,
                        error = diagnostics::chain(&error),
                        "holding the event stream's heartbeat: the store refused a read"
                    ),
                    Err(_elapsed) => tracing::warn!(
                        %device,
                        within = ?HEARTBEAT_READ,
                        "holding the event stream's heartbeat: the store didn't answer a read in time"
                    ),
                }
            }
        },
    );
    let frames = futures::stream::select(events, heartbeats);
    let mut response = if wants_zstd(&headers) {
        zstd_sse_response(frames)
    } else {
        plain_sse_response(frames)
    };
    response
        .headers_mut()
        .insert("x-artisan-event-views", HeaderValue::from_static("1"));
    response
        .headers_mut()
        .insert("x-artisan-push", HeaderValue::from_static("1"));
    response
}

fn plain_sse_response(frames: impl Stream<Item = StreamFrame> + Send + 'static) -> Response {
    let mut response = Sse::new(frames.map(|frame| {
        Ok::<SseEvent, Infallible>(match frame {
            StreamFrame::Event(queued) => {
                let mut event = SseEvent::default();
                if let Some(seq) = queued.seq {
                    event = event.id(seq.to_string());
                }
                let event = event.data(&queued.data);
                drop(queued);
                event
            }
            StreamFrame::Heartbeat => SseEvent::default().comment(""),
        })
    }))
    .into_response();
    response
        .headers_mut()
        .insert(header::VARY, HeaderValue::from_static("accept-encoding"));
    response
}

fn wants_zstd(headers: &HeaderMap) -> bool {
    headers
        .get_all(header::ACCEPT_ENCODING)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|header| header.split(','))
        .any(accepts_zstd_entry)
}

fn accepts_zstd_entry(entry: &str) -> bool {
    let mut parts = entry.split(';');
    let Some(encoding) = parts.next() else {
        return false;
    };
    if !encoding.trim().eq_ignore_ascii_case("zstd") {
        return false;
    }
    for param in parts {
        if let Some((key, value)) = param.split_once('=')
            && key.trim().eq_ignore_ascii_case("q")
        {
            return value.trim().parse::<f32>().is_ok_and(|q| q > 0.0);
        }
    }
    true
}

fn zstd_sse_response(frames: impl Stream<Item = StreamFrame> + Send + 'static) -> Response {
    let encoder = zstd::stream::write::Encoder::new(Vec::new(), 3)
        .expect("invariant: zstd level 3 encoder always initializes");
    let compressed = futures::stream::unfold(
        (Box::pin(frames), Some(encoder)),
        |(mut frames, encoder)| async move {
            let mut encoder = encoder?;
            let Some(frame) = frames.next().await else {
                let trailer = encoder
                    .finish()
                    .expect("invariant: finishing an in-memory zstd stream never fails");
                return (!trailer.is_empty()).then_some((
                    Ok::<Bytes, Infallible>(Bytes::from(trailer)),
                    (frames, None),
                ));
            };
            match frame {
                StreamFrame::Event(queued) => {
                    if let Some(seq) = queued.seq {
                        writeln!(encoder, "id: {seq}")
                            .expect("invariant: writing to an in-memory zstd stream never fails");
                    }
                    write!(encoder, "data: {}\n\n", queued.data)
                        .expect("invariant: writing to an in-memory zstd stream never fails");
                    drop(queued);
                }
                StreamFrame::Heartbeat => {
                    encoder
                        .write_all(b":\n\n")
                        .expect("invariant: writing to an in-memory zstd stream never fails");
                }
            }
            encoder
                .flush()
                .expect("invariant: flushing an in-memory zstd stream never fails");
            let chunk = std::mem::take(encoder.get_mut());
            Some((
                Ok::<Bytes, Infallible>(Bytes::from(chunk)),
                (frames, Some(encoder)),
            ))
        },
    );
    Response::builder()
        .header(header::CONTENT_TYPE, "text/event-stream")
        .header(header::CACHE_CONTROL, "no-cache")
        .header(header::CONTENT_ENCODING, "zstd")
        .header(header::VARY, "accept-encoding")
        .body(Body::from_stream(compressed))
        .expect("invariant: zstd SSE response headers are always valid")
}

pub(crate) async fn forward(
    app: &App,
    scope: &Since,
    reader: &impl EnvelopeSink,
) -> Result<(), ForwardError> {
    let narrow = scope.sidebar();
    let scope = narrow.as_ref().unwrap_or(scope);
    let since = scope.since;
    let store = app.hub.store();
    let changes = store.follow({
        let scope = scope.clone();
        move |event| scope.sends(event)
    });
    let sender = &Paced {
        changes: &changes,
        reader,
    };
    send(sender, None, scope.hello(app))
        .await
        .map_err(sent("hello"))?;
    if scope.view == View::Activity {
        return activity(store, &changes, sender).await;
    }
    let (mut filter, backlog) = if scope.deltas {
        let (seed, backlog) = store
            .stream_replay(since, BACKLOG_LIMIT, scope.summary, scope.thread.clone())
            .await?;
        (StreamFilter::seed(seed, since), backlog)
    } else {
        let backlog = store
            .changes_since_scoped(since, BACKLOG_LIMIT, scope.summary, scope.thread.clone())
            .await?;
        (StreamFilter::empty(), backlog)
    };
    let mut last = since;
    let (mut completed_items, mut completed_runs) = (HashSet::new(), HashSet::new());
    if let Some(backlog) = backlog {
        for envelope in backlog {
            record_completed(&envelope.event, &mut completed_items, &mut completed_runs);
            last = last.max(envelope.seq.unwrap_or(last));
            if let Some(envelope) = filter.apply(envelope.into(), scope, false) {
                sender.send(envelope).await.map_err(sent("backlog"))?;
            }
        }
    } else {
        send(sender, None, Event::Reset)
            .await
            .map_err(sent("reset"))?;
        return Ok(());
    }
    let cursor = if scope.view == View::Sidebar {
        Cursor::after_snapshot(last, 0, &[])
    } else {
        let cursor =
            send_live_snapshot(app, scope, sender, last, &completed_items, &completed_runs).await?;
        send_engine_statuses(app, scope, sender)
            .await
            .map_err(sent("engine statuses"))?;
        cursor
    };
    let settled = if scope.settled {
        Some(subscribe_settled(app, sender).await?)
    } else {
        None
    };
    Forwarding {
        app,
        scope,
        sender,
        filter,
        cursor,
        settled,
    }
    .run(&changes)
    .await
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Flow {
    Open,
    Ended,
}

struct Forwarding<'a, S> {
    app: &'a App,
    scope: &'a Since,
    sender: &'a S,
    filter: StreamFilter,
    cursor: Cursor,
    settled: Option<(SettledSubscription<'a>, u32)>,
}

impl<S: EnvelopeSink> Forwarding<'_, S> {
    async fn run(mut self, changes: &Follower) -> Result<(), ForwardError> {
        loop {
            match changes.next().await {
                Ok(Change::Event(published)) => {
                    if self.deliver(Outgoing::Shared(published)).await? == Flow::Ended {
                        return Ok(());
                    }
                }
                Ok(Change::Missed { through }) => self.catch_up(through).await?,
                Err(RecvError::Lagged(_)) => {
                    self.sender
                        .send(Outgoing::reset())
                        .await
                        .map_err(sent("reset"))?;
                    return Ok(());
                }
                Err(RecvError::Closed) => return Ok(()),
            }
        }
    }

    async fn catch_up(&mut self, through: Seq) -> Result<(), ForwardError> {
        let mut after = self.cursor.last;
        while after < through {
            let page = self
                .app
                .hub
                .store()
                .changes_between_scoped(
                    after,
                    through,
                    self.scope.summary,
                    self.scope.thread.clone(),
                )
                .await?;
            for change in page.changes {
                self.deliver(change.into()).await?;
            }
            after = page.reached;
        }
        Ok(())
    }

    fn needs_settled_count(&self, envelope: &Envelope) -> bool {
        let Some((_, count)) = &self.settled else {
            return false;
        };
        if envelope.seq.is_some() {
            if let Event::Thread { thread } = &envelope.event {
                return thread.parent_thread_id.is_none()
                    && (*count > 0
                        || (!thread.archived
                            && thread.settled_seq > 0
                            && thread.settled_seq >= thread.activity_seq));
            }
            return *count > 0 && matches!(envelope.event, Event::ThreadRemoved { .. });
        }
        matches!(
            envelope.event,
            Event::Thread { .. } | Event::ThreadRemoved { .. }
        )
    }

    async fn deliver(&mut self, envelope: Outgoing) -> Result<Flow, ForwardError> {
        if !self.cursor.accept(&envelope) {
            return Ok(Flow::Open);
        }
        let envelope = if self.scope.view == View::Workspace
            && let Some(current) = refreshed_live_event(self.app, self.scope, &envelope.event)
        {
            envelope.with(current)
        } else {
            envelope
        };
        let flow = if matches!(envelope.event, Event::Reset) {
            Flow::Ended
        } else {
            Flow::Open
        };
        let recount = self.needs_settled_count(&envelope).then_some(envelope.seq);
        if let Some(envelope) = self.filter.apply(envelope, self.scope, true) {
            self.sender.send(envelope).await.map_err(sent("change"))?;
        }
        if let (Some(recount_seq), Some((_, current))) = (recount, self.settled.as_mut()) {
            let count = self
                .app
                .settled
                .count_at_least(self.app.hub.store(), recount_seq)
                .await?;
            if *current != count {
                *current = count;
                send(self.sender, None, Event::SettledThreads { count })
                    .await
                    .map_err(sent("settled thread count"))?;
            }
        }
        Ok(flow)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ActivityEffect {
    Forward,
    Recount,
    End,
    Nothing,
}

const fn activity_effect(event: &Event) -> ActivityEffect {
    match event {
        Event::EditorCall { .. } => ActivityEffect::Forward,
        Event::Reset => ActivityEffect::End,
        Event::Thread { thread } if thread.parent_thread_id.is_some() => ActivityEffect::Nothing,
        Event::Thread { .. }
        | Event::ThreadRemoved { .. }
        | Event::Run { .. }
        | Event::Project { .. }
        | Event::ItemState { .. }
        | Event::Item { .. } => ActivityEffect::Recount,
        Event::Hello { .. }
        | Event::Activity { .. }
        | Event::RunUsage { .. }
        | Event::Setting { .. }
        | Event::Live { .. }
        | Event::Suggestion { .. }
        | Event::Engine { .. }
        | Event::EngineInstall { .. }
        | Event::EngineUsage { .. }
        | Event::EngineDiscovery { .. }
        | Event::EngineSignIn { .. }
        | Event::Browsers { .. }
        | Event::SettledThreads { .. } => ActivityEffect::Nothing,
    }
}

async fn activity(
    store: &forge_store::Store,
    changes: &Follower,
    sender: &impl EnvelopeSink,
) -> Result<(), ForwardError> {
    let mut current = store.activity().await?;
    send(sender, None, Event::Activity { activity: current })
        .await
        .map_err(sent("activity"))?;
    let mut recount = None;
    loop {
        tokio::select! {
            () = async {
                if let Some(at) = recount {
                    tokio::time::sleep_until(at).await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => {
                recount = None;
                let activity = store.activity().await?;
                if current != activity {
                    send(sender, None, Event::Activity { activity }).await.map_err(sent("activity"))?;
                    current = activity;
                }
            }
            received = changes.next() => match received {
                Ok(Change::Event(published)) => match activity_effect(&published.event) {
                    ActivityEffect::Forward => sender
                        .send(Outgoing::Shared(published))
                        .await
                        .map_err(sent("editor call"))?,
                    ActivityEffect::End => {
                        sender.send(Outgoing::Shared(published)).await.map_err(sent("reset"))?;
                        return Ok(());
                    }
                    ActivityEffect::Recount => {
                        recount.get_or_insert_with(activity_recount);
                    }
                    ActivityEffect::Nothing => {}
                },
                Ok(Change::Missed { .. }) => {
                    recount.get_or_insert_with(activity_recount);
                }
                Err(RecvError::Lagged(_)) => recount = Some(tokio::time::Instant::now()),
                Err(RecvError::Closed) => return Ok(()),
            },
        }
    }
}

fn activity_recount() -> tokio::time::Instant {
    tokio::time::Instant::now() + Duration::from_millis(250)
}

async fn subscribe_settled<'a>(
    app: &'a App,
    sender: &impl EnvelopeSink,
) -> Result<(SettledSubscription<'a>, u32), ForwardError> {
    let subscription = app.settled.subscribe();
    let store = app.hub.store();
    let count = app
        .settled
        .count_at_least(store, Some(store.head()))
        .await?;
    send(sender, None, Event::SettledThreads { count })
        .await
        .map_err(sent("settled thread count"))?;
    Ok((subscription, count))
}

fn record_completed(
    event: &Event,
    completed_items: &mut HashSet<artisan_api::ItemId>,
    completed_runs: &mut HashSet<artisan_api::RunId>,
) {
    match event {
        Event::Item { item } if item.status.is_terminal() => {
            completed_items.insert(item.id.clone());
        }
        Event::Run { run } if !run.status().is_live() => {
            completed_runs.insert(run.id.clone());
        }
        Event::Hello { .. }
        | Event::Project { .. }
        | Event::Thread { .. }
        | Event::ThreadRemoved { .. }
        | Event::Item { .. }
        | Event::Run { .. }
        | Event::RunUsage { .. }
        | Event::ItemState { .. }
        | Event::Setting { .. }
        | Event::Live { .. }
        | Event::Suggestion { .. }
        | Event::Engine { .. }
        | Event::EngineInstall { .. }
        | Event::EngineUsage { .. }
        | Event::EngineDiscovery { .. }
        | Event::EngineSignIn { .. }
        | Event::Browsers { .. }
        | Event::Activity { .. }
        | Event::SettledThreads { .. }
        | Event::EditorCall { .. }
        | Event::Reset => {}
    }
}

async fn send_live_snapshot(
    app: &App,
    scope: &Since,
    sender: &impl EnvelopeSink,
    last: Seq,
    completed_items: &HashSet<artisan_api::ItemId>,
    completed_runs: &HashSet<artisan_api::RunId>,
) -> Result<Cursor, ForwardError> {
    let (live_revision, snapshot) = app
        .hub
        .distributed_live_snapshot_for(scope.live_previews())
        .await?;
    let cursor = Cursor::after_snapshot(last, live_revision, &snapshot);
    for event in snapshot {
        if let Event::Live { target, .. } = &event {
            let completed = match target {
                LiveTarget::Text { item_id }
                | LiveTarget::Shell { item_id }
                | LiveTarget::Progress { item_id } => completed_items.contains(item_id),
                LiveTarget::Reasoning { run_id } | LiveTarget::Status { run_id } => {
                    completed_runs.contains(run_id)
                }
            };
            if completed {
                continue;
            }
        }
        let live = Outgoing::from(Envelope {
            seq: None,
            live_revision: 0,
            edits: None,
            event,
        });
        if let Some(envelope) = scoped(live, scope) {
            sender.send(envelope).await.map_err(sent("live snapshot"))?;
        }
    }
    Ok(cursor)
}

fn refreshed_live_event(app: &App, scope: &Since, event: &Event) -> Option<Event> {
    let engines = app.hub.engines();
    let whole_status = |engine| Event::Engine {
        status: engines.status(engine),
        revision: None,
    };
    match event {
        Event::Engine { status, .. } => {
            let revision = engines.revision();
            let current = engines.status(status.engine);
            Some(Event::Engine {
                status: if scope.deltas {
                    crate::routes::compact_engine_status(current, None, false)
                } else {
                    current
                },
                revision: scope.deltas.then_some(revision),
            })
        }
        Event::EngineInstall { engine, .. } => {
            let revision = engines.revision();
            Some(Event::EngineInstall {
                engine: *engine,
                install: engines.install_state(*engine),
                revision: scope.deltas.then_some(revision),
            })
        }
        Event::EngineUsage { engine, .. } => Some(if scope.deltas {
            let revision = engines.revision();
            Event::EngineUsage {
                engine: *engine,
                usage: engines.usage_limits(*engine),
                revision: Some(revision),
            }
        } else {
            whole_status(*engine)
        }),
        Event::EngineDiscovery { engine, .. } => Some(if scope.deltas {
            let revision = engines.revision();
            Event::EngineDiscovery {
                engine: *engine,
                discovery: engines.discovery_state(*engine),
                revision: Some(revision),
            }
        } else {
            whole_status(*engine)
        }),
        Event::EngineSignIn { engine, .. } => Some(if scope.deltas {
            let revision = engines.revision();
            Event::EngineSignIn {
                engine: *engine,
                sign_in: engines.sign_in_state(*engine),
                revision: Some(revision),
            }
        } else {
            whole_status(*engine)
        }),
        Event::Browsers { .. } => {
            let revision = app.browsers.revision();
            Some(Event::Browsers {
                browsers: app.browsers.browsers(),
                revision: scope.deltas.then_some(revision),
            })
        }
        Event::Hello { .. }
        | Event::Project { .. }
        | Event::Thread { .. }
        | Event::ThreadRemoved { .. }
        | Event::Item { .. }
        | Event::Run { .. }
        | Event::RunUsage { .. }
        | Event::ItemState { .. }
        | Event::Setting { .. }
        | Event::Activity { .. }
        | Event::SettledThreads { .. }
        | Event::Live { .. }
        | Event::Suggestion { .. }
        | Event::EditorCall { .. }
        | Event::Reset => None,
    }
}

async fn send_engine_statuses(
    app: &App,
    scope: &Since,
    sender: &impl EnvelopeSink,
) -> Result<(), SinkError> {
    let engines_rev = app.hub.engines().revision();
    if scope.engines_revision != Some(engines_rev) {
        let revision = scope.deltas.then_some(engines_rev);
        for engine in artisan_api::EngineId::ALL {
            let status = app.hub.engines().status(engine);
            let status = if scope.deltas {
                crate::routes::compact_engine_status(status, None, false)
            } else {
                status
            };
            send(sender, None, Event::Engine { status, revision }).await?;
        }
    }
    if !scope.browsers {
        return Ok(());
    }
    let browsers_rev = app.browsers.revision();
    if scope.browsers_revision == Some(browsers_rev) {
        return Ok(());
    }
    send(
        sender,
        None,
        Event::Browsers {
            browsers: app.browsers.browsers(),
            revision: scope.deltas.then_some(browsers_rev),
        },
    )
    .await
}

pub(crate) struct Cursor {
    last: Seq,
    live_revision: u64,
    covered: HashMap<(ThreadId, LiveTarget), u64>,
}

impl Cursor {
    pub(crate) fn after_snapshot(last: Seq, live_revision: u64, snapshot: &[Event]) -> Self {
        let covered = snapshot
            .iter()
            .filter_map(|event| match event {
                Event::Live {
                    thread_id,
                    target,
                    coverage,
                    ..
                } => Some(((thread_id.clone(), target.clone()), coverage.total)),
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
                | Event::EditorCall { .. }
                | Event::Reset => None,
            })
            .collect();
        Self {
            last,
            live_revision,
            covered,
        }
    }

    pub(crate) fn accept(&mut self, envelope: &Envelope) -> bool {
        if let Some(seq) = envelope.seq {
            if seq <= self.last {
                return false;
            }
            self.last = seq;
            return true;
        }
        let published_after_snapshot = envelope.live_revision > self.live_revision;
        match &envelope.event {
            Event::Live {
                thread_id,
                target,
                append,
                coverage,
                ..
            } => {
                if !published_after_snapshot {
                    return false;
                }
                let key = (thread_id.clone(), target.clone());
                match self.covered.get(&key) {
                    Some(&total) if *append && coverage.total <= total => false,
                    Some(_) => {
                        self.covered.remove(&key);
                        true
                    }
                    None => true,
                }
            }
            Event::Suggestion { .. } => published_after_snapshot,
            Event::Hello { .. }
            | Event::Project { .. }
            | Event::Thread { .. }
            | Event::ThreadRemoved { .. }
            | Event::Item { .. }
            | Event::Run { .. }
            | Event::RunUsage { .. }
            | Event::ItemState { .. }
            | Event::Setting { .. }
            | Event::Engine { .. }
            | Event::EngineInstall { .. }
            | Event::EngineUsage { .. }
            | Event::EngineDiscovery { .. }
            | Event::EngineSignIn { .. }
            | Event::Browsers { .. }
            | Event::Activity { .. }
            | Event::SettledThreads { .. }
            | Event::EditorCall { .. }
            | Event::Reset => true,
        }
    }
}

async fn watch_authorization(
    store: &forge_store::Store,
    device: &DeviceId,
    certificate: &forge_store::DeviceCertificate,
    mut revocations: tokio::sync::broadcast::Receiver<DeviceId>,
    mut changes: tokio::sync::watch::Receiver<()>,
) {
    loop {
        tokio::select! {
            revoked = revocations.recv() => match revoked {
                Ok(revoked) if &revoked == device => return,
                Ok(_) => {}
                Err(RecvError::Closed) => return,
                Err(RecvError::Lagged(_)) => {
                    if !still_authorized(store, certificate).await {
                        return;
                    }
                }
            },
            notified = changes.changed() => {
                if notified.is_err() || !still_authorized(store, certificate).await {
                    return;
                }
            }
        }
    }
}

async fn still_authorized(
    store: &forge_store::Store,
    certificate: &forge_store::DeviceCertificate,
) -> bool {
    match store.is_authorized(certificate).await {
        Ok(device) => device.is_some(),
        Err(error) => {
            tracing::warn!(
                error = diagnostics::chain(&error),
                "rechecking an event stream's device"
            );
            false
        }
    }
}

#[derive(PartialEq, Eq)]
struct RunMeta {
    thread_id: ThreadId,
    engine: artisan_api::EngineId,
    model: Option<String>,
    input_cutoff: Seq,
    state: artisan_api::RunState,
    continuation: Option<artisan_api::Continuation>,
}

impl From<&artisan_api::Run> for RunMeta {
    fn from(run: &artisan_api::Run) -> Self {
        Self {
            thread_id: run.thread_id.clone(),
            engine: run.engine,
            model: run.model.clone(),
            input_cutoff: run.input_cutoff,
            state: run.state.clone(),
            continuation: run.continuation,
        }
    }
}

struct TrackedRun {
    meta: RunMeta,
    usage: artisan_api::Usage,
}

struct StreamFilter {
    runs: HashMap<artisan_api::RunId, TrackedRun>,
    waiting: HashMap<ThreadId, HashSet<artisan_api::ItemId>>,
    turn_holders: HashMap<ThreadId, HashSet<artisan_api::ItemId>>,
}

impl StreamFilter {
    fn empty() -> Self {
        Self {
            runs: HashMap::new(),
            waiting: HashMap::new(),
            turn_holders: HashMap::new(),
        }
    }

    fn seed(seed: forge_store::StreamSeed, since: Seq) -> Self {
        let mut runs = HashMap::new();
        if since > 0 {
            for run in seed.active_runs {
                if run.seq <= since && run.status().is_live() {
                    runs.insert(
                        run.id.clone(),
                        TrackedRun {
                            meta: RunMeta::from(&run),
                            usage: run.usage,
                        },
                    );
                }
            }
        }
        let mut waiting: HashMap<ThreadId, HashSet<artisan_api::ItemId>> = HashMap::new();
        for item in seed.waiting {
            waiting.entry(item.thread_id).or_default().insert(item.id);
        }
        let mut turn_holders: HashMap<ThreadId, HashSet<artisan_api::ItemId>> = HashMap::new();
        for item in seed.turn_holders {
            turn_holders
                .entry(item.thread_id)
                .or_default()
                .insert(item.id);
        }
        Self {
            runs,
            waiting,
            turn_holders,
        }
    }

    fn apply(&mut self, envelope: Outgoing, scope: &Since, is_live: bool) -> Option<Outgoing> {
        let envelope = scoped(envelope, scope)?;
        if !scope.deltas {
            return Some(envelope);
        }
        match &envelope.event {
            Event::Run { run } => {
                let meta = RunMeta::from(run);
                let observed = !scope.summary || scope.thread.as_ref() == Some(&run.thread_id);
                if run.status().is_live() {
                    if let Some(previous) = self.runs.get_mut(&run.id)
                        && previous.meta == meta
                    {
                        if previous.usage == run.usage {
                            return None;
                        }
                        previous.usage = run.usage.clone();
                        return observed.then(|| {
                            envelope.with(Event::RunUsage {
                                id: run.id.clone(),
                                thread_id: run.thread_id.clone(),
                                usage: run.usage.clone(),
                            })
                        });
                    }
                    self.runs.insert(
                        run.id.clone(),
                        TrackedRun {
                            meta,
                            usage: run.usage.clone(),
                        },
                    );
                } else {
                    self.runs.remove(&run.id);
                    self.turn_holders.remove(&run.thread_id);
                }
                Some(envelope.with(Event::Run {
                    run: artisan_api::Run {
                        session_id: None,
                        config: None,
                        ..run.clone()
                    },
                }))
            }
            Event::ItemState {
                id,
                thread_id,
                status,
                holds_the_turn,
            } if scope.summary && scope.thread.as_ref() != Some(thread_id) => {
                let changed = self.apply_item_state(thread_id, id, *status, *holds_the_turn);
                if is_live && !changed {
                    return None;
                }
                Some(envelope)
            }
            Event::ThreadRemoved { thread_id } => {
                self.waiting.remove(thread_id);
                self.turn_holders.remove(thread_id);
                Some(envelope)
            }
            Event::Hello { .. }
            | Event::Project { .. }
            | Event::Thread { .. }
            | Event::Item { .. }
            | Event::RunUsage { .. }
            | Event::ItemState { .. }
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
            | Event::Reset => Some(envelope),
        }
    }

    fn apply_item_state(
        &mut self,
        thread_id: &ThreadId,
        id: &artisan_api::ItemId,
        status: artisan_api::Status,
        holds_the_turn: Option<bool>,
    ) -> bool {
        let waiting_changed = if status == artisan_api::Status::AwaitingUser {
            self.waiting
                .entry(thread_id.clone())
                .or_default()
                .insert(id.clone())
        } else {
            let removed = self
                .waiting
                .get_mut(thread_id)
                .is_some_and(|items| items.remove(id));
            if self.waiting.get(thread_id).is_some_and(HashSet::is_empty) {
                self.waiting.remove(thread_id);
            }
            removed
        };
        let holder_changed = match (holds_the_turn, status) {
            (Some(true), _) => self
                .turn_holders
                .entry(thread_id.clone())
                .or_default()
                .insert(id.clone()),
            (None, artisan_api::Status::Running) => false,
            (Some(false) | None, _) => self
                .turn_holders
                .get_mut(thread_id)
                .is_some_and(|items| items.remove(id)),
        };
        if self
            .turn_holders
            .get(thread_id)
            .is_some_and(HashSet::is_empty)
        {
            self.turn_holders.remove(thread_id);
        }
        waiting_changed || holder_changed
    }
}

fn scoped(envelope: Outgoing, scope: &Since) -> Option<Outgoing> {
    if !scope.sends(&envelope.event) {
        return None;
    }
    Some(match &envelope.event {
        Event::Item { item } if scope.summary && scope.thread.as_ref() != Some(&item.thread_id) => {
            envelope.with(Event::ItemState {
                id: item.id.clone(),
                thread_id: item.thread_id.clone(),
                status: item.status,
                holds_the_turn: Some(item.holds_the_turn()),
            })
        }
        Event::Hello { .. }
        | Event::Project { .. }
        | Event::Thread { .. }
        | Event::ThreadRemoved { .. }
        | Event::Item { .. }
        | Event::Run { .. }
        | Event::RunUsage { .. }
        | Event::ItemState { .. }
        | Event::Setting { .. }
        | Event::Live { .. }
        | Event::Suggestion { .. }
        | Event::Engine { .. }
        | Event::EngineInstall { .. }
        | Event::EngineUsage { .. }
        | Event::EngineDiscovery { .. }
        | Event::EngineSignIn { .. }
        | Event::Browsers { .. }
        | Event::Activity { .. }
        | Event::SettledThreads { .. }
        | Event::EditorCall { .. }
        | Event::Reset => envelope,
    })
}

async fn send(sender: &impl EnvelopeSink, seq: Option<Seq>, event: Event) -> Result<(), SinkError> {
    let envelope = Envelope {
        seq,
        live_revision: 0,
        edits: None,
        event,
    };
    sender.send(envelope.into()).await
}

#[cfg(test)]
#[path = "../tests/events/unit.rs"]
mod tests;
