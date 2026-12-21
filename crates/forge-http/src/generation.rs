use crate::endpoints::DirectPort;
use artisan_api::Envelope;
use axum::{
    Json, Router,
    body::Body,
    extract::{DefaultBodyLimit, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use forge_runs::{
    Hub,
    runtime::{
        Command, Member, Overlap, PROTOCOL, Phase, Registry, RegistryFileError, Reply, ReplyFailure,
    },
};
use futures::StreamExt as _;
use std::{
    collections::{BTreeSet, HashSet},
    sync::Arc,
    time::Duration,
};
use tokio::{
    net::TcpListener,
    sync::{Notify, watch},
};
use tokio_util::{sync::CancellationToken, task::TaskTracker};

#[derive(Debug, thiserror::Error)]
pub enum PrepareGenerationError {
    #[error("listen for generation control on loopback")]
    Bind(#[source] std::io::Error),
    #[error("read the generation control address")]
    Address(#[source] std::io::Error),
    #[error("draw the generation control token")]
    Token(#[source] getrandom::Error),
    #[error("register the generation serving {address}")]
    Register {
        address: std::net::SocketAddr,
        #[source]
        source: RegistryFileError,
    },
}

pub(crate) async fn prepare(
    registry: &Registry,
    address: std::net::SocketAddr,
) -> Result<(forge_runs::runtime::Generation, TcpListener), PrepareGenerationError> {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(PrepareGenerationError::Bind)?;
    let mut secret = [0_u8; 32];
    getrandom::fill(&mut secret).map_err(PrepareGenerationError::Token)?;
    let control = listener
        .local_addr()
        .map_err(PrepareGenerationError::Address)?;
    let generation = registry
        .register(Member {
            id: String::new(),
            control: format!("http://{control}"),
            token: hex::encode(secret),
            address,
            pid: std::process::id(),
            protocol: PROTOCOL,
            schema: forge_store::Store::schema_version(),
        })
        .map_err(|source| PrepareGenerationError::Register { address, source })?;
    Ok((generation, listener))
}

#[derive(Clone)]
struct Service {
    direct_port: watch::Receiver<Option<DirectPort>>,
    hub: Hub,
    stop: CancellationToken,
}

fn authorized(service: &Service, headers: &HeaderMap) -> bool {
    service.hub.generation().is_some_and(|generation| {
        headers.get("authorization").is_some_and(|header| {
            header.as_bytes() == format!("Bearer {}", generation.member().token).as_bytes()
        })
    })
}

async fn control(
    State(service): State<Service>,
    headers: HeaderMap,
    Json(command): Json<Command>,
) -> Response {
    if !authorized(&service, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let result = match command {
        Command::Retire => {
            if service
                .hub
                .generation()
                .is_some_and(forge_runs::runtime::Generation::draining)
                && service.hub.local_active_count() == 0
            {
                let stop = service.stop.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    stop.cancel();
                });
                Ok(serde_json::Value::Bool(true))
            } else {
                Ok(serde_json::Value::Bool(false))
            }
        }
        Command::Stop => {
            if let Some(generation) = service.hub.generation() {
                generation.set_phase(Phase::Draining);
            }
            let stop = service.stop.clone();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(100)).await;
                stop.cancel();
            });
            Ok(serde_json::Value::Null)
        }
        Command::Health => service.hub.control(command).await.map(|mut reply| {
            reply["direct_port"] = serde_json::json!(*service.direct_port.borrow());
            reply
        }),
        command @ (Command::Activate
        | Command::Drain
        | Command::Accept { .. }
        | Command::Answer { .. }
        | Command::Cancel { .. }
        | Command::Continue { .. }
        | Command::Update { .. }
        | Command::ClearGoal { .. }
        | Command::EditorReply { .. }
        | Command::Snapshot) => service.hub.control(command).await,
    };
    Json(match result {
        Ok(value) => Reply::Ok(value),
        Err(error) => Reply::Error(ReplyFailure::Typed(error.remote())),
    })
    .into_response()
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(tag = "frame", rename_all = "snake_case")]
enum Frame {
    Live {
        envelope: Box<Envelope>,
    },
    Committed,
    Holds {
        threads: BTreeSet<artisan_api::ThreadId>,
    },
}

struct Following {
    live: forge_store::Subscription,
    durable: forge_store::Subscription,
    commits: u64,
    held: watch::Receiver<u64>,
    overlap: watch::Receiver<Overlap>,
    holds: Option<BTreeSet<artisan_api::ThreadId>>,
    hub: Hub,
}

impl Following {
    fn holds_changed(&mut self) -> Option<Frame> {
        let holds = self.hub.draining_holds();
        if holds == self.holds {
            return None;
        }
        self.holds.clone_from(&holds);
        holds.map(|threads| Frame::Holds { threads })
    }

    async fn next(&mut self) -> Option<Frame> {
        if let Some(frame) = self.holds_changed() {
            return Some(frame);
        }
        loop {
            tokio::select! {
                received = self.live.recv() => {
                    let envelope = match received {
                        Ok(envelope) => envelope,
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => Envelope {
                            seq: None,
                            live_revision: 0,
                            event: artisan_api::Event::Reset,
                        },
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => return None,
                    };
                    if matches!(envelope.event, artisan_api::Event::Browsers { .. }) {
                        continue;
                    }
                    return Some(Frame::Live {
                        envelope: Box::new(envelope),
                    });
                }
                received = self.durable.recv() => {
                    let durable = match received {
                        Ok(envelope) => envelope.seq.is_some(),
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => true,
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => return None,
                    };
                    let commits = self.hub.store().commits();
                    if durable && commits != self.commits {
                        self.commits = commits;
                        return Some(Frame::Committed);
                    }
                }
                changed = self.held.changed() => {
                    changed.ok()?;
                    if let Some(frame) = self.holds_changed() {
                        return Some(frame);
                    }
                }
                changed = self.overlap.changed() => {
                    changed.ok()?;
                    if let Some(frame) = self.holds_changed() {
                        return Some(frame);
                    }
                }
            }
        }
    }
}

async fn live(State(service): State<Service>, headers: HeaderMap) -> Response {
    let Some(generation) = service.hub.generation().cloned() else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if !authorized(&service, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let store = service.hub.store();
    let following = Following {
        live: store.subscribe_local_live(),
        durable: store.subscribe(),
        commits: store.commits(),
        held: service.hub.watch_held(),
        overlap: generation.watch(),
        holds: None,
        hub: service.hub.clone(),
    };
    let stream = futures::stream::unfold(following, |mut following| async move {
        let frame = following.next().await?;
        let bytes = serde_json::to_vec(&frame).map(|mut bytes| {
            bytes.push(b'\n');
            bytes
        });
        Some((bytes, following))
    });
    Body::from_stream(stream).into_response()
}

fn start_control(
    hub: &Hub,
    listener: TcpListener,
    direct_port: watch::Receiver<Option<DirectPort>>,
    stop: &CancellationToken,
    drain: &CancellationToken,
    tasks: &TaskTracker,
) {
    let service = Service {
        direct_port,
        hub: hub.clone(),
        stop: drain.clone(),
    };
    let app = Router::new()
        .route("/control", post(control))
        .route("/live", get(live))
        .layer(DefaultBodyLimit::max(forge_store::MAX_BLOB_BYTES + 1024))
        .with_state(service);
    let server_stop = stop.clone();
    tasks.spawn(async move {
        if let Err(error) = axum::serve(listener, app)
            .with_graceful_shutdown(server_stop.cancelled_owned())
            .await
        {
            tracing::error!(error = %error, "generation control stopped");
        }
    });
    tasks.spawn(synchronize(hub.clone(), stop.clone(), tasks.clone()));
}

#[derive(Default)]
struct Wake {
    committed: Notify,
    peers: Notify,
}

enum Cause {
    Committed,
    Peers,
}

async fn synchronize(hub: Hub, stop: CancellationToken, tasks: TaskTracker) {
    let Some(generation) = hub.generation().cloned() else {
        return;
    };
    let mut overlap = generation.watch();
    let mut local_commits = hub.store().watch_commits();
    let mut cursor = hub.store().head();
    let mut peers = HashSet::new();
    let wake = Arc::new(Wake::default());
    let mut last: Option<tokio::time::Instant> = None;
    loop {
        let overlapping = overlap.borrow_and_update().overlapping();
        let cause = tokio::select! {
            () = stop.cancelled() => break,
            changed = local_commits.changed() => if changed.is_err() { break } else { Cause::Committed },
            () = wake.committed.notified(), if overlapping => Cause::Committed,
            () = wake.peers.notified(), if overlapping => Cause::Peers,
            changed = overlap.changed() => if changed.is_err() { break } else { Cause::Peers },
        };
        if let Some(previous) = last {
            tokio::select! {
                () = stop.cancelled() => break,
                () = tokio::time::sleep_until(previous + SYNC_SOONEST) => {}
            }
        }
        last = Some(tokio::time::Instant::now());
        if let Err(error) = hub.store().synchronize(&mut cursor).await {
            tracing::warn!(
                generation = %generation.member().id,
                error = diagnostics::chain(&error),
                "synchronize generation store"
            );
        }
        if !overlapping && matches!(cause, Cause::Committed) {
            continue;
        }
        if matches!(cause, Cause::Peers) {
            follow(&hub, &generation, &mut peers, &wake, &stop, &tasks).await;
        }
        hub.runtime_changed();
    }
}

async fn follow(
    hub: &Hub,
    generation: &forge_runs::runtime::Generation,
    peers: &mut HashSet<String>,
    wake: &Arc<Wake>,
    stop: &CancellationToken,
    tasks: &TaskTracker,
) {
    if let Err(error) = hub.follow_peers().await {
        tracing::warn!(
            generation = %generation.member().id,
            error = diagnostics::chain(&error),
            "follow the other generations"
        );
    }
    let members = match generation.registry().list_peers().await {
        Ok(members) => members,
        Err(error) => {
            tracing::debug!(
                generation = %generation.member().id,
                error = diagnostics::chain(&error),
                "list the generations to relay"
            );
            return;
        }
    };
    peers.retain(|id| members.iter().any(|member| member.id == *id));
    for member in members {
        if member.id == generation.member().id || !peers.insert(member.id.clone()) {
            continue;
        }
        tasks.spawn(relay_peer(
            hub.clone(),
            member,
            stop.clone(),
            Arc::clone(wake),
        ));
    }
}

const SYNC_SOONEST: Duration = Duration::from_millis(50);
const RELAY_RETRY_SOONEST: Duration = Duration::from_millis(100);
const RELAY_RETRY_LATEST: Duration = Duration::from_secs(10);

async fn relay_peer(hub: Hub, member: Member, stop: CancellationToken, wake: Arc<Wake>) {
    let mut retry = RELAY_RETRY_SOONEST;
    loop {
        tokio::select! {
            () = stop.cancelled() => break,
            result = relay(&hub, &member, &wake, &mut retry) => {
                if let Err(error) = result { tracing::debug!(generation = %member.id, error = diagnostics::chain(&error), "live relay"); }
            }
        }
        wake.peers.notify_one();
        let Some(generation) = hub.generation() else {
            break;
        };
        if generation
            .registry()
            .list_peers()
            .await
            .is_ok_and(|members| !members.iter().any(|candidate| candidate.id == member.id))
        {
            break;
        }
        tokio::select! {
            () = stop.cancelled() => break,
            () = tokio::time::sleep(retry) => {}
        }
        retry = retry.saturating_mul(2).min(RELAY_RETRY_LATEST);
    }
}

pub(crate) fn start(
    data: std::path::PathBuf,
    app: crate::routes::App,
    control: Option<TcpListener>,
    drain: &CancellationToken,
) {
    let (report, port) = watch::channel(None);
    let stop = app.shutdown.clone();
    let tasks = app.tasks.clone();
    match (app.hub.generation().cloned(), control) {
        (Some(generation), Some(listener)) => {
            start_control(&app.hub, listener, port, &stop, drain, &tasks);
            tasks.spawn(primary_services(data, app, stop, generation, report));
        }
        (None, None) => {
            tasks.spawn(crate::account_service::run(
                data,
                app,
                stop,
                tasks.clone(),
                report,
            ));
        }
        (Some(_), None) | (None, Some(_)) => {
            unreachable!(
                "invariant: Forge in {} has a control listener exactly when registered as a generation",
                data.display()
            )
        }
    }
}

pub(crate) async fn while_active<F: Future<Output = ()>>(
    generation: &forge_runs::runtime::Generation,
    work: impl Fn() -> F,
) {
    let mut overlap = generation.watch();
    while settled(&mut overlap, |overlap| overlap.phase == Phase::Active).await {
        tokio::select! {
            () = work() => return,
            watching = settled(&mut overlap, |overlap| overlap.phase != Phase::Active) => if !watching { return },
        }
    }
}

async fn settled(
    overlap: &mut watch::Receiver<Overlap>,
    condition: impl FnMut(&Overlap) -> bool,
) -> bool {
    overlap.wait_for(condition).await.is_ok()
}

async fn primary_services(
    data: std::path::PathBuf,
    app: crate::routes::App,
    stop: CancellationToken,
    generation: forge_runs::runtime::Generation,
    direct_port: watch::Sender<Option<DirectPort>>,
) {
    let mut overlap = generation.watch();
    loop {
        tokio::select! {
            () = stop.cancelled() => break,
            watching = settled(&mut overlap, |overlap| overlap.phase == Phase::Active) => if !watching { break },
        }
        let leadership = stop.child_token();
        let services = TaskTracker::new();
        let account = crate::account_service::run(
            data.clone(),
            app.clone(),
            leadership.clone(),
            services.clone(),
            direct_port.clone(),
        );
        let retention = crate::remove_inactive_threads(
            app.hub.clone(),
            app.hub.store().clone(),
            leadership.clone(),
        );
        let service = async {
            tokio::join!(account, retention);
        };
        tokio::pin!(service);
        let watching = tokio::select! {
            () = &mut service => true,
            watching = settled(&mut overlap, |overlap| overlap.phase != Phase::Active) => {
                leadership.cancel();
                service.await;
                watching
            }
        };
        leadership.cancel();
        services.close();
        services.wait().await;
        if !watching {
            break;
        }
    }
}

#[derive(Debug, thiserror::Error)]
enum RelayLiveError {
    #[error("build the client that follows generation {generation}")]
    Client {
        generation: String,
        #[source]
        source: reqwest::Error,
    },
    #[error("reach the live events of generation {generation}")]
    Reach {
        generation: String,
        #[source]
        source: reqwest::Error,
    },
    #[error("read the live events of generation {generation}")]
    Read {
        generation: String,
        #[source]
        source: reqwest::Error,
    },
    #[error("a live frame of generation {generation} exceeds {bytes} bytes")]
    FrameTooLarge { generation: String, bytes: usize },
    #[error("decode a live event of generation {generation}")]
    Decode {
        generation: String,
        #[source]
        source: serde_json::Error,
    },
}

async fn relay(
    hub: &Hub,
    member: &Member,
    wake: &Wake,
    retry: &mut Duration,
) -> Result<(), RelayLiveError> {
    let generation = || member.id.clone();
    let reach = |source| RelayLiveError::Reach {
        generation: generation(),
        source,
    };
    let response = reqwest::Client::builder()
        .no_proxy()
        .connect_timeout(Duration::from_secs(2))
        .build()
        .map_err(|source| RelayLiveError::Client {
            generation: generation(),
            source,
        })?
        .get(format!("{}/live", member.control))
        .bearer_auth(&member.token)
        .send()
        .await
        .map_err(reach)?
        .error_for_status()
        .map_err(reach)?;
    *retry = RELAY_RETRY_SOONEST;
    let mut stream = response.bytes_stream();
    let mut pending = Vec::new();
    hub.store().relay_live(artisan_api::Event::Reset);
    wake.committed.notify_one();
    while let Some(chunk) = stream.next().await {
        pending.extend_from_slice(&chunk.map_err(|source| RelayLiveError::Read {
            generation: generation(),
            source,
        })?);
        if pending.len() > LIVE_FRAME_BYTES {
            return Err(RelayLiveError::FrameTooLarge {
                generation: generation(),
                bytes: LIVE_FRAME_BYTES,
            });
        }
        while let Some(end) = pending.iter().position(|byte| *byte == b'\n') {
            let frame: Frame = serde_json::from_slice(&pending[..end]).map_err(|source| {
                RelayLiveError::Decode {
                    generation: generation(),
                    source,
                }
            })?;
            match frame {
                Frame::Live { envelope } => hub.store().relay_live(envelope.event),
                Frame::Committed => wake.committed.notify_one(),
                Frame::Holds { threads } => hub.peer_holds(&member.id, threads),
            }
            pending.drain(..=end);
        }
    }
    Ok(())
}

const LIVE_FRAME_BYTES: usize = 8 * 1024 * 1024;
