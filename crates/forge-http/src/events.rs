use crate::routes::App;
use artisan_api::{DeviceId, Envelope, Event, LiveTarget, Seq, ThreadId};
use axum::extract::{Extension, Query, State};
use axum::response::sse::{Event as SseEvent, Sse};
use futures::Stream;
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::convert::Infallible;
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
    Snapshot(#[from] forge_runs::runtime::SnapshotError),
}

fn sent(step: &'static str) -> impl FnOnce(SinkError) -> ForwardError {
    move |source| ForwardError::Send { step, source }
}

#[derive(Deserialize)]
pub(crate) struct Since {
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
    deltas: bool,
    #[serde(rename = "engines_since")]
    engines_revision: Option<u64>,
    #[serde(rename = "browsers_since")]
    browsers_revision: Option<u64>,
}

impl Since {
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

pub(crate) async fn stream(
    State(app): State<App>,
    Query(scope): Query<Since>,
    Extension(client): Extension<crate::routes::Client>,
    Extension(device): Extension<DeviceId>,
) -> Sse<impl Stream<Item = Result<SseEvent, Infallible>>> {
    let (sender, receiver) = mpsc::channel(64);
    let sender = Queue {
        sender,
        bytes: Arc::new(Semaphore::new(QUEUE_BYTES)),
    };
    let stop = app.shutdown.child_token();
    let stream_stop = stop.clone();
    let heartbeat_stop = stop.clone();
    let heartbeat_store = app.hub.store().clone();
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
            let mut event = SseEvent::default();
            if let Some(seq) = queued.seq {
                event = event.id(seq.to_string());
            }
            let event = event.data(&queued.data);
            drop(queued);
            Some((Ok(event), (receiver, stop)))
        });
    let heartbeats = futures::stream::unfold(
        (heartbeat_store, heartbeat_stop, heartbeat_device),
        |(store, stop, device)| async move {
            loop {
                tokio::select! {
                    biased;
                    () = stop.cancelled() => return None,
                    () = tokio::time::sleep(HEARTBEAT) => {},
                }
                match tokio::time::timeout(HEARTBEAT_READ, store.reads_get_through()).await {
                    Ok(Ok(())) => {
                        return Some((Ok(SseEvent::default().comment("")), (store, stop, device)));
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
    Sse::new(futures::stream::select(events, heartbeats))
}

pub(crate) async fn forward(
    app: &App,
    scope: &Since,
    sender: &impl EnvelopeSink,
) -> Result<(), ForwardError> {
    let since = scope.since;
    let store = app.hub.store();
    let mut changes = store.subscribe();
    send(
        sender,
        None,
        Event::Hello {
            head: store.head(),
            protocol: artisan_api::PROTOCOL_VERSION,
            forge_version: app.forge_version.clone(),
            heartbeat_ms: Some(
                u64::try_from(HEARTBEAT.as_millis())
                    .expect("invariant: the heartbeat interval fits in u64 milliseconds"),
            ),
        },
    )
    .await
    .map_err(sent("hello"))?;
    let mut last = since;
    let (mut completed_items, mut completed_runs) = (HashSet::new(), HashSet::new());
    if let Some(backlog) = store
        .changes_since_scoped(since, BACKLOG_LIMIT, scope.summary, scope.thread.clone())
        .await?
    {
        for envelope in backlog {
            match &envelope.event {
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
                | Event::EditorCall { .. }
                | Event::Reset => {}
            }
            last = last.max(envelope.seq.unwrap_or(last));
            if let Some(envelope) = scoped(envelope, scope) {
                sender.send(envelope).await.map_err(sent("backlog"))?;
            }
        }
    } else {
        send(sender, None, Event::Reset)
            .await
            .map_err(sent("reset"))?;
        return Ok(());
    }
    let mut cursor =
        send_live_snapshot(app, scope, sender, last, &completed_items, &completed_runs).await?;
    send_engine_statuses(app, scope, sender)
        .await
        .map_err(sent("engine statuses"))?;
    loop {
        let change = changes.recv().await;
        match change {
            Ok(mut envelope) => {
                if !cursor.accept(&envelope) {
                    continue;
                }
                refresh_live_event(app, scope, &mut envelope.event);
                let reset = matches!(envelope.event, Event::Reset);
                if let Some(envelope) = scoped(envelope, scope) {
                    sender.send(envelope).await.map_err(sent("change"))?;
                }
                if reset {
                    return Ok(());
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
        | Event::ItemState { .. }
        | Event::Setting { .. }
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
                | Event::ItemState { .. }
                | Event::Setting { .. }
                | Event::Suggestion { .. }
                | Event::Engine { .. }
                | Event::EngineInstall { .. }
                | Event::EngineUsage { .. }
                | Event::EngineDiscovery { .. }
                | Event::EngineSignIn { .. }
                | Event::Browsers { .. }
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
            | Event::ItemState { .. }
            | Event::Setting { .. }
            | Event::Engine { .. }
            | Event::EngineInstall { .. }
            | Event::EngineUsage { .. }
            | Event::EngineDiscovery { .. }
            | Event::EngineSignIn { .. }
            | Event::Browsers { .. }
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

fn scoped(mut envelope: Envelope, scope: &Since) -> Option<Envelope> {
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
            };
        }
        Event::Live { thread_id, .. } if scope.thread.as_ref() != Some(thread_id) => return None,
        Event::Hello { .. }
        | Event::Project { .. }
        | Event::Thread { .. }
        | Event::ThreadRemoved { .. }
        | Event::Item { .. }
        | Event::Run { .. }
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
