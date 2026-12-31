#![recursion_limit = "256"]

mod account_service;
pub mod core;
pub mod credentials;
mod desktop;
pub mod endpoints;
mod envelope;
mod events;
mod extensions;
mod fleet;
mod folders;
#[cfg(unix)]
mod forwarded;
mod gateway;
mod generation;
mod handshakes;
mod json;
mod memories;
mod outside;
mod punch;
mod push;
mod query;
mod relay;
mod repository;
mod routes;
mod settings;
pub mod sync;
pub mod tls;
mod update;
#[cfg(unix)]
pub mod upgrade;

use artisan_api::EngineId;
use artisan_api::Timestamp;
use desktop_service::platform::Platform as _;
use forge_engines::Engines;
use forge_runs::Hub;
use forge_store::Store;
use hyper_util::rt::{TokioExecutor, TokioIo, TokioTimer};
use serde::{Deserialize, Serialize};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;
use tower::Service;

pub use tls::{Identities, Identity};

const IDENTITY_KEY: &str = "forge_identity";
const ML_DSA_IDENTITY_KEY: &str = "forge_identity_ml_dsa";
const PAIR_CODE_LIFETIME_MS: Timestamp = 10 * 60 * 1000;

#[derive(Clone, Debug)]
pub struct ServeConfig {
    pub data_dir: PathBuf,
    pub listen: artisan_paths::ForgeListen,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PairInvite {
    pub code: String,
    pub forge_certificate: String,
    pub forge_ml_dsa_certificate: String,
    pub expires_at: Timestamp,
}

pub const STOP_TIME: std::time::Duration = std::time::Duration::from_secs(30);
const STOP_GRACE: std::time::Duration = STOP_TIME
    .checked_div(3)
    .expect("invariant: a third of the stop time");

const HANDSHAKE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

const HEADER_READ_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

const UNPAIRED_LIFETIME: std::time::Duration = std::time::Duration::from_secs(30);

#[cfg(unix)]
#[derive(Clone, Copy, Debug)]
enum Origin {
    Direct,
    Gateway,
}

#[cfg(unix)]
const fn origin(behind_gateway: bool) -> Origin {
    if behind_gateway {
        Origin::Gateway
    } else {
        Origin::Direct
    }
}

#[derive(Debug, thiserror::Error)]
enum Unadmitted {
    #[cfg(unix)]
    #[error(transparent)]
    Forwarded(#[from] forwarded::ReadPeerError),
    #[error(transparent)]
    Refused(#[from] handshakes::Refused),
}

struct Admitted {
    socket: tokio::net::TcpStream,
    peer: SocketAddr,
    handshake: handshakes::Slot,
}

#[cfg(unix)]
async fn admit(
    mut socket: tokio::net::TcpStream,
    connected: SocketAddr,
    origin: Origin,
    handshakes: &handshakes::Handshakes,
) -> Result<Admitted, Unadmitted> {
    let peer = match origin {
        Origin::Direct => connected,
        Origin::Gateway => forwarded::read_peer(&mut socket).await?,
    };
    admit_peer(socket, peer, handshakes)
}

fn admit_peer(
    socket: tokio::net::TcpStream,
    peer: SocketAddr,
    handshakes: &handshakes::Handshakes,
) -> Result<Admitted, Unadmitted> {
    let handshake = handshakes.admit(peer.ip())?;
    enable_nodelay(&socket, peer);
    Ok(Admitted {
        socket,
        peer,
        handshake,
    })
}

fn enable_nodelay(socket: &tokio::net::TcpStream, peer: SocketAddr) {
    if let Err(error) = socket.set_nodelay(true) {
        tracing::warn!(%peer, "enable TCP_NODELAY: {error}");
    }
}

enum Standing {
    Paired,
    Unpaired {
        _slot: handshakes::Slot,
        until: tokio::time::Instant,
    },
}

impl Standing {
    async fn expired(&self) {
        match self {
            Self::Paired => std::future::pending().await,
            Self::Unpaired { until, .. } => tokio::time::sleep_until(*until).await,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum StartError {
    #[error("resolve Forge's paths for {}", data.display())]
    Paths {
        data: PathBuf,
        #[source]
        source: artisan_paths::RootError,
    },
    #[error("create the data folder {}", path.display())]
    CreateDataFolder {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error(transparent)]
    Lock(#[from] LockDataError),
    #[error("open the generation lock {}", path.display())]
    OpenGenerationLock {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error(
        "an older Forge still exclusively owns {}; bootstrap the upgrade-capable service first",
        dir.display()
    )]
    OlderForge {
        dir: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("open the store in {}", dir.display())]
    Store {
        dir: PathBuf,
        #[source]
        source: Box<forge_store::OpenStoreError>,
    },
    #[error(transparent)]
    Identity(Box<IdentityError>),
    #[error("configure TLS with Forge's identity")]
    Tls(#[source] Box<artisan_api::tls::TlsConfigError>),
    #[error(transparent)]
    Bind(#[from] artisan_paths::BindError),
    #[error("serve on Forge's listener")]
    Listener(#[source] std::io::Error),
    #[error("read the address Forge listens on")]
    LocalAddr(#[source] std::io::Error),
    #[error(transparent)]
    Generation(Box<generation::PrepareGenerationError>),
    #[error("reconcile the global prompt")]
    ReconcilePrompt(#[source] Box<forge_runs::GlobalPromptError>),
    #[error("reconcile the managed skills")]
    ReconcileSkills(#[source] Box<forge_runs::ReconcileSkillsError>),
    #[error("ensure the scratch project")]
    ScratchProject(#[source] Box<forge_runs::EnsureScratchProjectError>),
    #[error("build the repository observer's HTTP client")]
    Repositories(#[source] reqwest::Error),
    #[error("build the Core client that admits local Relay clients")]
    LocalRelay(#[source] core::BuildCoreClientError),
    #[error(transparent)]
    Gateway(#[from] gateway::StartGatewayError),
}

impl From<IdentityError> for StartError {
    fn from(error: IdentityError) -> Self {
        Self::Identity(Box::new(error))
    }
}

impl From<generation::PrepareGenerationError> for StartError {
    fn from(error: generation::PrepareGenerationError) -> Self {
        Self::Generation(Box::new(error))
    }
}

impl std::fmt::Debug for Server {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Server")
            .field("listener", &self.listener)
            .field("store", &self.store)
            .field("hub", &self.hub)
            .finish_non_exhaustive()
    }
}

pub struct Server {
    listener: TcpListener,
    #[cfg(unix)]
    origin: Origin,
    acceptor: tokio_rustls::TlsAcceptor,
    app: axum::Router,
    store: Store,
    hub: Hub,
    shutdown: CancellationToken,
    drain: CancellationToken,
    tasks: TaskTracker,
    _lock: HeldLock,
}

pub async fn start(config: ServeConfig) -> Result<Server, StartError> {
    start_in(config, forge_store::Environment::system()).await
}

pub async fn start_in(
    config: ServeConfig,
    environment: forge_store::Environment,
) -> Result<Server, StartError> {
    start_with_harness(config, Arc::new(forge_engines::harness), environment).await
}

async fn start_with_harness(
    config: ServeConfig,
    harness_for: forge_runs::HarnessFor,
    environment: forge_store::Environment,
) -> Result<Server, StartError> {
    start_mode(config, harness_for, None, None, environment).await
}

pub async fn start_generation(
    config: ServeConfig,
    registry: forge_runs::runtime::Registry,
    public: SocketAddr,
) -> Result<Server, StartError> {
    start_generation_with_harness(config, registry, public, Arc::new(forge_engines::harness)).await
}

async fn start_generation_with_harness(
    config: ServeConfig,
    registry: forge_runs::runtime::Registry,
    public: SocketAddr,
    harness_for: forge_runs::HarnessFor,
) -> Result<Server, StartError> {
    start_mode(
        config,
        harness_for,
        Some(registry),
        Some(public),
        forge_store::Environment::system(),
    )
    .await
}

#[expect(
    clippy::too_many_lines,
    reason = "one startup sequence that unwinds the hub on any failure"
)]
async fn start_mode(
    config: ServeConfig,
    harness_for: forge_runs::HarnessFor,
    registry: Option<forge_runs::runtime::Registry>,
    public: Option<SocketAddr>,
    environment: forge_store::Environment,
) -> Result<Server, StartError> {
    let paths = artisan_paths::App::Forge
        .paths_for(&config.data_dir)
        .map_err(|source| StartError::Paths {
            data: config.data_dir.clone(),
            source,
        })?;
    std::fs::create_dir_all(&config.data_dir).map_err(|source| StartError::CreateDataFolder {
        path: config.data_dir.clone(),
        source,
    })?;
    let (lock, store) = if registry.is_some() {
        let lock = lock_generation_dir(&config.data_dir)?;
        (
            HeldLock::Generation { _shared: lock },
            Store::join_in(&config.data_dir, environment),
        )
    } else {
        let lock = lock_data_dir(&config.data_dir)?;
        let store = Store::open_restoring_in(&lock, environment);
        (HeldLock::Data { exclusive: lock }, store)
    };
    let store = store.map_err(|source| StartError::Store {
        dir: config.data_dir.clone(),
        source: Box::new(source),
    })?;
    let identities = identities(&store).await?;
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(
        tls::server_config(&identities).map_err(|error| StartError::Tls(Box::new(error)))?,
    ));
    let shutdown = CancellationToken::new();
    let drain = shutdown.child_token();
    let tasks = TaskTracker::new();
    let engines = Engines::new(&config.data_dir);
    let bind = || TcpListener::from_std(config.listen.bind()?).map_err(StartError::Listener);
    let (hub, control, inherited) = if let Some(registry) = &registry {
        let listener = bind()?;
        let (generation, control) = generation::prepare(
            registry,
            listener.local_addr().map_err(StartError::LocalAddr)?,
        )
        .await?;
        (
            Hub::with_paths(store.clone(), engines, paths, harness_for, Some(generation)),
            Some(control),
            Some(listener),
        )
    } else {
        (
            Hub::with_paths(store.clone(), engines, paths, harness_for, None),
            None,
            None,
        )
    };
    let startup_shutdown = hub.shutdown_on_drop();
    let prepared = async {
        if registry.is_none()
            && let Err(error) = store.gc_content().await
        {
            tracing::warn!(
                error = diagnostics::chain(&error),
                "collect unreferenced text sources"
            );
        }
        if registry.is_none() {
            collect_blobs(&store).await;
        }
        if let HeldLock::Data { exclusive } = &lock {
            forge_runs::sweep_leftovers(&config.data_dir, &store, exclusive).await;
        }
        reconcile_startup(&hub).await?;
        let listener = match inherited {
            Some(listener) => listener,
            None => bind()?,
        };
        let address = listener.local_addr().map_err(StartError::LocalAddr)?;
        let public = public.unwrap_or(address);
        let browsers = forge_browser::Broker::new(
            hub.clone(),
            forge_browser::address_for(public),
            env!("CARGO_PKG_VERSION").to_owned(),
        );
        let app = start_services(
            &hub,
            &config.data_dir,
            control,
            browsers,
            &shutdown,
            &drain,
            &tasks,
        )
        .await?;
        Ok::<_, StartError>((listener, address, app))
    }
    .await;
    let (listener, address, app) = match prepared {
        Ok(prepared) => prepared,
        Err(error) => {
            hub.shutdown();
            shutdown.cancel();
            tasks.close();
            return Err(error);
        }
    };
    refresh_engines(&hub, &shutdown, &tasks);
    tracing::info!(%address, data = %config.data_dir.display(), "Forge is serving");
    let server = Server {
        listener,
        #[cfg(unix)]
        origin: origin(registry.is_some()),
        acceptor,
        app,
        store,
        hub,
        shutdown,
        drain,
        tasks,
        _lock: lock,
    };
    startup_shutdown.disarm();
    Ok(server)
}

async fn reconcile_startup(hub: &Hub) -> Result<(), StartError> {
    hub.extensions()
        .reconcile_global_prompt()
        .await
        .map_err(|error| StartError::ReconcilePrompt(Box::new(error)))?;
    hub.extensions()
        .reconcile_skills()
        .await
        .map_err(|error| StartError::ReconcileSkills(Box::new(error)))?;
    hub.ensure_scratch_project()
        .await
        .map_err(|error| StartError::ScratchProject(Box::new(error)))?;
    match hub.import_claude_memories().await {
        Ok(forge_runs::Imported::AlreadyDone) => {}
        Ok(forge_runs::Imported::Done {
            saved,
            known,
            unreadable,
        }) => {
            tracing::info!(saved, known, unreadable, "imported Claude's memories");
        }
        Err(error) => {
            tracing::warn!(error = %diagnostics::chain(&error), "couldn't import Claude's memories; trying again at the next start");
        }
    }
    Ok(())
}

fn refresh_engines(hub: &Hub, shutdown: &CancellationToken, tasks: &TaskTracker) {
    let engines = hub.engines().clone();
    let generation = hub.generation().cloned();
    let stop = shutdown.clone();
    tasks.spawn(async move {
        use futures::StreamExt as _;
        tokio::select! {
            () = stop.cancelled() => {},
            () = async {
                futures::stream::iter(EngineId::ALL).for_each_concurrent(3, |engine| {
                    let engines = &engines;
                    async move { engines.refresh(engine).await; }
                }).await;
                match &generation {
                    None => engines.keep_fresh().await,
                    Some(generation) => generation::while_active(generation, || engines.keep_fresh()).await,
                }
            } => {},
        }
    });
}

async fn start_services(
    hub: &Hub,
    data_dir: &Path,
    control: Option<TcpListener>,
    browsers: forge_browser::Broker,
    shutdown: &CancellationToken,
    drain: &CancellationToken,
    tasks: &TaskTracker,
) -> Result<axum::Router, StartError> {
    let machines = account_service::start_machine_services(data_dir, hub.store(), shutdown, tasks);
    let desktop = Arc::new(desktop::place::Desktop::start());
    let computers = desktop::computer::computers(
        &desktop,
        desktop_service::platform::Current::connector(),
        machines.clone(),
    );
    let routes_app = routes::App {
        hub: hub.clone(),
        forge_version: env!("CARGO_PKG_VERSION").to_owned(),
        shutdown: shutdown.clone(),
        tasks: tasks.clone(),
        repositories: Arc::new(repository::Repositories::new().map_err(StartError::Repositories)?),
        icons: Arc::default(),
        pair_limiter: Arc::default(),
        folders: Arc::default(),
        browsers: browsers.clone(),
        updates: Arc::new(update::Updates::new(update::Detached)),
        settled: Arc::default(),
        desktop,
        computers: computers.clone(),
        machines: machines.clone(),
    };
    tasks.spawn(Arc::clone(&routes_app.folders).expire(shutdown.clone()));
    let core = core::CoreClient::new(&core::core_base_url(None)).map_err(StartError::LocalRelay)?;
    let app = routes::router(routes_app.clone()).merge(relay::local::router(
        routes_app.clone(),
        data_dir.to_path_buf(),
        core,
    ));
    gateway::start(hub, machines, &browsers, computers, shutdown.clone(), tasks).await?;
    tasks.spawn({
        let generation = hub.generation().cloned();
        let drain = drain.clone();
        let tasks = tasks.clone();
        async move {
            let serve = || {
                let browsers = browsers.clone();
                let drain = drain.clone();
                let tasks = tasks.clone();
                async move {
                    if let Err(error) = browsers.load().await {
                        tracing::warn!(
                            "serve browsers without the paired list; browser tools retry reading it: {}",
                            diagnostics::chain(&error)
                        );
                    }
                    forge_browser::serve(browsers, drain, tasks).await;
                }
            };
            match generation {
                Some(generation) => generation::while_active(&generation, serve).await,
                None => serve().await,
            }
        }
    });
    let learning = routes_app.clone();
    tasks.spawn(async move { learning.learn_repositories().await });
    generation::start(data_dir.to_path_buf(), routes_app, control, drain);
    let watching = hub.mcp().watch_server_changes();
    let stop = shutdown.clone();
    tasks.spawn(async move {
        tokio::select! {
            () = stop.cancelled() => {}
            () = watching => {}
        }
    });
    hub.resume_pending();
    let traces = hub.trace_dir();
    tasks.spawn_blocking(move || {
        if let Err(failure) = forge_engines::trace::prune(&traces, std::time::SystemTime::now()) {
            tracing::warn!(
                error = diagnostics::chain(&failure),
                "remove old engine traces"
            );
        }
    });
    let auth = hub.clone();
    tasks.spawn(async move { auth.mcp().check_auth().await });
    let agents = hub.clone();
    tasks.spawn(async move { agents.reconcile_agents().await });
    if hub.generation().is_none() {
        tasks.spawn(remove_inactive_threads(
            hub.clone(),
            hub.store().clone(),
            shutdown.clone(),
        ));
    }
    Ok(app)
}

impl Server {
    pub fn local_addr(&self) -> std::io::Result<SocketAddr> {
        self.listener.local_addr()
    }

    #[must_use]
    pub const fn store(&self) -> &Store {
        &self.store
    }

    pub const fn hub(&self) -> &Hub {
        &self.hub
    }

    pub fn maintain_engines(&self) {
        let engines = self.hub.engines().clone();
        let generation = self.hub.generation().cloned();
        let stop = self.shutdown.clone();
        self.tasks.spawn(async move {
            tokio::select! {
                () = stop.cancelled() => {}
                () = async {
                    match &generation {
                        Some(generation) => generation::while_active(generation, || engines.keep_updated()).await,
                        None => engines.keep_updated().await,
                    }
                } => {}
            }
        });
    }

    pub async fn run(self) {
        self.run_until(std::future::pending()).await;
    }

    pub async fn run_until(self, stop_requested: impl Future<Output = ()>) {
        let connections = TaskTracker::new();
        let handshakes = handshakes::Handshakes::new(handshakes::IN_FLIGHT, handshakes::PER_PEER);
        let store = self.store.clone();
        let hub = self.hub.clone();
        let stop = self.shutdown.clone();
        self.tasks.spawn(async move {
            let hour = std::time::Duration::from_hours(1);
            let mut interval = tokio::time::interval_at(tokio::time::Instant::now() + hour, hour);
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    () = stop.cancelled() => return,
                    _ = interval.tick() => {}
                }
                if hub
                    .generation()
                    .is_some_and(|generation| !generation.accepting())
                {
                    continue;
                }
                while !stop.is_cancelled() {
                    match store.gc_content().await {
                        Ok(0) => break,
                        Ok(_) => tokio::task::yield_now().await,
                        Err(error) => {
                            tracing::warn!(
                                error = diagnostics::chain(&error),
                                "source collection failed"
                            );
                            break;
                        }
                    }
                }
            }
        });
        tokio::pin!(stop_requested);
        loop {
            let accepted = tokio::select! {
                () = &mut stop_requested => break,
                () = self.drain.cancelled() => break,
                accepted = self.listener.accept() => accepted,
            };
            let (socket, connected) = match accepted {
                Ok(accepted) => accepted,
                Err(error) => {
                    tracing::warn!("accept a connection: {error}");
                    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                    continue;
                }
            };
            let acceptor = self.acceptor.clone();
            let app = self.app.clone();
            let drain = self.drain.clone();
            let store = self.store.clone();
            #[cfg(unix)]
            let origin = self.origin;
            let handshakes = handshakes.clone();
            connections.spawn(async move {
                #[cfg(unix)]
                let admitted = admit(socket, connected, origin, &handshakes).await;
                #[cfg(not(unix))]
                let admitted = admit_peer(socket, connected, &handshakes);
                match admitted {
                    Ok(Admitted {
                        socket,
                        peer,
                        handshake,
                    }) => {
                        serve_connection(socket, peer, acceptor, handshake, app, store, drain)
                            .await;
                    }
                    Err(refused) => {
                        tracing::debug!(%connected, "refused a connection: {}", diagnostics::chain(&refused));
                    }
                }
            });
        }
        tracing::info!("stopping: settling live runs");
        self.drain.cancel();
        self.store.relay_live(artisan_api::Event::Reset);
        self.hub.stop(STOP_GRACE).await;
        connections.close();
        if tokio::time::timeout(STOP_GRACE, connections.wait())
            .await
            .is_err()
        {
            tracing::warn!("HTTP connections exceeded the drain grace period");
        }
    }
}

async fn serve_connection<Socket>(
    socket: Socket,
    peer: SocketAddr,
    acceptor: tokio_rustls::TlsAcceptor,
    handshake: handshakes::Slot,
    app: axum::Router,
    store: Store,
    drain: CancellationToken,
) where
    Socket: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let stream = tokio::select! {
        () = drain.cancelled() => return,
        result = tokio::time::timeout(HANDSHAKE_TIMEOUT, acceptor.accept(socket)) => match result {
            Ok(Ok(stream)) => stream,
            Ok(Err(error)) => {
                tracing::debug!(%peer, "TLS handshake failed: {error}");
                return;
            }
            Err(elapsed) => {
                tracing::debug!(%peer, "TLS handshake failed: {elapsed}");
                return;
            }
        }
    };
    let Some(certificate) = stream
        .get_ref()
        .1
        .peer_certificates()
        .and_then(|certs| certs.first())
    else {
        return;
    };
    let client = routes::Client {
        certificate: forge_store::DeviceCertificate::from_der(certificate.as_ref()),
        peer: peer.ip(),
    };
    let mut standing = match store.is_authorized(&client.certificate).await {
        Ok(Some(_)) => {
            drop(handshake);
            Standing::Paired
        }
        Ok(None) => Standing::Unpaired {
            _slot: handshake,
            until: tokio::time::Instant::now() + UNPAIRED_LIFETIME,
        },
        Err(error) => {
            tracing::warn!(%peer, "check whether the connection's device is paired: {}", diagnostics::chain(&error));
            return;
        }
    };
    let certificate = client.certificate.clone();
    let service =
        hyper::service::service_fn(move |mut request: hyper::Request<hyper::body::Incoming>| {
            request.extensions_mut().insert(client.clone());
            app.clone().call(request)
        });
    let mut builder = hyper_util::server::conn::auto::Builder::new(TokioExecutor::new());
    builder
        .http1()
        .timer(TokioTimer::new())
        .header_read_timeout(HEADER_READ_TIMEOUT);
    let connection = builder.serve_connection_with_upgrades(TokioIo::new(stream), service);
    tokio::pin!(connection);
    loop {
        tokio::select! {
            result = &mut connection => {
                if let Err(error) = result {
                    tracing::debug!(%peer, "connection ended: {error}");
                }
                return;
            }
            () = drain.cancelled() => {
                connection.as_mut().graceful_shutdown();
                if let Ok(Err(error)) = tokio::time::timeout(STOP_GRACE, connection).await {
                    tracing::debug!(%peer, "connection drain: {error}");
                }
                return;
            }
            () = standing.expired() => match store.is_authorized(&certificate).await {
                Ok(Some(_)) => standing = Standing::Paired,
                Ok(None) => {
                    tracing::debug!(%peer, "closed a connection whose device did not pair within {UNPAIRED_LIFETIME:?}");
                    return;
                }
                Err(error) => {
                    tracing::warn!(%peer, "check whether the connection's device paired: {}", diagnostics::chain(&error));
                    return;
                }
            },
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.hub.shutdown();
        self.shutdown.cancel();
        self.tasks.close();
    }
}

async fn collect_blobs(store: &Store) {
    match store.gc_blobs().await {
        Ok(forge_store::BlobCollection::Removed(_)) => {}
        Ok(forge_store::BlobCollection::Awaits { kept }) => tracing::info!(
            ?kept,
            "unused images stay until the images of the kept databases are listed"
        ),
        Err(error) => tracing::warn!(
            error = diagnostics::chain(&error),
            "collect unreferenced blobs"
        ),
    }
}

async fn remove_inactive_threads(hub: Hub, store: Store, shutdown: CancellationToken) {
    loop {
        let collected = match hub.remove_inactive_threads().await {
            Ok(Some(forge_store::BlobCollection::Removed(_))) => true,
            Ok(None | Some(forge_store::BlobCollection::Awaits { .. })) => false,
            Err(error) => {
                tracing::warn!(
                    error = diagnostics::chain(&error),
                    "remove inactive threads"
                );
                false
            }
        };
        if let Err(error) = store.gc_content().await {
            tracing::warn!(
                error = diagnostics::chain(&error),
                "collect unreferenced text sources"
            );
        }
        tokio::select! {
            () = shutdown.cancelled() => return,
            listed = store.list_kept_images() => if let Err(error) = listed {
                tracing::warn!(
                    error = diagnostics::chain(&error),
                    "list the images the kept databases use"
                );
            }
        }
        if !collected {
            collect_blobs(&store).await;
        }
        if let Err(error) = store.gc_resource_snapshots().await {
            tracing::warn!(
                error = diagnostics::chain(&error),
                "collect resource snapshots of removed threads"
            );
        }
        if let Err(error) = store.gc_image_variants().await {
            tracing::warn!(
                error = diagnostics::chain(&error),
                "collect old image copies"
            );
        }
        tokio::select! {
            () = shutdown.cancelled() => return,
            () = tokio::time::sleep(std::time::Duration::from_hours(1)) => {}
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum IdentityError {
    #[error("read Forge's stored identity")]
    Read(#[source] forge_store::ReadSecretError),
    #[error("save Forge's new identity")]
    Save(#[source] forge_store::SetSecretError),
    #[error("read Forge's stored identity")]
    ReadOffline(#[source] forge_store::admin::ReadSecretError),
    #[error("save Forge's new identity")]
    SaveOffline(#[source] forge_store::admin::SaveSecretError),
    #[error("generate Forge's identity")]
    Generate(#[source] artisan_api::tls::GenerateIdentityError),
    #[error("encode Forge's identity")]
    Encode(#[source] serde_json::Error),
    #[error("decode Forge's identity")]
    Decode(#[source] serde_json::Error),
}

#[derive(Debug, thiserror::Error)]
pub enum InviteError {
    #[error(transparent)]
    Identity(#[from] IdentityError),
    #[error("draw a pairing code")]
    Code(#[source] getrandom::Error),
    #[error("save the pairing code")]
    Save(#[source] forge_store::AddPairCodeError),
    #[error("save the pairing code")]
    SaveOffline(#[source] forge_store::admin::PairCodeError),
}

pub async fn identities(store: &Store) -> Result<Identities, IdentityError> {
    Ok(Identities {
        classical: identity(store, IDENTITY_KEY, Identity::generate).await?,
        ml_dsa: identity(store, ML_DSA_IDENTITY_KEY, Identity::generate_ml_dsa).await?,
    })
}

type Generate = fn(&str) -> Result<Identity, artisan_api::tls::GenerateIdentityError>;

async fn identity(
    store: &Store,
    key: &'static str,
    generate: Generate,
) -> Result<Identity, IdentityError> {
    let stored = match store.secret(key).await.map_err(IdentityError::Read)? {
        Some(stored) => stored,
        None => store
            .secret_or_insert(key, fresh_identity(generate)?)
            .await
            .map_err(IdentityError::Save)?,
    };
    serde_json::from_str(&stored).map_err(IdentityError::Decode)
}

fn identity_offline(
    admin: &forge_store::admin::Admin,
    key: &'static str,
    generate: Generate,
) -> Result<Identity, IdentityError> {
    let stored = match admin.secret(key).map_err(IdentityError::ReadOffline)? {
        Some(stored) => stored,
        None => admin
            .secret_or_insert(key, &fresh_identity(generate)?)
            .map_err(IdentityError::SaveOffline)?,
    };
    serde_json::from_str(&stored).map_err(IdentityError::Decode)
}

fn fresh_identity(generate: Generate) -> Result<String, IdentityError> {
    let identity = generate("artisan-forge").map_err(IdentityError::Generate)?;
    serde_json::to_string(&identity).map_err(IdentityError::Encode)
}

pub async fn invite(store: &Store) -> Result<PairInvite, InviteError> {
    let identities = identities(store).await?;
    let (code, expires_at) = new_code(store.now())?;
    store
        .add_pair_code(forge_store::PairCodeHash::of(&code), expires_at)
        .await
        .map_err(InviteError::Save)?;
    Ok(PairInvite {
        code,
        forge_certificate: identities.classical.certificate,
        forge_ml_dsa_certificate: identities.ml_dsa.certificate,
        expires_at,
    })
}

pub fn invite_offline(admin: &forge_store::admin::Admin) -> Result<PairInvite, InviteError> {
    let classical = identity_offline(admin, IDENTITY_KEY, Identity::generate)?;
    let ml_dsa = identity_offline(admin, ML_DSA_IDENTITY_KEY, Identity::generate_ml_dsa)?;
    let (code, expires_at) = new_code(artisan_api::now())?;
    admin
        .add_pair_code(&forge_store::PairCodeHash::of(&code), expires_at)
        .map_err(InviteError::SaveOffline)?;
    Ok(PairInvite {
        code,
        forge_certificate: classical.certificate,
        forge_ml_dsa_certificate: ml_dsa.certificate,
        expires_at,
    })
}

fn new_code(now: Timestamp) -> Result<(String, Timestamp), InviteError> {
    let mut bytes = [0_u8; 8];
    getrandom::fill(&mut bytes).map_err(InviteError::Code)?;
    let alphabet = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let code = bytes
        .iter()
        .map(|byte| alphabet[usize::from(byte % 32)] as char)
        .collect();
    Ok((code, now + PAIR_CODE_LIFETIME_MS))
}

pub use forge_store::{DataLock, LockDataError};

#[derive(Debug)]
enum HeldLock {
    Generation { _shared: std::fs::File },
    Data { exclusive: DataLock },
}

pub fn lock_data_dir(dir: &Path) -> Result<DataLock, LockDataError> {
    DataLock::acquire(dir)
}

fn lock_generation_dir(dir: &Path) -> Result<std::fs::File, StartError> {
    let path = dir.join("forge.lock");
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&path)
        .map_err(|source| StartError::OpenGenerationLock { path, source })?;
    fs2::FileExt::try_lock_shared(&file).map_err(|source| StartError::OlderForge {
        dir: dir.to_owned(),
        source,
    })?;
    Ok(file)
}

#[cfg(test)]
#[path = "../tests/events.rs"]
mod events_tests;
#[cfg(test)]
#[path = "../tests/generation.rs"]
mod generation_tests;
#[cfg(test)]
#[path = "../tests/replay.rs"]
mod replay;
#[cfg(test)]
#[path = "../tests/lib/unit.rs"]
mod tests;
