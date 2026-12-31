use crate::catalog::{self, CommandProbe, Listing, Program};
use crate::engines::{Artifact, Feed, host_spec, meets_minimum};
use crate::install::{self, Event, Layout, Machine, Resolved};
use artisan_api::{
    EngineId, EngineStatus, InstallState, Integrity, Model, PublishedVersion, SlashCommand,
};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio::sync::broadcast;

mod accounts;
pub mod credentials;
mod pooled;
mod seats;
mod updates;

pub use accounts::NotInstalled;
pub use pooled::{
    AddAccountError, PooledLoginCodeError, RemoveAccountError, SetPoolingError, UnknownAccount,
};

#[derive(Debug, Clone)]
pub struct Engines {
    inner: Arc<Inner>,
}

#[derive(Clone, Debug)]
#[expect(
    clippy::large_enum_variant,
    reason = "a full status is sent whole to every listener; the progress delta is the frequent one and stays small"
)]
pub enum EngineChange {
    Full(EngineStatus),
    Install {
        engine: EngineId,
        install: InstallState,
    },
    Usage {
        engine: EngineId,
        usage: Option<artisan_api::UsageLimits>,
    },
    Discovery {
        engine: EngineId,
        discovery: artisan_api::DiscoveryState,
    },
    SignIn {
        engine: EngineId,
        sign_in: artisan_api::SignInState,
    },
}

#[derive(Debug)]
struct Inner {
    layout: Layout,
    http: reqwest::Client,
    marketplace: crate::Marketplace,
    statuses: broadcast::Sender<EngineChange>,
    revision: AtomicU64,
    slots: [Slot; EngineId::ALL.len()],
    usage: crate::UsageCache,
    forecaster: Option<Arc<crate::usage::Forecaster>>,
}

#[derive(Debug)]
struct Slot {
    install: Mutex<Machine>,
    released: Arc<tokio::sync::Notify>,
    models: Mutex<ModelCache>,
    sign_in: Arc<crate::SignIn>,
    sign_in_follower: Mutex<Option<tokio_util::task::AbortOnDropHandle<()>>>,
    pooled: Mutex<Vec<Arc<pooled::Pooled>>>,
    resting: Mutex<std::collections::HashMap<artisan_api::Seat, artisan_api::Timestamp>>,
    model_reading: tokio::sync::Mutex<()>,
    versions: Mutex<Arc<[PublishedVersion]>>,
    commands: Mutex<Commands>,
}

#[derive(Debug)]
struct Commands {
    reported: usize,
    all: Arc<[SlashCommand]>,
}

impl Commands {
    fn new(engine: EngineId) -> Self {
        Self {
            reported: 0,
            all: crate::commands::own(engine).into(),
        }
    }

    fn replace(&mut self, engine: EngineId, commands: Vec<SlashCommand>) -> bool {
        if self.all[..self.reported] == commands {
            return false;
        }
        let reported = commands.len();
        let mut all = commands;
        for builtin in crate::commands::own(engine) {
            if !all.iter().any(|command| command.name == builtin.name) {
                all.push(builtin);
            }
        }
        *self = Self {
            reported,
            all: all.into(),
        };
        true
    }
}

#[derive(Debug, Default)]
struct ModelCache {
    discovery: artisan_api::DiscoveryState,
    generation: u64,
    reads: u64,
    listing: Option<CachedListing>,
    failure: Option<DiscoveryFailure>,
}

#[derive(Debug)]
struct DiscoveryFailure {
    error: Arc<catalog::ListModelsError>,
    attempts: u32,
    retry_at: tokio::time::Instant,
}

const FIRST_DISCOVERY_RETRY: Duration = Duration::from_secs(15);
const LONGEST_DISCOVERY_RETRY: Duration = Duration::from_mins(5);

fn discovery_retry_delay(attempts: u32) -> Duration {
    FIRST_DISCOVERY_RETRY
        .saturating_mul(1 << attempts.saturating_sub(1).min(8))
        .min(LONGEST_DISCOVERY_RETRY)
}

#[derive(Debug, Clone, Default)]
pub struct CachedListing {
    pub models: Arc<[Model]>,
    pub default: Option<String>,
}
impl From<Listing> for CachedListing {
    fn from(listing: Listing) -> Self {
        Self {
            models: listing.models.into(),
            default: listing.default,
        }
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.sign_in.stop_owner();
    }
}

#[derive(Debug)]
pub struct BinaryLease {
    path: PathBuf,
    usage: std::fs::File,
    released: Arc<tokio::sync::Notify>,
}
impl BinaryLease {
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for BinaryLease {
    fn drop(&mut self) {
        if let Err(error) = fs2::FileExt::unlock(&self.usage) {
            tracing::warn!(path = %self.path.display(), %error, "release engine binary lease");
        }
        self.released.notify_one();
    }
}

enum Target {
    Present,
    Latest,
    Exact(String),
    Previous,
}

#[derive(Debug, thiserror::Error)]
#[error("{} publishes no build for this platform", engine.display_name())]
pub struct NoBuild {
    pub engine: EngineId,
}

#[derive(Debug, thiserror::Error)]
pub enum ValidateVersionError {
    #[error(transparent)]
    Unusable(install::UnusableVersion),
    #[error("{} {version} is older than the oldest supported version {minimum}", engine.display_name())]
    TooOld {
        engine: EngineId,
        version: String,
        minimum: &'static str,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum InstallError {
    #[error("take the {} install lock", engine.display_name())]
    Lock {
        engine: EngineId,
        #[source]
        source: install::LockError,
    },
    #[error("{} has no previous version to roll back to", engine.display_name())]
    NoPrevious { engine: EngineId },
    #[error(transparent)]
    NoBuild(NoBuild),
    #[error("find the latest {} version", engine.display_name())]
    Latest {
        engine: EngineId,
        #[source]
        source: install::LatestVersionError,
    },
    #[error(transparent)]
    Version(ValidateVersionError),
    #[error("switch {} to {version}", engine.display_name())]
    Switch {
        engine: EngineId,
        version: String,
        #[source]
        source: install::SwitchError,
    },
    #[error("wait for the {} version switch task", engine.display_name())]
    SwitchTask {
        engine: EngineId,
        #[source]
        source: tokio::task::JoinError,
    },
    #[error("resolve {} {version}", engine.display_name())]
    Resolve {
        engine: EngineId,
        version: String,
        #[source]
        source: install::ResolveError,
    },
    #[error(transparent)]
    Fetch(install::FetchError),
    #[error("find the current {} version", engine.display_name())]
    Pointer {
        engine: EngineId,
        #[source]
        source: install::ReadPointerError,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum ListVersionsError {
    #[error(transparent)]
    NoBuild(NoBuild),
    #[error("list {} versions", engine.display_name())]
    Get {
        engine: EngineId,
        #[source]
        source: install::GetError,
    },
    #[error("read the installed {} versions", engine.display_name())]
    Task {
        engine: EngineId,
        #[source]
        source: tokio::task::JoinError,
    },
    #[error("find the current {} version", engine.display_name())]
    Pointer {
        engine: EngineId,
        #[source]
        source: install::ReadPointerError,
    },
}

#[derive(Debug, thiserror::Error)]
#[error("list {} models", engine.display_name())]
pub(crate) struct RefreshModelsError {
    engine: EngineId,
    #[source]
    source: Arc<catalog::ListModelsError>,
}

fn loaded(layout: &Layout, engine: EngineId) -> (Event, Option<String>) {
    match layout.installed(engine) {
        Ok(version) => (
            Event::Loaded {
                version: version.clone(),
            },
            version,
        ),
        Err(error) => (
            Event::Fail {
                message: diagnostics::chain(&error),
            },
            None,
        ),
    }
}

fn open_forecaster(layout: &Layout) -> Option<Arc<crate::usage::Forecaster>> {
    let path = layout.usage_history();
    if let Some(parent) = path.parent()
        && let Err(error) = std::fs::create_dir_all(parent)
    {
        tracing::warn!(path = %parent.display(), %error, "creating the engines directory for usage history");
        return None;
    }
    match crate::usage::Forecaster::open(&path) {
        Ok(forecaster) => Some(Arc::new(forecaster)),
        Err(error) => {
            tracing::warn!(
                error = diagnostics::chain(&error),
                "usage forecasts are off"
            );
            None
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl Engines {
    #[must_use]
    pub fn http(&self) -> &reqwest::Client {
        &self.inner.http
    }

    #[must_use]
    pub fn marketplace(&self) -> &crate::Marketplace {
        &self.inner.marketplace
    }

    #[must_use]
    pub fn new(data_dir: impl AsRef<Path>) -> Self {
        Self::with_marketplace(data_dir, crate::Marketplace::default())
    }

    #[must_use]
    pub fn with_marketplace(data_dir: impl AsRef<Path>, marketplace: crate::Marketplace) -> Self {
        let layout = Layout::new(data_dir.as_ref());
        let slots = EngineId::ALL.map(|engine| {
            let mut machine = install::machine();
            machine.handle(&loaded(&layout, engine).0);
            Slot {
                install: Mutex::new(machine),
                released: Arc::default(),
                models: Mutex::new(ModelCache::default()),
                sign_in: crate::SignIn::new(engine, layout.home(engine)),
                sign_in_follower: Mutex::new(None),
                pooled: Mutex::new(pooled::load(&layout, engine)),
                resting: Mutex::new(std::collections::HashMap::new()),
                model_reading: tokio::sync::Mutex::new(()),
                versions: Mutex::new(Arc::from([])),
                commands: Mutex::new(Commands::new(engine)),
            }
        });
        let http = reqwest::Client::builder()
            .user_agent(concat!("artisan-forge/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(15))
            .read_timeout(Duration::from_secs(60))
            .build()
            .expect("invariant: the engine catalog's HTTP client builds with the bundled TLS");
        let forecaster = open_forecaster(&layout);
        Self {
            inner: Arc::new(Inner {
                layout,
                http,
                marketplace,
                statuses: broadcast::channel(64).0,
                revision: AtomicU64::new(1),
                slots,
                usage: crate::UsageCache::new(accounts::USAGE_TTL),
                forecaster,
            }),
        }
    }

    fn slot(&self, engine: EngineId) -> &Slot {
        let index = EngineId::ALL
            .iter()
            .position(|candidate| *candidate == engine)
            .unwrap_or_else(|| unreachable!("invariant: EngineId::ALL lists {engine}"));
        &self.inner.slots[index]
    }

    #[must_use]
    pub fn status(&self, engine: EngineId) -> EngineStatus {
        let slot = self.slot(engine);
        let install = self.install_state(engine);
        let listing = self.cached_listing(engine);
        EngineStatus {
            discovery: lock(&slot.models).discovery.clone(),
            engine,
            install,
            sign_in: with_plan(slot.sign_in.state(), self.inner.usage.plan(engine)),
            models: listing.models,
            default_model: listing.default,
            commands: self.commands(engine),
            usage: self.inner.usage.cached(engine),
            integrity: integrity(engine),
            versions: self.published(engine),
            partial_models: false,
            partial_commands: false,
            accounts: self.pooled_statuses(engine),
            primary_pooling: crate::pool::pooling(&crate::pool::primary_marker(
                &self.inner.layout.pooled_accounts(engine),
            )),
        }
    }

    #[must_use]
    pub fn revision(&self) -> u64 {
        self.inner.revision.load(Ordering::Acquire)
    }

    fn bump_revision(&self) {
        self.inner.revision.fetch_add(1, Ordering::AcqRel);
    }

    pub fn changed(&self, engine: EngineId) {
        self.publish(engine);
    }

    #[must_use]
    pub fn needs_install(&self, engine: EngineId) -> bool {
        matches!(
            lock(&self.slot(engine).install).state(),
            install::State::Absent {} | install::State::Failed { .. }
        )
    }

    pub fn install_state(&self, engine: EngineId) -> InstallState {
        install::view(lock(&self.slot(engine).install).state())
    }

    #[must_use]
    pub fn cached_listing(&self, engine: EngineId) -> CachedListing {
        lock(&self.slot(engine).models)
            .listing
            .clone()
            .unwrap_or_default()
    }

    #[must_use]
    pub fn discovery_state(&self, engine: EngineId) -> artisan_api::DiscoveryState {
        lock(&self.slot(engine).models).discovery.clone()
    }

    #[must_use]
    pub fn sign_in_state(&self, engine: EngineId) -> artisan_api::SignInState {
        with_plan(
            self.slot(engine).sign_in.state(),
            self.inner.usage.plan(engine),
        )
    }

    #[must_use]
    pub fn usage_limits(&self, engine: EngineId) -> Option<artisan_api::UsageLimits> {
        self.inner.usage.cached(engine)
    }

    #[must_use]
    pub fn commands(&self, engine: EngineId) -> Arc<[SlashCommand]> {
        Arc::clone(&lock(&self.slot(engine).commands).all)
    }

    pub fn set_commands(&self, engine: EngineId, commands: Vec<SlashCommand>) {
        if replace_commands(self.slot(engine), engine, commands) {
            self.publish(engine);
        }
    }

    fn published(&self, engine: EngineId) -> Arc<[PublishedVersion]> {
        lock(&self.slot(engine).versions).clone()
    }

    pub async fn list_versions(
        &self,
        engine: EngineId,
    ) -> Result<Arc<[PublishedVersion]>, ListVersionsError> {
        let feed = artifact(engine).map_err(ListVersionsError::NoBuild)?.feed;
        let versions = install::published_versions(&self.inner.http, feed)
            .await
            .map_err(|source| ListVersionsError::Get { engine, source })?;
        let layout = self.inner.layout.clone();
        let published = tokio::task::spawn_blocking(move || {
            let current = layout
                .current(engine)
                .map_err(|source| ListVersionsError::Pointer { engine, source })?;
            Ok(versions
                .into_iter()
                .map(|version| PublishedVersion {
                    installed: layout.executable(engine, &version).is_some(),
                    current: current.as_deref() == Some(version.as_str()),
                    unsupported: !meets_minimum(engine, &version),
                    version,
                })
                .collect::<Arc<[PublishedVersion]>>())
        })
        .await
        .map_err(|source| ListVersionsError::Task { engine, source })??;
        *lock(&self.slot(engine).versions) = published;
        self.publish(engine);
        Ok(self.published(engine))
    }

    fn reconcile_install(&self, engine: EngineId) {
        let (loaded, current) = loaded(&self.inner.layout, engine);
        {
            let mut machine = lock(&self.slot(engine).install);
            if install::settled(machine.state()) {
                machine.handle(&loaded);
            }
        }
        let mut versions = lock(&self.slot(engine).versions);
        for version in Arc::make_mut(&mut *versions).iter_mut() {
            version.installed = self
                .inner
                .layout
                .executable(engine, &version.version)
                .is_some();
            version.current = current.as_deref() == Some(version.version.as_str());
        }
    }

    #[must_use]
    pub fn subscribe(&self) -> broadcast::Receiver<EngineChange> {
        self.inner.statuses.subscribe()
    }

    fn publish(&self, engine: EngineId) {
        self.bump_revision();
        let _no_listeners = self
            .inner
            .statuses
            .send(EngineChange::Full(self.status(engine)));
    }

    fn publish_usage(
        &self,
        engine: EngineId,
        usage: Option<artisan_api::UsageLimits>,
        changed: bool,
    ) {
        if changed {
            self.bump_revision();
        }
        let _no_listeners = self
            .inner
            .statuses
            .send(EngineChange::Usage { engine, usage });
    }

    fn publish_discovery(&self, engine: EngineId, discovery: artisan_api::DiscoveryState) {
        self.bump_revision();
        let _no_listeners = self
            .inner
            .statuses
            .send(EngineChange::Discovery { engine, discovery });
    }

    fn publish_sign_in(&self, engine: EngineId, sign_in: artisan_api::SignInState) {
        self.bump_revision();
        let _no_listeners = self
            .inner
            .statuses
            .send(EngineChange::SignIn { engine, sign_in });
    }

    fn apply(&self, engine: EngineId, event: &Event) {
        lock(&self.slot(engine).install).handle(event);
        if matches!(event, Event::Progress { .. }) {
            self.bump_revision();
            let _no_listeners = self.inner.statuses.send(EngineChange::Install {
                engine,
                install: self.install_state(engine),
            });
        } else {
            self.publish(engine);
        }
    }

    #[must_use]
    pub fn binary(&self, engine: EngineId) -> Option<PathBuf> {
        match self.inner.layout.binary(engine) {
            Ok(binary) => binary,
            Err(error) => {
                tracing::warn!(%engine, error = %diagnostics::chain(&error), "the engine's installed version can't be read");
                None
            }
        }
    }

    pub fn lease(&self, engine: EngineId) -> Option<BinaryLease> {
        let usage = match install::usage_lock(&self.home(engine)) {
            Ok(usage) => usage,
            Err(error) => {
                tracing::warn!(%engine, error = %diagnostics::chain(&error), "the engine's binary could not be leased");
                return None;
            }
        };
        if let Err(error) = fs2::FileExt::lock_shared(&usage) {
            tracing::warn!(%engine, %error, "the engine's binary could not be locked for use");
            return None;
        }
        let path = self.binary(engine)?;
        Some(BinaryLease {
            path,
            usage,
            released: Arc::clone(&self.slot(engine).released),
        })
    }

    #[must_use]
    pub fn home(&self, engine: EngineId) -> PathBuf {
        self.inner.layout.home(engine)
    }

    pub fn validate_version(engine: EngineId, version: &str) -> Result<(), ValidateVersionError> {
        install::check_version(version).map_err(ValidateVersionError::Unusable)?;
        if !meets_minimum(engine, version) {
            return Err(ValidateVersionError::TooOld {
                engine,
                version: version.to_owned(),
                minimum: host_spec(engine).minimum,
            });
        }
        Ok(())
    }

    pub async fn install(&self, engine: EngineId) -> Result<String, InstallError> {
        self.change(engine, Target::Present).await
    }

    pub async fn update(&self, engine: EngineId) -> Result<String, InstallError> {
        self.change(engine, Target::Latest).await
    }

    pub async fn use_version(&self, engine: EngineId, version: &str) -> Result<(), InstallError> {
        self.change(engine, Target::Exact(version.to_owned()))
            .await
            .map(drop)
    }

    pub async fn rollback(&self, engine: EngineId) -> Result<String, InstallError> {
        self.change(engine, Target::Previous).await
    }

    async fn change(&self, engine: EngineId, target: Target) -> Result<String, InstallError> {
        let layout = &self.inner.layout;
        let _lock = match install::lock(layout, engine).await {
            Ok(lock) => lock,
            Err(source) => {
                return self
                    .finish(engine, Err(InstallError::Lock { engine, source }))
                    .await;
            }
        };
        let installed = match layout.installed(engine) {
            Ok(installed) => installed,
            Err(source) => {
                return self
                    .finish(engine, Err(InstallError::Pointer { engine, source }))
                    .await;
            }
        };
        if matches!(target, Target::Present)
            && let Some(current) = installed
        {
            self.apply(
                engine,
                &Event::Loaded {
                    version: Some(current.clone()),
                },
            );
            return Ok(current);
        }
        {
            let mut cache = lock(&self.slot(engine).models);
            cache.generation = cache.generation.wrapping_add(1);
            cache.failure = None;
        }
        let result = async {
            let current = layout
                .installed(engine)
                .map_err(|source| InstallError::Pointer { engine, source })?;
            let selection = match &target {
                Target::Exact(_) | Target::Previous => install::Selection::Pinned,
                Target::Present | Target::Latest => install::Selection::Latest,
            };
            let version = match (target, &current) {
                (Target::Present, Some(current)) => return Ok(current.clone()),
                (Target::Exact(version), _) => version,
                (Target::Previous, _) => layout
                    .previous(engine)
                    .map_err(|source| InstallError::Pointer { engine, source })?
                    .filter(|version| layout.executable(engine, version).is_some())
                    .ok_or(InstallError::NoPrevious { engine })?,
                (Target::Present | Target::Latest, _) => {
                    let feed = artifact(engine).map_err(InstallError::NoBuild)?.feed;
                    install::latest_version(&self.inner.http, feed)
                        .await
                        .map_err(|source| InstallError::Latest { engine, source })?
                }
            };
            Self::validate_version(engine, &version).map_err(InstallError::Version)?;
            if layout.executable(engine, &version).is_some() {
                let switching = self.clone();
                let switching_version = version.clone();
                tokio::task::spawn_blocking(move || {
                    install::select(
                        &switching.inner.layout,
                        engine,
                        &switching_version,
                        selection,
                    )
                })
                .await
                .map_err(|source| InstallError::SwitchTask { engine, source })?
                .map_err(|source| InstallError::Switch {
                    engine,
                    version: version.clone(),
                    source,
                })?;
                return Ok(version);
            }
            let artifact = artifact(engine).map_err(InstallError::NoBuild)?;
            let resolved = install::resolve(&self.inner.http, artifact.feed, &version)
                .await
                .map_err(|source| InstallError::Resolve {
                    engine,
                    version: version.clone(),
                    source,
                })?;
            self.fetch(engine, artifact, &resolved, selection)
                .await
                .map_err(InstallError::Fetch)?;
            Ok(version)
        }
        .await;
        self.finish(engine, result).await
    }

    async fn fetch(
        &self,
        engine: EngineId,
        artifact: Artifact,
        resolved: &Resolved,
        selection: install::Selection,
    ) -> Result<(), install::FetchError> {
        let report = |event: Event| self.apply(engine, &event);
        let staged = install::stage(
            &self.inner.layout,
            &self.inner.http,
            engine,
            artifact,
            resolved,
            &report,
        )
        .await?;
        let layout = self.inner.layout.clone();
        tokio::task::spawn_blocking(move || staged.activate(&layout, selection))
            .await
            .map_err(|source| install::FetchError::Task {
                engine,
                version: resolved.version.clone(),
                source,
            })?
    }

    async fn finish(
        &self,
        engine: EngineId,
        result: Result<String, InstallError>,
    ) -> Result<String, InstallError> {
        match &result {
            Ok(version) => {
                let engines = self.clone();
                if let Err(error) = tokio::task::spawn_blocking(move || {
                    if let Err(error) = install::prune(&engines.inner.layout, engine) {
                        tracing::warn!(%engine, error = %diagnostics::chain(&error), "old engine versions were kept");
                    }
                    engines.reconcile_install(engine);
                })
                .await
                {
                    tracing::warn!(%engine, %error, "pruning and reconciling after an install");
                }
                self.apply(
                    engine,
                    &Event::Done {
                        version: version.clone(),
                    },
                );
                self.models_changed(engine);
            }
            Err(error) => {
                let message = diagnostics::chain(error);
                tracing::warn!(%engine, error = message, "engine install failed");
                self.apply(engine, &Event::Fail { message });
            }
        }
        result
    }

    async fn retry_models(
        &self,
        engine: EngineId,
        host: crate::wsl::Host,
    ) -> Result<Arc<[Model]>, RefreshModelsError> {
        let probe = if self.slot(engine).sign_in.signed_out_claude_on_wsl(host) {
            CommandProbe::AfterModels
        } else {
            CommandProbe::Concurrent
        };
        self.read_models(engine, probe).await
    }

    async fn refresh_models(&self, engine: EngineId) -> Result<Arc<[Model]>, RefreshModelsError> {
        self.read_models(engine, CommandProbe::Concurrent).await
    }

    async fn read_models(
        &self,
        engine: EngineId,
        probe: CommandProbe,
    ) -> Result<Arc<[Model]>, RefreshModelsError> {
        let slot = self.slot(engine);
        let observed = {
            let cache = lock(&slot.models);
            (cache.generation, cache.reads)
        };
        let observed_account = slot.sign_in.context_generation();
        let _reading = slot.model_reading.lock().await;
        if let Some(cached) = slot
            .sign_in
            .with_context(observed_account, || {
                let cache = lock(&slot.models);
                (cache.generation == observed.0 && cache.reads != observed.1).then(|| {
                    cache.failure.as_ref().map_or_else(
                        || {
                            Ok(cache
                                .listing
                                .as_ref()
                                .map_or_default(|listing| Arc::clone(&listing.models)))
                        },
                        |failure| {
                            Err(RefreshModelsError {
                                engine,
                                source: Arc::clone(&failure.error),
                            })
                        },
                    )
                })
            })
            .flatten()
        {
            return cached;
        }
        let account = slot.sign_in.context_generation();
        let generation = lock(&slot.models).generation;
        let last_success_at = lock(&slot.models).discovery.last_success_at();
        let refreshing = artisan_api::DiscoveryState::Refreshing { last_success_at };
        lock(&slot.models).discovery = refreshing.clone();
        self.publish_discovery(engine, refreshing);
        let lease = self.lease(engine);
        let binary = lease.as_ref().map(|lease| lease.path().to_owned());
        let home = self.home(engine);
        let env = crate::engines::environment(engine, binary.as_deref(), &home);
        let program = Program {
            binary: binary.as_deref(),
            env: &env,
            home: &home,
        };
        let result = catalog::list(engine, program, &self.inner.http, probe).await;
        let same_binary = self.binary(engine) == binary;
        let committed = slot.sign_in.with_context(account, || {
            commit_model_refresh(slot, engine, same_binary, generation, result)
        });
        committed.flatten().map_or_else(
            || Ok(Arc::from([])),
            |outcome| {
                if let Some(discovery) = outcome.discovery_only {
                    self.publish_discovery(engine, discovery);
                } else {
                    self.publish(engine);
                }
                outcome.result
            },
        )
    }

    fn discovery_retry_at(&self, engine: EngineId) -> Option<tokio::time::Instant> {
        let retry_at = lock(&self.slot(engine).models)
            .failure
            .as_ref()
            .map(|failure| failure.retry_at)?;
        self.binary(engine).is_some().then_some(retry_at)
    }

    fn claim_due_discovery_retry(&self, engine: EngineId, now: tokio::time::Instant) -> bool {
        if self.binary(engine).is_none() {
            return false;
        }
        let mut cache = lock(&self.slot(engine).models);
        match cache.failure.as_mut() {
            Some(failure) if failure.retry_at <= now => {
                failure.retry_at = now + discovery_retry_delay(failure.attempts);
                true
            }
            Some(_) | None => false,
        }
    }

    fn invalidate_models(&self, engine: EngineId) {
        let mut cache = lock(&self.slot(engine).models);
        cache.generation = cache.generation.wrapping_add(1);
        cache.listing = None;
        cache.failure = None;
        cache.discovery = artisan_api::DiscoveryState::Unknown;
    }

    fn models_changed(&self, engine: EngineId) {
        self.invalidate_models(engine);
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let engines = self.clone();
        runtime.spawn(async move {
            if let Err(error) = engines.refresh_models(engine).await {
                tracing::debug!(%engine, error = diagnostics::chain(&error), "model refresh after install failed");
            }
        });
    }
}

struct ModelRefreshOutcome {
    result: Result<Arc<[Model]>, RefreshModelsError>,
    discovery_only: Option<artisan_api::DiscoveryState>,
}

fn replace_commands(slot: &Slot, engine: EngineId, commands: Vec<SlashCommand>) -> bool {
    let commands = crate::commands::reported(commands);
    lock(&slot.commands).replace(engine, commands)
}

fn commit_model_refresh(
    slot: &Slot,
    engine: EngineId,
    same_binary: bool,
    generation: u64,
    result: Result<Listing, catalog::ListModelsError>,
) -> Option<ModelRefreshOutcome> {
    let mut cache = lock(&slot.models);
    if !same_binary || cache.generation != generation {
        return None;
    }
    cache.reads += 1;
    match result {
        Ok(mut listing) => {
            let commands_changed = listing
                .commands
                .take()
                .is_some_and(|commands| replace_commands(slot, engine, commands));
            let listing = CachedListing::from(listing);
            let listing_changed = cache.listing.as_ref().is_none_or(|previous| {
                previous.models != listing.models || previous.default != listing.default
            });
            let models = Arc::clone(&listing.models);
            let discovery = artisan_api::DiscoveryState::Fresh {
                observed_at: artisan_api::now(),
            };
            cache.failure = None;
            cache.discovery = discovery.clone();
            cache.listing = Some(listing);
            let discovery_only = (!(listing_changed || commands_changed)).then_some(discovery);
            Some(ModelRefreshOutcome {
                result: Ok(models),
                discovery_only,
            })
        }
        Err(error) => {
            let error = Arc::new(error);
            let discovery = cache.discovery.failed(&diagnostics::chain(&*error));
            cache.discovery = discovery.clone();
            let attempts = cache
                .failure
                .as_ref()
                .map_or(1, |failure| failure.attempts.saturating_add(1));
            cache.failure = Some(DiscoveryFailure {
                error: Arc::clone(&error),
                attempts,
                retry_at: tokio::time::Instant::now() + discovery_retry_delay(attempts),
            });
            Some(ModelRefreshOutcome {
                result: Err(RefreshModelsError {
                    engine,
                    source: error,
                }),
                discovery_only: Some(discovery),
            })
        }
    }
}

fn integrity(engine: EngineId) -> Option<Integrity> {
    Some(match host_spec(engine).artifact?.feed {
        Feed::Claude { .. } => Integrity::VendorSha256,
        Feed::Antigravity { .. } => Integrity::VendorSha512,
        Feed::Npm { .. } => Integrity::NpmSha512,
    })
}

fn artifact(engine: EngineId) -> Result<Artifact, NoBuild> {
    host_spec(engine).artifact.ok_or(NoBuild { engine })
}

#[cfg(test)]
#[cfg(unix)]
#[path = "../tests/manager/context.rs"]
mod context_tests;

#[cfg(test)]
#[path = "../tests/manager/snapshot.rs"]
mod snapshot_tests;

#[cfg(test)]
#[path = "../tests/manager/lease_release.rs"]
mod lease_release_tests;

#[cfg(test)]
#[path = "../tests/manager/install.rs"]
mod install_resolved;

fn with_plan(
    sign_in: artisan_api::SignInState,
    plan: Option<artisan_api::PlanReading>,
) -> artisan_api::SignInState {
    match (sign_in, plan) {
        (artisan_api::SignInState::SignedIn { account, .. }, Some(plan)) => {
            artisan_api::SignInState::SignedIn {
                account,
                plan: Some(plan),
            }
        }
        (sign_in, _) => sign_in,
    }
}
