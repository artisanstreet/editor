use crate::routes::App;
use artisan_api::{DeviceId, Envelope, Event, LiveTarget, Seq, ThreadId};
use axum::body::{Body, Bytes};
use axum::extract::{Extension, Query, State};
use axum::http::{HeaderMap, HeaderValue, header};
use axum::response::sse::{Event as SseEvent, Sse};
use axum::response::{IntoResponse as _, Response};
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

struct Queued {
    seq: Option<Seq>,
    data: String,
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
        source: serde_json::Error,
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
    async fn send(&self, envelope: Envelope) -> Result<(), SinkError> {
        let encoded = |envelope: &Envelope| {
            serde_json::to_string(envelope).map_err(|source| SinkError::Encode {
                seq: envelope.seq,
                source,
            })
        };
        let data = encoded(&envelope)?;
        let oversized = (data.len() > QUEUE_BYTES).then_some(data.len());
        let data = if oversized.is_some() {
            encoded(&Envelope {
                seq: None,
                live_revision: 0,
                event: Event::Reset,
            })?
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
    Seed(#[from] forge_store::StreamSeedError),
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
            .then(|| Query::<Self>::try_from_uri(&uri).ok())
            .flatten()
            .map(|Query(since)| since)
    }
}

pub(crate) trait EnvelopeSink: Sync {
    fn send(&self, envelope: Envelope) -> impl Future<Output = Result<(), SinkError>> + Send;
}

impl EnvelopeSink for mpsc::Sender<Envelope> {
    async fn send(&self, envelope: Envelope) -> Result<(), SinkError> {
        if Self::send(self, envelope).await.is_err() {
            return Err(SinkError::Gone);
        }
        Ok(())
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
    sender: &impl EnvelopeSink,
) -> Result<(), ForwardError> {
    let narrow = scope.sidebar();
    let scope = narrow.as_ref().unwrap_or(scope);
    let since = scope.since;
    let store = app.hub.store();
    let mut changes = store.subscribe();
    send(sender, None, scope.hello(app))
        .await
        .map_err(sent("hello"))?;
    if scope.view == View::Activity {
        return activity(store, changes, sender).await;
    }
    let mut filter = if scope.deltas {
        StreamFilter::seed(store.stream_seed().await?, since)
    } else {
        StreamFilter::empty()
    };
    let mut last = since;
    let (mut completed_items, mut completed_runs) = (HashSet::new(), HashSet::new());
    if let Some(backlog) = store
        .changes_since_scoped(since, BACKLOG_LIMIT, scope.summary, scope.thread.clone())
        .await?
    {
        for envelope in backlog {
            record_completed(&envelope.event, &mut completed_items, &mut completed_runs);
            last = last.max(envelope.seq.unwrap_or(last));
            if let Some(envelope) = filter.apply(envelope, scope, false) {
                sender.send(envelope).await.map_err(sent("backlog"))?;
            }
        }
    } else {
        send(sender, None, Event::Reset)
            .await
            .map_err(sent("reset"))?;
        return Ok(());
    }
    let mut cursor = if scope.view == View::Sidebar {
        Cursor::after_snapshot(last, 0, &[])
    } else {
        let cursor =
            send_live_snapshot(app, scope, sender, last, &completed_items, &completed_runs).await?;
        send_engine_statuses(app, scope, sender)
            .await
            .map_err(sent("engine statuses"))?;
        cursor
    };
    let mut settled = if scope.settled {
        Some(subscribe_settled(app, sender).await?)
    } else {
        None
    };
    loop {
        match changes.recv().await {
            Ok(mut envelope) => {
                if !cursor.accept(&envelope) {
                    continue;
                }
                if scope.view == View::Workspace {
                    refresh_live_event(app, scope, &mut envelope.event);
                }
                let reset = matches!(envelope.event, Event::Reset);
                let recount = (settled.is_some()
                    && matches!(
                        envelope.event,
                        Event::Thread { .. } | Event::ThreadRemoved { .. }
                    ))
                .then_some(envelope.seq);
                if let Some(envelope) = filter.apply(envelope, scope, true) {
                    sender.send(envelope).await.map_err(sent("change"))?;
                }
                if reset {
                    return Ok(());
                }
                if let (Some(recount_seq), Some((_, current))) = (recount, settled.as_mut()) {
                    let count = app.settled.count_at_least(store, recount_seq).await?;
                    if *current != count {
                        *current = count;
                        send(sender, None, Event::SettledThreads { count })
                            .await
                            .map_err(sent("settled thread count"))?;
                    }
                }
            }
            Err(RecvError::Lagged(_)) => {
                send(sender, None, Event::Reset)
                    .await
                    .map_err(sent("reset"))?;
                return Ok(());
            }
            Err(RecvError::Closed) => return Ok(()),
        }
    }
}

async fn activity(
    store: &forge_store::Store,
    mut changes: forge_store::Subscription,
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
            received = changes.recv() => match received {
                Ok(envelope) => match envelope.event {
                    Event::EditorCall { .. } => sender.send(envelope).await.map_err(sent("editor call"))?,
                    Event::Reset => {
                        send(sender, None, Event::Reset).await.map_err(sent("reset"))?;
                        return Ok(());
                    }
                    Event::Thread { .. } | Event::ThreadRemoved { .. } | Event::Run { .. }
                    | Event::Project { .. } | Event::ItemState { .. } | Event::Item { .. } => {
                        recount.get_or_insert_with(|| tokio::time::Instant::now() + Duration::from_millis(250));
                    }
                    Event::Hello { .. } | Event::Activity { .. } | Event::RunUsage { .. }
                    | Event::Setting { .. } | Event::Live { .. } | Event::Suggestion { .. }
                    | Event::Engine { .. } | Event::EngineInstall { .. } | Event::EngineUsage { .. }
                    | Event::EngineDiscovery { .. } | Event::EngineSignIn { .. }
                    | Event::Browsers { .. } | Event::SettledThreads { .. } => {}
                },
                Err(RecvError::Lagged(_)) => recount = Some(tokio::time::Instant::now()),
                Err(RecvError::Closed) => return Ok(()),
            },
        }
    }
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
    let (live_revision, snapshot) = app.hub.distributed_live_snapshot().await?;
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
        if let Some(envelope) = scoped(
            Envelope {
                seq: None,
                live_revision: 0,
                event,
            },
            scope,
        ) {
            sender.send(envelope).await.map_err(sent("live snapshot"))?;
        }
    }
    Ok(cursor)
}

fn refresh_live_event(app: &App, scope: &Since, event: &mut Event) {
    match event {
        Event::Engine { status, revision } => {
            let rev = app.hub.engines().revision();
            let current = app.hub.engines().status(status.engine);
            *status = if scope.deltas {
                crate::routes::compact_engine_status(current, None, false)
            } else {
                current
            };
            *revision = scope.deltas.then_some(rev);
        }
        Event::EngineInstall {
            engine,
            install,
            revision,
        } => {
            let rev = app.hub.engines().revision();
            *install = app.hub.engines().install_state(*engine);
            *revision = scope.deltas.then_some(rev);
        }
        Event::EngineUsage {
            engine,
            usage,
            revision,
        } => {
            let engine = *engine;
            if scope.deltas {
                let rev = app.hub.engines().revision();
                *usage = app.hub.engines().usage_limits(engine);
                *revision = Some(rev);
            } else {
                *event = Event::Engine {
                    status: app.hub.engines().status(engine),
                    revision: None,
                };
            }
        }
        Event::EngineDiscovery {
            engine,
            discovery,
            revision,
        } => {
            let engine = *engine;
            if scope.deltas {
                let rev = app.hub.engines().revision();
                *discovery = app.hub.engines().discovery_state(engine);
                *revision = Some(rev);
            } else {
                *event = Event::Engine {
                    status: app.hub.engines().status(engine),
                    revision: None,
                };
            }
        }
        Event::EngineSignIn {
            engine,
            sign_in,
            revision,
        } => {
            let engine = *engine;
            if scope.deltas {
                let rev = app.hub.engines().revision();
                *sign_in = app.hub.engines().sign_in_state(engine);
                *revision = Some(rev);
            } else {
                *event = Event::Engine {
                    status: app.hub.engines().status(engine),
                    revision: None,
                };
            }
        }
        Event::Browsers { browsers, revision } => {
            let rev = app.browsers.revision();
            *browsers = app.browsers.browsers();
            *revision = scope.deltas.then_some(rev);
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
        | Event::Reset => {}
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

    fn apply(&mut self, envelope: Envelope, scope: &Since, is_live: bool) -> Option<Envelope> {
        let mut envelope = scoped(envelope, scope)?;
        if !scope.deltas {
            return Some(envelope);
        }
        match envelope.event {
            Event::Run { mut run } => {
                run.session_id = None;
                run.config = None;
                let meta = RunMeta::from(&run);
                let observed = !scope.summary || scope.thread.as_ref() == Some(&run.thread_id);
                if run.status().is_live() {
                    if let Some(previous) = self.runs.get_mut(&run.id)
                        && previous.meta == meta
                    {
                        if previous.usage == run.usage {
                            return None;
                        }
                        previous.usage = run.usage.clone();
                        if !observed {
                            return None;
                        }
                        envelope.event = Event::RunUsage {
                            id: run.id,
                            thread_id: run.thread_id,
                            usage: run.usage,
                        };
                        return Some(envelope);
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
                envelope.event = Event::Run { run };
                Some(envelope)
            }
            Event::ItemState {
                ref id,
                ref thread_id,
                status,
                holds_the_turn,
            } if scope.summary && scope.thread.as_ref() != Some(thread_id) => {
                let changed = self.apply_item_state(thread_id, id, status, holds_the_turn);
                if is_live && !changed {
                    return None;
                }
                Some(envelope)
            }
            Event::ThreadRemoved { ref thread_id } => {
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

fn scoped(mut envelope: Envelope, scope: &Since) -> Option<Envelope> {
    if scope.view == View::Sidebar
        && !matches!(
            envelope.event,
            Event::Project { .. }
                | Event::Thread { .. }
                | Event::ThreadRemoved { .. }
                | Event::Item { .. }
                | Event::ItemState { .. }
                | Event::Run { .. }
                | Event::EditorCall { .. }
                | Event::Reset
        )
    {
        return None;
    }
    if matches!(envelope.event, Event::Browsers { .. }) && !scope.browsers {
        return None;
    }
    if !scope.summary {
        return Some(envelope);
    }
    match &envelope.event {
        Event::Item { item } if scope.thread.as_ref() != Some(&item.thread_id) => {
            envelope.event = Event::ItemState {
                id: item.id.clone(),
                thread_id: item.thread_id.clone(),
                status: item.status,
                holds_the_turn: Some(item.holds_the_turn()),
            };
        }
        Event::Live { thread_id, .. } if scope.thread.as_ref() != Some(thread_id) => return None,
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
    Some(envelope)
}

async fn send(sender: &impl EnvelopeSink, seq: Option<Seq>, event: Event) -> Result<(), SinkError> {
    sender
        .send(Envelope {
            seq,
            live_revision: 0,
            event,
        })
        .await
}

#[cfg(test)]
#[path = "../tests/events/unit.rs"]
mod tests;
