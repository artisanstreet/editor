use crate::events;
use crate::query::Query;
use crate::repository::{Icon, IconSource};
use artisan_api::{
    Answer, ApiError, BlobHash, BlobRef, ContentId, CreateProject, CreateThread, DirEntry,
    DirListing, EngineId, EngineStatus, ErrorCode, ImageSize, Item, ItemId, ItemsPage, ItemsQuery,
    PairRequest, PairResponse, Project, ProjectId, SendMessage, State, Thread, ThreadId,
    UpdateThread,
};
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Extension, Path, Request, State as AppState};
use axum::http::{StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, patch, post, put};
use axum::{Json, Router};
use forge_runs::Hub;
use forge_runs::failure as wire;
use forge_store::ImageVariant;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Arc;
use tower_http::CompressionLevel;
use tower_http::compression::CompressionLayer;
use tower_http::compression::predicate::{NotForContentType, Predicate, SizeAbove};
use tracing::Instrument as _;

#[derive(Clone)]
pub(crate) struct App {
    pub hub: Hub,
    pub forge_version: String,
    pub shutdown: tokio_util::sync::CancellationToken,
    pub tasks: tokio_util::task::TaskTracker,
    pub repositories: Arc<crate::repository::Repositories>,
    pub icons: Arc<crate::repository::Icons>,
    pub pair_limiter: Arc<PairLimiter>,
    pub folders: Arc<crate::folders::Sessions>,
    pub browsers: forge_browser::Broker,
    pub updates: Arc<crate::update::Updates>,
    pub settled: Arc<events::SettledThreads>,
    pub desktop: Arc<crate::desktop::place::Desktop>,
    pub computers: forge_computer::Computers,
    pub machines: forge_mcp::machines::Machines,
}

#[derive(Clone)]
pub(crate) struct Client {
    pub certificate: forge_store::DeviceCertificate,
    pub peer: std::net::IpAddr,
}

const PAIR_WINDOW: std::time::Duration = std::time::Duration::from_secs(60);
const PAIR_PER_PEER: usize = 5;
const PAIR_GLOBAL: usize = 20;
const PAIR_MAX_PEERS: usize = 1024;

#[derive(Default)]
pub(crate) struct PairLimiter {
    state: std::sync::Mutex<PairAttempts>,
}

#[derive(Default)]
struct PairAttempts {
    global: std::collections::VecDeque<std::time::Instant>,
    by_peer:
        std::collections::HashMap<std::net::IpAddr, std::collections::VecDeque<std::time::Instant>>,
}

impl PairLimiter {
    fn admit(&self, peer: std::net::IpAddr) -> bool {
        self.admit_at(peer, std::time::Instant::now())
    }

    fn admit_at(&self, peer: std::net::IpAddr, now: std::time::Instant) -> bool {
        let peer = crate::handshakes::network_of(peer);
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        while state
            .global
            .front()
            .is_some_and(|at| now.saturating_duration_since(*at) >= PAIR_WINDOW)
        {
            state.global.pop_front();
        }
        if state.global.len() >= PAIR_GLOBAL {
            return false;
        }
        if state.by_peer.len() >= PAIR_MAX_PEERS && !state.by_peer.contains_key(&peer) {
            state.by_peer.retain(|_, attempts| {
                attempts.retain(|at| now.saturating_duration_since(*at) < PAIR_WINDOW);
                !attempts.is_empty()
            });
            if state.by_peer.len() >= PAIR_MAX_PEERS {
                return false;
            }
        }
        let attempts = state.by_peer.entry(peer).or_default();
        while attempts
            .front()
            .is_some_and(|at| now.saturating_duration_since(*at) >= PAIR_WINDOW)
        {
            attempts.pop_front();
        }
        if attempts.len() >= PAIR_PER_PEER {
            return false;
        }
        attempts.push_back(now);
        state.global.push_back(now);
        true
    }
}

#[derive(Clone)]
pub(crate) struct TunnelAuth {
    pub(crate) account: String,
}

const PAIR_BODY_BYTES: usize = 4 * 1024;

pub(crate) fn router(app: App) -> Router {
    let authorized = Router::new()
        .route("/state", get(state))
        .merge(desktop_routes())
        .route("/database-rollback", delete(dismiss_database_rollback))
        .route("/events", get(events::stream))
        .route("/projects", post(create_project))
        .route("/projects/{id}", delete(remove_project))
        .route("/projects/{id}/icon", get(project_icon))
        .route("/projects/{id}/repository", get(project_repository))
        .route("/threads", post(create_thread).get(threads_page))
        .route("/search/text", get(text_search))
        .route("/threads/{id}", patch(update_thread).get(thread))
        .route("/threads/{id}/settle", post(settle_thread))
        .route("/threads/{id}/unread", post(mark_unread))
        .route("/threads/{id}/items", get(items))
        .route("/threads/{id}/transcript", get(transcript))
        .route("/threads/{id}/work", get(work))
        .route("/threads/{id}/agents/{agent}/items", get(agent_items))
        .route("/threads/{id}/inspector", get(inspector))
        .route("/threads/{id}/resource", get(resource))
        .route("/threads/{id}/messages", post(send_message))
        .merge(queue_routes())
        .route("/threads/{id}/peer-messages", post(send_from_peer))
        .route("/threads/{id}/read", post(read_for_peer))
        .route("/threads/{id}/read-item", post(read_item_for_peer))
        .route("/threads/{id}/agent-watch", post(watch_for_peer))
        .route("/threads/{id}/cancel", post(cancel))
        .route("/threads/{id}/restarts/{run}/{due}", delete(cancel_restart))
        .route("/threads/{id}/continue", post(continue_turn))
        .route("/threads/{id}/goal/clear", post(clear_goal))
        .route("/items/{id}/answer", post(answer))
        .route("/editor/calls/{id}", post(editor_reply))
        .route("/items/{id}", get(item))
        .route("/content/{id}", get(content_range))
        .route("/content/{id}/index", get(source_index))
        .route("/content/{id}/records", get(collection_range))
        .route("/settings/{key}", put(set_setting))
        .merge(daemon_routes())
        .merge(browser_routes())
        .merge(mcp_routes())
        .route("/engines/{engine}/default-model", put(set_default_model))
        .route("/engines/{engine}/default-access", put(set_default_engine))
        .route("/engines/{engine}/model-config", put(set_model_config))
        .route("/engines/{engine}/model-groups", put(set_model_group))
        .route("/drafts/{scope}", get(draft).put(set_draft))
        .route("/blobs", put(put_blob))
        .route("/blobs/{hash}", get(get_blob))
        .route("/uploads", put(put_upload))
        .route("/engines", get(engines))
        .route("/usage/tokens", get(token_history))
        .route(
            "/engines/{engine}/commands",
            get(engine_commands).post(engine_action),
        )
        .route("/skills", get(crate::extensions::skills))
        .route("/skills/catalog", get(crate::extensions::catalog))
        .route(
            "/skills/{id}/{action}",
            post(crate::extensions::skill_action),
        )
        .route(
            "/marketplace/search",
            get(crate::extensions::marketplace_search),
        )
        .route(
            "/marketplace/install",
            post(crate::extensions::marketplace_install),
        )
        .route(
            "/prompt",
            get(crate::extensions::prompt).put(crate::extensions::save_prompt),
        )
        .route("/prompt/resolve", post(crate::extensions::resolve_prompt))
        .merge(crate::folders::routes())
        .merge(crate::memories::routes())
        .route("/fs/list", get(list_dir))
        .route(artisan_api::UPDATE_PATH, post(crate::update::start))
        .layer(middleware::from_fn_with_state(app.clone(), authorize));
    Router::new()
        .route(
            "/pair",
            post(pair).layer(DefaultBodyLimit::max(PAIR_BODY_BYTES)),
        )
        .merge(authorized)
        .layer(DefaultBodyLimit::max(forge_store::MAX_BLOB_BYTES + 1024))
        .layer(compression())
        .layer(middleware::from_fn(log_internal))
        .with_state(app)
}

fn mcp_routes() -> Router<App> {
    Router::new()
        .route("/mcp", patch(mutate_mcp))
        .route(
            "/mcp/sign-in/start",
            post(crate::extensions::mcp_sign_in_start),
        )
        .route(
            "/mcp/sign-in/finish",
            post(crate::extensions::mcp_sign_in_finish),
        )
        .route(
            "/mcp/sign-in/cancel",
            post(crate::extensions::mcp_sign_in_cancel),
        )
        .route("/mcp/sign-out", post(crate::extensions::mcp_sign_out))
}

fn queue_routes() -> Router<App> {
    Router::new()
        .route("/threads/{id}/queue", post(queue_message))
        .route(
            "/threads/{id}/queue/{item}",
            get(queued_message)
                .patch(change_queued)
                .delete(remove_queued),
        )
}

fn desktop_routes() -> Router<App> {
    Router::new()
        .route(
            "/desktop",
            post(crate::desktop::handle).layer(DefaultBodyLimit::max(65536)),
        )
        .route(
            artisan_api::desktop::shared::SESSION_PATH,
            post(crate::desktop::session::handle)
                .layer(DefaultBodyLimit::max(crate::desktop::session::BODY_LIMIT)),
        )
        .merge(crate::desktop::computer::routes())
}

fn daemon_routes() -> Router<App> {
    Router::new()
        .route("/daemon", post(manage_daemon))
        .route("/daemon/projects", get(daemon_projects))
        .route("/daemon/tasks", post(daemon_task))
}

fn browser_routes() -> Router<App> {
    Router::new()
        .route("/browsers", get(browsers_for_peer))
        .route("/browsers/calls", post(browse_for_peer))
        .route(
            "/browsers/calls/{id}",
            get(browsing_for_peer).delete(stop_browsing_for_peer),
        )
        .route("/pair/retire", post(retire_certificate))
        .route("/browsers/pair", post(pair_browser))
        .route("/browsers/{id}", delete(remove_browser))
}

fn compression() -> CompressionLayer<impl Predicate> {
    CompressionLayer::new()
        .quality(CompressionLevel::Fastest)
        .compress_when(
            SizeAbove::new(256)
                .and(NotForContentType::IMAGES)
                .and(NotForContentType::SSE)
                .and(NotForContentType::GRPC)
                .and(NotForContentType::const_new(
                    crate::desktop::session::CONTENT_TYPE,
                )),
        )
}

async fn authorize(
    AppState(app): AppState<App>,
    client: Option<Extension<Client>>,
    tunnel: Option<Extension<TunnelAuth>>,
    mut request: Request,
    next: Next,
) -> Response {
    if let Some(Extension(tunnel)) = tunnel {
        request
            .extensions_mut()
            .insert(artisan_api::DeviceId(format!("tunnel-{}", tunnel.account)));
        return next.run(request).await;
    }
    let Some(Extension(client)) = client else {
        return Failure::from(Unauthorized::NoCertificate).into_response();
    };
    match app.hub.store().is_authorized(&client.certificate).await {
        Ok(Some(device)) => {
            request.extensions_mut().insert(device);
            next.run(request).await
        }
        Ok(None) => Failure::from(Unauthorized::NotPaired).into_response(),
        Err(failure) => Failure::from(failure).into_response(),
    }
}

const fn status(code: ErrorCode) -> StatusCode {
    match code {
        ErrorCode::NotFound => StatusCode::NOT_FOUND,
        ErrorCode::BadRequest => StatusCode::BAD_REQUEST,
        ErrorCode::Conflict | ErrorCode::VersionMismatch => StatusCode::CONFLICT,
        ErrorCode::Unauthorized => StatusCode::UNAUTHORIZED,
        ErrorCode::EngineUnavailable => StatusCode::SERVICE_UNAVAILABLE,
        ErrorCode::Internal => StatusCode::INTERNAL_SERVER_ERROR,
    }
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum Missing {
    #[error("thread {0} not found")]
    Thread(ThreadId),
    #[error("project {0} not found")]
    Project(ProjectId),
    #[error("item {0} not found")]
    Item(ItemId),
    #[error("message {0} is not queued")]
    Queued(ItemId),
    #[error("agent {0} not found")]
    Agent(ItemId),
    #[error("agent {agent} in thread {thread} not found")]
    AgentInThread { thread: ThreadId, agent: ItemId },
    #[error("text source {0} not found")]
    TextSource(ContentId),
    #[error("canonical collection {0} not found")]
    Collection(ContentId),
    #[error("blob {0} not found")]
    Blob(BlobHash),
}

impl Missing {
    fn wire(&self) -> artisan_api::Failure {
        use artisan_api::{AgentFailure, Failure, ProjectFailure, ResourceFailure, ThreadFailure};
        match self {
            Self::Thread(thread) => Failure::Thread(ThreadFailure::NotFound {
                thread: thread.clone(),
            }),
            Self::Project(project) => Failure::Project(ProjectFailure::NotFound {
                project: project.clone(),
            }),
            Self::Item(item) => Failure::Thread(ThreadFailure::ItemNotFound { item: item.clone() }),
            Self::Queued(item) => {
                Failure::Run(artisan_api::RunFailure::NotQueued { item: item.clone() })
            }
            Self::Agent(agent) => Failure::Agent(AgentFailure::NotFound {
                agent: agent.clone(),
            }),
            Self::AgentInThread { thread, agent } => Failure::Agent(AgentFailure::NotInThread {
                thread: thread.clone(),
                agent: agent.clone(),
            }),
            Self::TextSource(content) | Self::Collection(content) => {
                Failure::Resource(ResourceFailure::ContentNotFound {
                    content: content.clone(),
                })
            }
            Self::Blob(blob) => {
                Failure::Resource(ResourceFailure::BlobNotFound { blob: blob.clone() })
            }
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum Rejected {
    #[error("read the parameters of the address")]
    Query(#[source] axum::extract::rejection::QueryRejection),
    #[error("{path} is not a directory on this host")]
    NotADirectory { path: String },
    #[error("invalid source identity or range limit for {content}")]
    ContentQuery { content: ContentId },
    #[error("invalid collection identity or range limit for {content}")]
    CollectionQuery { content: ContentId },
    #[error(transparent)]
    SettingValue(#[from] artisan_api::SettingValueError),
    #[error("setting {key} is not one clients can change")]
    UnknownSetting { key: String },
    #[error("setting {key} is saved through {route}")]
    OwnRoute { key: String, route: &'static str },
    #[error("{engine} model {model} is unavailable")]
    ModelUnavailable { engine: EngineId, model: String },
    #[error("config for {sent} sent to {engine}")]
    ConfigEngine { engine: EngineId, sent: EngineId },
    #[error("the {engine} config names no model")]
    ConfigWithoutModel { engine: EngineId },
    #[error("invalid API key input for {engine}")]
    ApiKeyInvalid { engine: EngineId },
    #[error("host home directory unavailable; provide a path")]
    NoHome,
}

impl Rejected {
    fn wire(&self) -> artisan_api::Failure {
        use artisan_api::{
            EngineFailure, Failure, ProjectFailure, ResourceFailure, SettingFailure,
            SettingValueError as Value,
        };
        match self {
            Self::Query(rejection) => Failure::Resource(ResourceFailure::InvalidQuery {
                detail: std::error::Error::source(rejection)
                    .map_or_else(|| rejection.body_text(), diagnostics::chain),
            }),
            Self::NotADirectory { path } => {
                Failure::Project(ProjectFailure::NotADirectory { path: path.clone() })
            }
            Self::ContentQuery { content } | Self::CollectionQuery { content } => {
                Failure::Resource(ResourceFailure::InvalidContent {
                    content: content.clone(),
                })
            }
            Self::SettingValue(
                error @ (Value::NotBool { key }
                | Value::Daemon { key, .. }
                | Value::NotSystemSwitch { key }
                | Value::NotText { key, .. }
                | Value::InvalidSubagentLimit { key, .. }
                | Value::NotAChoice { key, .. }
                | Value::NotAnOption { key, .. }
                | Value::RemoteDesktops { key, .. }
                | Value::ModelCustomizations { key, .. }),
            ) => Failure::Setting(SettingFailure::InvalidValue {
                key: (*key).to_owned(),
                detail: diagnostics::chain(error),
            }),
            Self::UnknownSetting { key } => {
                Failure::Setting(SettingFailure::Unknown { key: key.clone() })
            }
            Self::OwnRoute { key, route } => Failure::Setting(SettingFailure::OwnRoute {
                key: key.clone(),
                route: (*route).to_owned(),
            }),
            Self::ModelUnavailable { engine, model } => {
                Failure::Setting(SettingFailure::ModelUnavailable {
                    engine: *engine,
                    model: model.clone(),
                })
            }
            Self::ConfigEngine { engine, sent } => Failure::Setting(SettingFailure::ConfigEngine {
                engine: *engine,
                sent: *sent,
            }),
            Self::ConfigWithoutModel { engine } => {
                Failure::Setting(SettingFailure::ConfigWithoutModel { engine: *engine })
            }
            Self::ApiKeyInvalid { engine } => {
                Failure::Engine(EngineFailure::ApiKeyInvalid { engine: *engine })
            }
            Self::NoHome => Failure::Resource(ResourceFailure::NoHome),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum Unauthorized {
    #[error("the connection carries no client certificate")]
    NoCertificate,
    #[error("this device is not paired with Forge")]
    NotPaired,
    #[error("that pairing code is wrong or expired")]
    PairCode,
}

impl Unauthorized {
    const fn wire(&self) -> artisan_api::Failure {
        use artisan_api::{AuthFailure, Failure};
        Failure::Auth(match self {
            Self::NoCertificate => AuthFailure::NoCertificate,
            Self::NotPaired => AuthFailure::NotPaired,
            Self::PairCode => AuthFailure::PairCode,
        })
    }
}

const LISTING_ENTRIES: usize = 32_768;
const LISTING_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub(crate) enum ListDirectoryError {
    #[error("wait for a directory listing slot")]
    Slot(#[source] tokio::sync::AcquireError),
    #[error("run the listing of {}", path.display())]
    Task {
        path: PathBuf,
        #[source]
        source: tokio::task::JoinError,
    },
    #[error("list {}", path.display())]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("read an entry in {}", path.display())]
    Entry {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("inspect {entry}")]
    Inspect {
        entry: String,
        #[source]
        source: std::io::Error,
    },
    #[error("the listing of {} exceeds {LISTING_ENTRIES} entries", path.display())]
    TooManyEntries { path: PathBuf },
    #[error("the listing of {} exceeds {LISTING_BYTES} bytes", path.display())]
    TooManyBytes { path: PathBuf },
}

impl ListDirectoryError {
    fn wire(&self) -> artisan_api::Failure {
        use artisan_api::{Failure, Limited, ResourceFailure};
        match self {
            Self::Slot(_) | Self::Task { .. } => Failure::Internal,
            Self::Read { path, .. } | Self::Entry { path, .. } => {
                Failure::Resource(ResourceFailure::Unlistable {
                    path: path.display().to_string(),
                })
            }
            Self::Inspect { entry, .. } => Failure::Resource(ResourceFailure::Unlistable {
                path: entry.clone(),
            }),
            Self::TooManyEntries { .. } => Failure::Resource(ResourceFailure::TooLarge {
                subject: Limited::Listing,
                actual: None,
                limit: u64::try_from(LISTING_ENTRIES)
                    .expect("invariant: the listing entry limit fits in u64"),
            }),
            Self::TooManyBytes { .. } => Failure::Resource(ResourceFailure::TooLarge {
                subject: Limited::ListingBytes,
                actual: None,
                limit: u64::try_from(LISTING_BYTES)
                    .expect("invariant: the listing byte limit fits in u64"),
            }),
        }
    }
}

#[derive(Debug, thiserror::Error)]
#[error("receive an uploaded blob")]
pub(crate) struct ReceiveBlobError(#[source] axum::Error);

#[derive(Debug, thiserror::Error)]
#[error("read blob {hash} at {}", path.display())]
pub(crate) struct ReadBlobError {
    hash: BlobHash,
    path: PathBuf,
    #[source]
    source: std::io::Error,
}

#[derive(Debug, thiserror::Error)]
#[error("read resource {path}")]
pub(crate) struct ReadResourceError {
    path: String,
    #[source]
    source: forge_runs::resources::ResourceError,
}

fn engines_failure(engine: EngineId, kind: EngineKind<'_>) -> artisan_api::Failure {
    use artisan_api::{EngineFailure, Failure};
    Failure::Engine(match kind {
        EngineKind::NotInstalled => EngineFailure::NotInstalled { engine },
        EngineKind::NoBuild => EngineFailure::NoBuild { engine },
        EngineKind::Versions(detail) => EngineFailure::Versions { engine, detail },
        EngineKind::NoSignIn => EngineFailure::NoSignIn { engine },
        EngineKind::SignInClosed => EngineFailure::SignInClosed { engine },
        EngineKind::Unusable(version) => EngineFailure::UnusableVersion {
            engine,
            version: version.to_owned(),
        },
    })
}

enum EngineKind<'a> {
    NotInstalled,
    NoBuild,
    Versions(String),
    NoSignIn,
    SignInClosed,
    Unusable(&'a str),
}

fn validate_version(
    error: &forge_engines::ValidateVersionError,
    engine: EngineId,
) -> artisan_api::Failure {
    use forge_engines::ValidateVersionError as Validate;
    match error {
        Validate::Unusable(unusable) => {
            engines_failure(engine, EngineKind::Unusable(&unusable.version))
        }
        Validate::TooOld {
            engine,
            version,
            minimum,
        } => artisan_api::Failure::Engine(artisan_api::EngineFailure::VersionTooOld {
            engine: *engine,
            version: version.clone(),
            minimum: (*minimum).to_owned(),
        }),
    }
}

fn submit_code(error: &forge_engines::SubmitCodeError) -> artisan_api::Failure {
    use forge_engines::SubmitCodeError as Submit;
    match error {
        Submit::NoSignIn { engine } => engines_failure(*engine, EngineKind::NoSignIn),
        Submit::Closed { engine } => engines_failure(*engine, EngineKind::SignInClosed),
        Submit::Write { .. } => artisan_api::Failure::Internal,
    }
}

fn unknown_account(error: &forge_engines::UnknownAccount) -> artisan_api::Failure {
    artisan_api::Failure::Engine(artisan_api::EngineFailure::UnknownAccount {
        engine: error.engine,
        account: error.account.clone(),
    })
}

fn add_account_failure(error: &forge_engines::AddAccountError) -> artisan_api::Failure {
    use forge_engines::AddAccountError as Add;
    match error {
        Add::Unpooled { engine } => {
            artisan_api::Failure::Engine(artisan_api::EngineFailure::AccountsUnpooled {
                engine: *engine,
            })
        }
        Add::NotInstalled(missing) => engines_failure(missing.engine, EngineKind::NotInstalled),
        Add::Create(cause) => {
            artisan_api::Failure::Engine(artisan_api::EngineFailure::AccountSetup {
                engine: cause.engine(),
                detail: diagnostics::chain(cause),
            })
        }
    }
}

fn pooled_login_code_failure(error: &forge_engines::PooledLoginCodeError) -> artisan_api::Failure {
    use forge_engines::PooledLoginCodeError as Code;
    match error {
        Code::Unknown(unknown) => unknown_account(unknown),
        Code::Submit { source, .. } => submit_code(source),
    }
}

fn set_pooling_failure(error: &forge_engines::SetPoolingError) -> artisan_api::Failure {
    match error {
        forge_engines::SetPoolingError::Unknown(unknown) => unknown_account(unknown),
        forge_engines::SetPoolingError::Mark(_) => artisan_api::Failure::Internal,
    }
}

fn remove_account_failure(error: &forge_engines::RemoveAccountError) -> artisan_api::Failure {
    use forge_engines::RemoveAccountError as Remove;
    match error {
        Remove::Unknown(unknown) => unknown_account(unknown),
        Remove::Retire(_) | Remove::Key(_) => artisan_api::Failure::Internal,
    }
}

fn list_versions(error: &forge_engines::ListVersionsError) -> artisan_api::Failure {
    use forge_engines::ListVersionsError as List;
    match error {
        List::NoBuild(no_build) => engines_failure(no_build.engine, EngineKind::NoBuild),
        List::Get { engine, source } => {
            engines_failure(*engine, EngineKind::Versions(diagnostics::chain(source)))
        }
        List::Pointer { engine, source } => {
            engines_failure(*engine, EngineKind::Versions(diagnostics::chain(source)))
        }
        List::Task { .. } => artisan_api::Failure::Internal,
    }
}

const fn internal<E>(_: &E) -> artisan_api::Failure {
    artisan_api::Failure::Internal
}

macro_rules! route_errors {
    ($($variant:ident($error:ty) => $wire:expr,)*) => {
        #[derive(Debug, thiserror::Error)]
        pub(crate) enum RouteError {
            $(
                #[error(transparent)]
                $variant(#[from] $error),
            )*
        }

        impl RouteError {
            fn wire(&self) -> artisan_api::Failure {
                match self {
                    $(Self::$variant(error) => {
                        let wire: fn(&$error) -> artisan_api::Failure = $wire;
                        wire(error)
                    })*
                }
            }
        }

        $(
            impl From<$error> for Failure {
                fn from(error: $error) -> Self {
                    Self::new(RouteError::$variant(error))
                }
            }
        )*
    };
}

route_errors! {
    Missing(Missing) => Missing::wire,
    ManageDaemon(forge_runs::daemon::ManageError) => internal,
    DelegateDaemon(forge_runs::daemon::DelegateError) => internal,
    Rejected(Rejected) => Rejected::wire,
    Unauthorized(Unauthorized) => Unauthorized::wire,
    ListDirectory(ListDirectoryError) => ListDirectoryError::wire,
    ReadBlob(ReadBlobError) => internal,
    ReceiveBlob(ReceiveBlobError) => |_| artisan_api::Failure::Resource(artisan_api::ResourceFailure::UploadInterrupted),
    ReadResource(ReadResourceError) => |error| error.source.wire(&error.path),
    BlobVariant(forge_store::BlobVariantError) => internal,
    ImageVariant(forge_store::ImageVariantError) => internal,
    Authorize(forge_store::AuthorizeError) => internal,
    Unpark(forge_store::UnparkError) => internal,
    DismissRollback(forge_store::DismissRollbackError) => internal,
    CreateProject(forge_store::CreateProjectError) => |error| wire::create_project(&error.cause),
    CreateThread(forge_store::CreateThreadError) => wire::create_thread,
    Inspector(forge_store::InspectorError) => |error| wire::content(&error.cause),
    MarkUnread(forge_store::MarkUnreadError) => |error| wire::write(&error.cause),
    PairDevice(forge_store::PairDeviceError) => internal,
    Certificate(forge_store::CertificateError) => |_| artisan_api::Failure::Auth(artisan_api::AuthFailure::NoCertificate),
    RevokeDevice(forge_store::RevokeDeviceError) => internal,
    PutBlob(forge_store::PutBlobError) => |error| wire::blob(&error.cause),
    StoreUpload(forge_store::StoreUploadError) => wire::upload,
    ReadDraft(forge_store::ReadDraftError) => internal,
    ReadItem(forge_store::ReadItemError) => internal,
    ReadProject(forge_store::ReadProjectError) => internal,
    ReadProjects(forge_store::ReadProjectsError) => internal,
    ReadThread(forge_store::ReadThreadError) => internal,
    RemoveProject(forge_store::RemoveProjectError) => internal,
    SetDefaultEngine(forge_store::SetDefaultEngineError) => |error| wire::setting(&error.cause),
    SetDefaultModel(forge_store::SetDefaultModelError) => |error| wire::setting(&error.cause),
    SetDraft(forge_store::SetDraftError) => |error| wire::draft(&error.scope, &error.cause),
    SetModelConfig(forge_store::SetModelConfigError) => |error| wire::setting(&error.cause),
    SetModelGroup(forge_store::SetModelGroupError) => |error| wire::write(&error.cause),
    SetSetting(forge_store::SetSettingError) => |error| wire::setting(&error.cause),
    SettleThread(forge_store::SettleThreadError) => |error| wire::write(&error.cause),
    State(forge_store::StateError) => internal,
    TokenHistory(forge_store::TokenHistoryError) => internal,
    TextSearch(forge_store::TextSearchError) => internal,
    AgentPage(forge_store::AgentPageError) => internal,
    TranscriptPage(forge_store::TranscriptPageError) => internal,
    TranscriptRows(forge_store::TranscriptRowsError) => internal,
    WorkPage(forge_store::WorkPageError) => internal,
    ThreadsPage(forge_store::ThreadsPageError) => |error| wire::threads_page(&error.cause),
    ContentRange(forge_store::ContentRangeError) => |error| wire::content(&error.cause),
    CollectionRange(forge_store::CollectionRangeError) => |error| wire::content(&error.cause),
    SourceIndex(forge_store::SourceIndexPageError) => |error| wire::source_index(&error.cause),
    MutateMcp(forge_store::MutateMcpError) => |error| wire::setting(&error.cause),
    AdoptSkill(forge_runs::AdoptSkillError) => forge_runs::AdoptSkillError::wire,
    DiscardSkill(forge_runs::DiscardSkillError) => forge_runs::DiscardSkillError::wire,
    EnabledSkills(forge_runs::EnabledSkillsError) => forge_runs::EnabledSkillsError::wire,
    GlobalPrompt(forge_runs::GlobalPromptError) => forge_runs::GlobalPromptError::wire,
    MarketplaceInstall(forge_runs::MarketplaceInstallError) => forge_runs::MarketplaceInstallError::wire,
    MarketplaceSearch(forge_runs::MarketplaceSearchError) => forge_runs::MarketplaceSearchError::wire,
    ResolveGlobalPrompt(forge_runs::ResolveGlobalPromptError) => forge_runs::ResolveGlobalPromptError::wire,
    SaveGlobalPrompt(forge_runs::SaveGlobalPromptError) => forge_runs::SaveGlobalPromptError::wire,
    SetSkillEnabled(forge_runs::SetSkillEnabledError) => forge_runs::SetSkillEnabledError::wire,
    SkillCatalog(forge_runs::SkillCatalogError) => forge_runs::SkillCatalogError::wire,
    McpStore(forge_runs::McpStoreError) => forge_runs::McpStoreError::wire,
    McpSignInStart(forge_runs::McpSignInStartError) => forge_runs::McpSignInStartError::wire,
    McpSignInFinish(forge_runs::McpSignInFinishError) => forge_runs::McpSignInFinishError::wire,
    ReadQueued(forge_store::ReadQueuedError) => internal,
    ChangeQueued(forge_store::ChangeQueuedError) => |error| wire::input(&error.cause),
    RemoveQueued(forge_store::RemoveQueuedError) => |error| wire::input(&error.cause),
    Send(forge_runs::SendError) => forge_runs::SendError::wire,
    SendFromPeer(forge_runs::SendFromPeerError) => forge_runs::SendFromPeerError::wire,
    ReadForPeer(forge_mcp::CallToolError) => internal,
    ReadItemForPeer(forge_mcp::ReadItemError) => forge_mcp::ReadItemError::wire,
    WatchForPeer(forge_runs::WatchThreadError) => forge_runs::WatchThreadError::wire,
    Answer(forge_runs::AnswerError) => forge_runs::AnswerError::wire,
    Continue(forge_runs::ContinueError) => forge_runs::ContinueError::wire,
    Update(forge_runs::UpdateError) => forge_runs::UpdateError::wire,
    ClearGoal(forge_runs::ClearGoalError) => forge_runs::ClearGoalError::wire,
    Cancel(forge_runs::CancelError) => forge_runs::CancelError::wire,
    EditorReply(forge_runs::runtime::EditorReplyError) => forge_runs::runtime::EditorReplyError::wire,
    ValidateVersion(VersionError) => |error| validate_version(&error.source, error.engine),
    NotInstalled(forge_engines::NotInstalled) => |error| engines_failure(error.engine, EngineKind::NotInstalled),
    SubmitCode(forge_engines::SubmitCodeError) => submit_code,
    AddAccount(forge_engines::AddAccountError) => add_account_failure,
    PooledLoginCode(forge_engines::PooledLoginCodeError) => pooled_login_code_failure,
    UnknownAccount(forge_engines::UnknownAccount) => unknown_account,
    RemoveAccount(forge_engines::RemoveAccountError) => remove_account_failure,
    SetPooling(forge_engines::SetPoolingError) => set_pooling_failure,
    ListVersions(forge_engines::ListVersionsError) => list_versions,
    PairBrowser(forge_browser::PairCodeError) => internal,
    RemoveBrowser(forge_browser::RemoveBrowserError) => remove_browser_failure,
    StartUpdate(crate::update::StartUpdateError) => crate::update::StartUpdateError::wire,
    Memory(crate::memories::MemoryRouteError) => crate::memories::MemoryRouteError::wire,
    MemorySummaries(forge_store::memories::MemorySummariesError) => internal,
    OneMemory(forge_store::memories::OneMemoryError) => internal,
    ReviseMemory(forge_store::memories::ReviseMemoryError) => internal,
    ForgetMemory(forge_store::memories::ForgetError) => internal,
}

fn remove_browser_failure(error: &forge_browser::RemoveBrowserError) -> artisan_api::Failure {
    match error {
        forge_browser::RemoveBrowserError::Unknown { browser } => {
            artisan_api::Failure::Extension(artisan_api::ExtensionFailure::UnknownBrowser {
                browser: browser.clone(),
            })
        }
        forge_browser::RemoveBrowserError::Save { .. } => artisan_api::Failure::Internal,
    }
}

#[derive(Debug, thiserror::Error)]
#[error("use {engine} version")]
pub(crate) struct VersionError {
    engine: EngineId,
    #[source]
    source: forge_engines::ValidateVersionError,
}

pub(crate) struct Failure {
    wire: artisan_api::Failure,
    error: Box<RouteError>,
    spans: diagnostics::Spans,
}

impl Failure {
    fn new(error: RouteError) -> Self {
        Self {
            wire: error.wire(),
            error: Box::new(error),
            spans: diagnostics::Spans::capture(),
        }
    }
}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        let message = forge_runs::failure::message(&*self.error, &self.wire);
        let mut response = refusal(ApiError::new(self.wire, message));
        response.extensions_mut().insert(Refusal {
            error: Arc::from(self.error),
            spans: self.spans,
        });
        response
    }
}

fn refusal(error: ApiError) -> Response {
    (status(error.code), Json(error)).into_response()
}

#[derive(Clone)]
struct Refusal {
    error: Arc<RouteError>,
    spans: diagnostics::Spans,
}

async fn log_internal(request: Request, next: Next) -> Response {
    let span = tracing::info_span!(
        "request",
        method = %request.method(),
        path = request.uri().path()
    );
    async move {
        let response = next.run(request).await;
        if let Some(Refusal { error, spans }) = response.extensions().get::<Refusal>() {
            if response.status().is_server_error() {
                tracing::error!(error = diagnostics::chain(&**error), %spans, "request failed");
            } else {
                tracing::info!(error = diagnostics::chain(&**error), "request refused");
            }
        }
        response
    }
    .instrument(span)
    .await
}

pub(crate) type Result<T> = std::result::Result<T, Failure>;

#[derive(Default, Deserialize)]
struct WireMode {
    resume: Option<artisan_api::Seq>,
    #[serde(default)]
    view: events::View,
    #[serde(default)]
    compact: bool,
    #[serde(default)]
    projects_only: bool,
    #[serde(default)]
    desktop_approval: bool,
    rows: Option<artisan_api::RowsView>,
}

fn strip_wire_runs(runs: &mut [artisan_api::Run]) {
    for run in runs {
        run.session_id = None;
        run.config = None;
    }
}

fn compact_model(model: &artisan_api::Model) -> artisan_api::Model {
    artisan_api::Model {
        evidence: artisan_api::ModelEvidence::default(),
        id: model.id.clone(),
        name: model.name.clone(),
        description: model.description.clone(),
        efforts: model.efforts.clone(),
        default_effort: model.default_effort.clone(),
        effort_notes: model.effort_notes.clone(),
        context_window: model.context_window,
        context_windows: model.context_windows.clone(),
        supports_images: model.supports_images,
        speeds: model.speeds.clone(),
        variants: model.variants.clone(),
        default_variant: model.default_variant.clone(),
        lab: model.lab.clone(),
        group: model.group.clone(),
        section: model.section.clone(),
    }
}

pub(crate) fn compact_engine_status(
    mut status: EngineStatus,
    keep_model: Option<&str>,
    trim_models: bool,
) -> EngineStatus {
    if !status.commands.is_empty() {
        status.commands = Arc::from([]);
        status.partial_commands = true;
    }
    let full_len = status.models.len();
    if trim_models && full_len > 1 {
        let mut kept: Vec<_> = status
            .models
            .iter()
            .filter(|model| {
                status.default_model.as_deref() == Some(model.id.as_str())
                    || keep_model == Some(model.id.as_str())
            })
            .map(compact_model)
            .collect();
        if kept.is_empty()
            && let Some(first) = status.models.first()
        {
            kept.push(compact_model(first));
        }
        status.models = Arc::from(kept);
    } else if status.models.iter().any(|model| !model.evidence.is_empty()) {
        status.models = status.models.iter().map(compact_model).collect();
    }
    status.partial_models = status.models.len() < full_len;
    status
}

fn default_engine_model(
    settings: &serde_json::Map<String, serde_json::Value>,
) -> Option<(EngineId, String)> {
    let config = settings.get("default_engine_config").and_then(|value| {
        serde_json::from_value::<artisan_api::EngineConfig>(value.clone()).ok()
    })?;
    Some((config.engine, config.model?))
}

#[derive(serde::Serialize)]
struct WorkspaceState {
    #[serde(skip_serializing_if = "Option::is_none")]
    resumed_from: Option<artisan_api::Seq>,
    #[serde(flatten)]
    state: State,
}

async fn state(AppState(app): AppState<App>, Query(wire): Query<WireMode>) -> Result<Response> {
    if wire.projects_only {
        let projects = app
            .hub
            .store()
            .projects()
            .await?
            .into_iter()
            .map(|project| artisan_api::PeerProject {
                id: project.id,
                name: project.name,
                removed: project.removed,
            })
            .collect();
        return Ok(Json(artisan_api::PeerProjects { projects }).into_response());
    }
    Ok(workspace(&app, wire).await?.into_response())
}

async fn workspace(app: &App, wire: WireMode) -> Result<Json<WorkspaceState>> {
    let query = match (wire.view, wire.compact, wire.resume) {
        (events::View::Sidebar, ..) => forge_store::WorkspaceQuery::Sidebar,
        (_, true, None) => forge_store::WorkspaceQuery::Compact,
        (_, true, Some(since)) => forge_store::WorkspaceQuery::Resume(since),
        (_, false, _) => forge_store::WorkspaceQuery::Full,
    };
    let forge_store::WorkspaceSnapshot {
        mut snapshot,
        resumed_from,
        waiting,
        turn_holders,
    } = app.hub.store().workspace(query).await?;
    if wire.view == events::View::Sidebar {
        strip_wire_runs(&mut snapshot.runs);
        return Ok(Json(WorkspaceState {
            resumed_from: None,
            state: State {
                platform: artisan_api::platform::Platform::current(),
                head: snapshot.head,
                protocol: artisan_api::PROTOCOL_VERSION,
                queues_messages: true,
                forge_version: app.forge_version.clone(),
                desktop: artisan_api::desktop::Support::Unreported,
                desktop_place: artisan_api::desktop::shared::Place::Unreported,
                projects: snapshot.projects,
                threads: snapshot.threads,
                threads_next: snapshot.threads_next,
                runs: snapshot.runs,
                waiting,
                turn_holders,
                settings: serde_json::Map::new(),
                engines: Vec::new(),
                engines_revision: None,
                browsers: None,
                browsers_revision: None,
                account: None,
                database_rollback: None,
            },
        }));
    }
    let engines_revision = app.hub.engines().revision();
    let preferred = wire
        .compact
        .then(|| default_engine_model(&snapshot.settings))
        .flatten();
    let engines: Vec<_> = EngineId::ALL
        .into_iter()
        .map(|engine| {
            let status = app.hub.engines().status(engine);
            if wire.compact {
                let keep = preferred
                    .as_ref()
                    .filter(|(preferred_engine, _)| *preferred_engine == engine)
                    .map(|(_, model)| model.as_str());
                compact_engine_status(status, keep, true)
            } else {
                status
            }
        })
        .collect();
    if wire.compact {
        strip_wire_runs(&mut snapshot.runs);
    }
    let browsers_revision = app.browsers.revision();
    let browsers = app.browsers.browsers();
    Ok(Json(WorkspaceState {
        resumed_from,
        state: State {
            waiting,
            turn_holders,
            account: Some(account()),
            head: snapshot.head,
            forge_version: app.forge_version.clone(),
            platform: artisan_api::platform::Platform::current(),
            desktop: app
                .desktop
                .support()
                .await
                .advertised(wire.desktop_approval),
            desktop_place: app.desktop.place().await,
            protocol: artisan_api::PROTOCOL_VERSION,
            queues_messages: true,
            projects: snapshot.projects,
            threads: snapshot.threads,
            threads_next: snapshot.threads_next,
            runs: snapshot.runs,
            settings: snapshot.settings,
            engines,
            engines_revision: Some(engines_revision),
            browsers: Some(browsers),
            browsers_revision: Some(browsers_revision),
            database_rollback: snapshot.database_rollback,
        },
    }))
}

async fn browsers_for_peer(AppState(app): AppState<App>) -> Json<Vec<forge_browser::PeerBrowser>> {
    Json(app.browsers.for_peers())
}

async fn browse_for_peer(
    AppState(app): AppState<App>,
    Json(call): Json<forge_browser::PeerCall>,
) -> Json<forge_browser::PeerAnswer> {
    Json(app.browsers.start_for_peer(call).await)
}

async fn browsing_for_peer(
    AppState(app): AppState<App>,
    Path(id): Path<String>,
) -> Json<forge_browser::PeerAnswer> {
    Json(app.browsers.wait_for_peer(&id.into()).await)
}

async fn stop_browsing_for_peer(
    AppState(app): AppState<App>,
    Path(id): Path<String>,
) -> Json<forge_browser::PeerAnswer> {
    Json(app.browsers.withdraw_for_peer(&id.into()))
}

async fn pair_browser(AppState(app): AppState<App>) -> Result<Json<artisan_api::BrowserPairCode>> {
    Ok(Json(app.browsers.pair_code().await?))
}

async fn remove_browser(
    AppState(app): AppState<App>,
    Path(id): Path<String>,
) -> Result<StatusCode> {
    app.browsers
        .remove(&artisan_api::BrowserId::from(id.as_str()))
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn dismiss_database_rollback(AppState(app): AppState<App>) -> Result<StatusCode> {
    app.hub.store().dismiss_rollback().await?;
    Ok(StatusCode::NO_CONTENT)
}

fn account() -> artisan_api::Account {
    static ACCOUNT: std::sync::OnceLock<artisan_api::Account> = std::sync::OnceLock::new();
    ACCOUNT
        .get_or_init(|| {
            let user = ["USER", "LOGNAME", "USERNAME"]
                .into_iter()
                .filter_map(|name| std::env::var(name).ok())
                .map(|name| name.trim().to_owned())
                .find(|name| !name.is_empty())
                .unwrap_or_else(|| "Artisan".to_owned());
            let host = gethostname::gethostname()
                .to_string_lossy()
                .trim()
                .to_owned();
            let host = if host.is_empty() {
                "This host".to_owned()
            } else {
                host
            };
            artisan_api::Account {
                user,
                host,
                wsl_distro: forge_runs::wsl::distribution().map(str::to_owned),
            }
        })
        .clone()
}

async fn create_project(
    AppState(app): AppState<App>,
    Json(request): Json<CreateProject>,
) -> Result<Json<Project>> {
    let path = std::path::Path::new(&request.path);
    if !path.is_dir() {
        return Err(Rejected::NotADirectory { path: request.path }.into());
    }
    let project = app.hub.store().create_project(request).await?;
    let id = project.id.clone();
    let tasks = app.tasks.clone();
    tasks.spawn(async move { app.learn_repository(&id).await });
    Ok(Json(project))
}

async fn remove_project(
    AppState(app): AppState<App>,
    Path(id): Path<String>,
) -> Result<StatusCode> {
    let id = ProjectId(id);
    app.hub
        .store()
        .remove_project(&id)
        .await?
        .ok_or(Missing::Project(id))?;
    Ok(StatusCode::NO_CONTENT)
}

async fn project_icon(
    AppState(app): AppState<App>,
    Path(id): Path<String>,
) -> Result<Json<Option<BlobRef>>> {
    const CANDIDATES: [&str; 5] = [
        ".artisan/icon.png",
        ".artisan/icon.webp",
        "icon.png",
        "favicon.png",
        "public/favicon.png",
    ];
    let id = ProjectId(id);
    let project = app
        .hub
        .store()
        .project(&id)
        .await?
        .ok_or_else(|| Missing::Project(id.clone()))?;
    let store = app.hub.store();
    let root = std::path::Path::new(&project.path);
    for candidate in CANDIDATES {
        let path = root.join(candidate);
        let metadata = match tokio::fs::symlink_metadata(&path).await {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => {
                tracing::info!(project = %id, path = %path.display(), %error, "unreadable project icon");
                continue;
            }
        };
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            continue;
        }
        let source = match metadata.modified() {
            Ok(modified) => Some(IconSource::File {
                path: path.clone(),
                modified,
                len: metadata.len(),
            }),
            Err(error) => {
                tracing::debug!(project = %id, path = %path.display(), %error, "load project icon without caching");
                None
            }
        };
        match source
            .as_ref()
            .and_then(|source| app.icons.get(source, store))
        {
            Some(Icon::Blob(blob)) => return Ok(Json(Some(blob))),
            Some(Icon::Unusable) => continue,
            None => {}
        }
        let file = match crate::repository::icon_file(root, candidate).await {
            Ok(Some(file)) => file,
            Ok(None) => continue,
            Err(error) => {
                tracing::info!(project = %id, error = diagnostics::chain(&error), "unreadable project icon");
                continue;
            }
        };
        let icon = match store
            .put_image_file(&path, file, forge_store::ImageTarget::ProjectIcon)
            .await
        {
            Ok(blob) => Icon::Blob(blob),
            Err(error) => {
                tracing::info!(project = %id, path = %path.display(), error = diagnostics::chain(&error), "unusable project icon");
                if !error.cause.invalid_image() {
                    continue;
                }
                Icon::Unusable
            }
        };
        if let Some(source) = source {
            app.icons.insert(source, icon.clone());
        }
        if let Icon::Blob(blob) = icon {
            return Ok(Json(Some(blob)));
        }
    }
    Ok(Json(project_avatar(&app, &id, root).await))
}

async fn project_avatar(app: &App, id: &ProjectId, root: &std::path::Path) -> Option<BlobRef> {
    let (source, bytes) = app.repositories.avatar(root).await?.into_parts();
    let store = app.hub.store();
    let icon = if let Some(icon) = app.icons.get(&source, store) {
        icon
    } else {
        let icon = match store.put_image(bytes.into()).await {
            Ok(blob) => Icon::Blob(blob),
            Err(error) => {
                tracing::info!(project = %id, error = diagnostics::chain(&error), "unusable repository avatar");
                if !error.cause.invalid_image() {
                    return None;
                }
                Icon::Unusable
            }
        };
        app.icons.insert(source, icon.clone());
        icon
    };
    match icon {
        Icon::Blob(blob) => Some(blob),
        Icon::Unusable => None,
    }
}

impl App {
    async fn keep_web_url(
        &self,
        id: &ProjectId,
        repository: Option<&artisan_api::ProjectRepository>,
    ) {
        let web_url = repository.and_then(|repository| repository.web_url.clone());
        if let Err(error) = self.hub.store().set_project_web_url(id, web_url).await {
            tracing::warn!(
                error = diagnostics::chain(&error),
                "keep a project's repository address"
            );
        }
    }

    async fn learn_repository(&self, id: &ProjectId) {
        match self.hub.store().project(id).await {
            Ok(Some(project)) if !project.removed => {
                let repository = self
                    .repositories
                    .read(std::path::Path::new(&project.path))
                    .await;
                self.keep_web_url(id, repository.as_ref()).await;
            }
            Ok(_) => {}
            Err(error) => tracing::warn!(
                error = diagnostics::chain(&error),
                "read a project before finding its repository"
            ),
        }
    }

    pub(crate) async fn learn_repositories(&self) {
        use futures::StreamExt as _;
        let projects = match self.hub.store().projects().await {
            Ok(projects) => projects,
            Err(error) => {
                tracing::warn!(
                    error = diagnostics::chain(&error),
                    "list the projects before finding their repositories"
                );
                return;
            }
        };
        futures::stream::iter(projects)
            .filter(|project| std::future::ready(!project.removed && !project.id.is_scratch()))
            .for_each_concurrent(4, |project| async move {
                self.learn_repository(&project.id).await;
            })
            .await;
    }
}

async fn project_repository(
    AppState(app): AppState<App>,
    Path(id): Path<String>,
) -> Result<Json<Option<artisan_api::ProjectRepository>>> {
    let id = ProjectId(id);
    let project = app
        .hub
        .store()
        .project(&id)
        .await?
        .ok_or_else(|| Missing::Project(id.clone()))?;
    let path = PathBuf::from(project.path);
    let repository = app.repositories.read(&path).await;
    app.keep_web_url(&id, repository.as_ref()).await;
    Ok(Json(repository))
}

async fn create_thread(
    AppState(app): AppState<App>,
    Json(request): Json<CreateThread>,
) -> Result<Json<Thread>> {
    Ok(Json(app.hub.store().create_editor_thread(request).await?))
}

async fn threads_page(
    AppState(app): AppState<App>,
    Query(query): Query<artisan_api::ThreadsQuery>,
    Query(wire): Query<WireMode>,
) -> Result<Json<artisan_api::ThreadsPage>> {
    let mut page = if wire.compact {
        app.hub.store().threads_page_compact(query).await?
    } else {
        app.hub.store().threads_page(query).await?
    };
    if wire.compact {
        strip_wire_runs(&mut page.runs);
    }
    Ok(Json(page))
}

async fn thread(AppState(app): AppState<App>, Path(id): Path<ThreadId>) -> Result<Json<Thread>> {
    app.hub
        .store()
        .thread(&id)
        .await?
        .map(Json)
        .ok_or_else(|| Missing::Thread(id).into())
}

async fn update_thread(
    AppState(app): AppState<App>,
    Path(id): Path<String>,
    Json(update): Json<UpdateThread>,
) -> Result<Json<Thread>> {
    let id = ThreadId(id);
    let thread = app.hub.update_thread(&id, update).await?;
    Ok(Json(thread.ok_or(Missing::Thread(id))?))
}

async fn settle_thread(
    AppState(app): AppState<App>,
    Path(id): Path<ThreadId>,
    Json(request): Json<artisan_api::SettleThread>,
) -> Result<Json<Thread>> {
    app.hub
        .store()
        .settle_thread(&id, request.observed_seq)
        .await?
        .map(Json)
        .ok_or_else(|| Missing::Thread(id).into())
}

async fn mark_unread(
    AppState(app): AppState<App>,
    Path(id): Path<ThreadId>,
) -> Result<Json<Thread>> {
    app.hub
        .store()
        .mark_unread(&id)
        .await?
        .map(Json)
        .ok_or_else(|| Missing::Thread(id).into())
}

#[derive(Serialize)]
#[serde(untagged)]
enum WirePage {
    Items(ItemsPage),
    Rows(artisan_api::RowsPage),
}

impl WirePage {
    fn for_wire(mut self, compact: bool) -> Self {
        if let Self::Items(page) = &mut self {
            clean_antigravity_replies(page);
        }
        if compact {
            strip_wire_runs(match &mut self {
                Self::Items(page) => &mut page.runs,
                Self::Rows(page) => &mut page.runs,
            });
        }
        self
    }
}

fn clean_antigravity_replies(page: &mut ItemsPage) {
    for item in &mut page.items {
        if let artisan_api::ItemKind::AssistantMessage {
            text: artisan_api::TextContent::Inline(text),
            ..
        } = &mut item.kind
            && text.contains("<SYSTEM_MESSAGE>")
            && let Some(id) = &item.run_id
            && page
                .runs
                .iter()
                .any(|run| run.id == *id && run.engine == EngineId::Antigravity)
        {
            artisan_api::antigravity::clean_saved_reply(text);
        }
    }
}

async fn items(
    AppState(app): AppState<App>,
    Path(id): Path<String>,
    Query(query): Query<ItemsQuery>,
    Query(wire): Query<WireMode>,
) -> Result<Json<WirePage>> {
    let page = app
        .hub
        .store()
        .transcript_page(&ThreadId(id), None, query)
        .await?;
    Ok(Json(WirePage::Items(page).for_wire(wire.compact)))
}

async fn transcript(
    AppState(app): AppState<App>,
    Path(id): Path<String>,
    Query(query): Query<ItemsQuery>,
    Query(wire): Query<WireMode>,
) -> Result<Json<Option<WirePage>>> {
    use forge_store::TranscriptRefresh;

    let id = ThreadId(id);
    let store = app.hub.store();
    let page = if let Some(since) = wire.resume
        && query.before.is_none()
        && query.after.is_none()
    {
        match store
            .refresh_transcript(&id, query.limit, wire.rows, since)
            .await?
        {
            TranscriptRefresh::Unchanged => return Ok(Json(None)),
            TranscriptRefresh::Items(items) => WirePage::Items(items),
            TranscriptRefresh::Rows(rows) => WirePage::Rows(rows),
        }
    } else {
        match wire.rows {
            None => WirePage::Items(store.transcript_rows(&id, query).await?),
            Some(view) => WirePage::Rows(store.transcript_row_page(&id, query, view).await?),
        }
    };
    Ok(Json(Some(page.for_wire(wire.compact))))
}

async fn text_search(
    AppState(app): AppState<App>,
    Query(query): Query<artisan_api::TextSearchQuery>,
) -> Result<Json<artisan_api::TextSearchPage>> {
    Ok(Json(app.hub.store().text_search(query).await?))
}

async fn work(
    AppState(app): AppState<App>,
    Path(id): Path<String>,
    Query(query): Query<ItemsQuery>,
    Query(wire): Query<WireMode>,
) -> Result<Json<WirePage>> {
    let (id, store) = (ThreadId(id), app.hub.store());
    let page = match wire.rows {
        None => WirePage::Items(store.work_page(&id, query).await?),
        Some(view) => WirePage::Rows(store.work_row_page(&id, query, view).await?),
    };
    Ok(Json(page.for_wire(wire.compact)))
}

async fn agent_items(
    AppState(app): AppState<App>,
    Path((thread, agent)): Path<(ThreadId, ItemId)>,
    Query(query): Query<ItemsQuery>,
    Query(wire): Query<WireMode>,
) -> Result<Json<WirePage>> {
    use forge_store::AgentPage;

    let page = match app
        .hub
        .store()
        .agent_page(&thread, &agent, query, wire.rows)
        .await?
    {
        AgentPage::Missing => return Err(Missing::Agent(agent).into()),
        AgentPage::NotInThread => return Err(Missing::AgentInThread { thread, agent }.into()),
        AgentPage::Items(items) => WirePage::Items(items),
        AgentPage::Rows(rows) => WirePage::Rows(rows),
    };
    Ok(Json(page.for_wire(wire.compact)))
}

async fn inspector(
    AppState(app): AppState<App>,
    Path(id): Path<ThreadId>,
    Query(query): Query<artisan_api::InspectorQuery>,
) -> Result<Json<artisan_api::InspectorSummary>> {
    Ok(Json(
        app.hub.store().inspector_since(&id, query.outline).await?,
    ))
}

async fn source_index(
    AppState(app): AppState<App>,
    Path(id): Path<ContentId>,
    Query(query): Query<artisan_api::SourceIndexQuery>,
) -> Result<Json<artisan_api::SourceIndexRange>> {
    app.hub
        .store()
        .source_index(&id, query)
        .await?
        .map(Json)
        .ok_or_else(|| Missing::TextSource(id).into())
}

async fn content_range(
    AppState(app): AppState<App>,
    Path(id): Path<ContentId>,
    Query(query): Query<artisan_api::ContentQuery>,
) -> Result<Json<artisan_api::ContentRange>> {
    if !id.is_valid()
        || !query
            .limit
            .is_none_or(|limit| (4..=artisan_api::RESOURCE_RANGE_BYTES).contains(&(limit as usize)))
    {
        return Err(Rejected::ContentQuery { content: id }.into());
    }
    app.hub
        .store()
        .content_range(&id, query)
        .await?
        .map(Json)
        .ok_or_else(|| Missing::TextSource(id).into())
}

async fn collection_range(
    AppState(app): AppState<App>,
    Path(id): Path<ContentId>,
    Query(query): Query<artisan_api::CollectionQuery>,
) -> Result<Json<artisan_api::CollectionRange<serde_json::Value>>> {
    if !id.is_valid()
        || !query
            .limit
            .is_none_or(|limit| (1..=artisan_api::COLLECTION_RANGE_ENTRIES).contains(&limit))
    {
        return Err(Rejected::CollectionQuery { content: id }.into());
    }
    app.hub
        .store()
        .collection_range(&id, query)
        .await?
        .map(Json)
        .ok_or_else(|| Missing::Collection(id).into())
}

async fn item(AppState(app): AppState<App>, Path(id): Path<ItemId>) -> Result<Json<Item>> {
    app.hub
        .store()
        .item(&id)
        .await?
        .map(Json)
        .ok_or_else(|| Missing::Item(id).into())
}

#[derive(Deserialize)]
struct ResourceQuery {
    path: String,
    #[serde(default)]
    from_home: bool,
    item: Option<ItemId>,
    edge: Option<u32>,
    offset: Option<u64>,
}

#[derive(Deserialize)]
struct UploadQuery {
    name: String,
}

#[derive(Deserialize)]
struct BlobQuery {
    edge: Option<u32>,
}

async fn resource(
    AppState(app): AppState<App>,
    Path(id): Path<String>,
    Query(query): Query<ResourceQuery>,
) -> Result<Response> {
    use forge_runs::resources::Written;
    let thread = app
        .hub
        .store()
        .thread(&ThreadId(id.clone()))
        .await?
        .ok_or(Missing::Thread(ThreadId(id)))?;
    let written = Written {
        path: query.path,
        from_home: query.from_home,
    };
    if let Some(offset) = query.offset {
        let page = app
            .hub
            .resource_range(&thread, query.item.as_ref(), &written, offset)
            .await
            .map_err(|source| ReadResourceError {
                path: written.path,
                source,
            })?;
        let encoded = base64::encoded_len(page.bytes.len(), false)
            .expect("invariant: a bounded resource range fits in Base64");
        let mut body = Vec::with_capacity(encoded + 128);
        serde_json::to_writer(&mut body, &page)
            .expect("invariant: a resource range contains only numbers and Base64 text");
        return Ok(([(header::CONTENT_TYPE, "application/json")], body).into_response());
    }
    let bytes = match app
        .hub
        .read_resource(&thread, query.item.as_ref(), &written)
        .await
    {
        Ok(bytes) => bytes,
        Err(source) => {
            return Err(ReadResourceError {
                path: written.path,
                source,
            }
            .into());
        }
    };
    match ImageSize::requested(query.edge) {
        ImageSize::Original => Ok(Bytes::from(bytes).into_response()),
        ImageSize::Fit(edge) => match app.hub.store().image_variant(bytes, edge).await? {
            ImageVariant::Original(bytes) => Ok(Bytes::from(bytes).into_response()),
            ImageVariant::Webp(bytes) => {
                Ok(([(header::CONTENT_TYPE, "image/webp")], bytes).into_response())
            }
        },
    }
}

async fn send_message(
    AppState(app): AppState<App>,
    Path(id): Path<String>,
    Json(message): Json<SendMessage>,
) -> Result<Json<Item>> {
    Ok(Json(app.hub.send_message(&ThreadId(id), message).await?))
}

async fn queue_message(
    AppState(app): AppState<App>,
    Path(id): Path<ThreadId>,
    Json(message): Json<SendMessage>,
) -> Result<Json<artisan_api::Queued>> {
    Ok(Json(app.hub.queue_message(&id, message).await?))
}

async fn queued_message(
    AppState(app): AppState<App>,
    Path((thread, item)): Path<(ThreadId, ItemId)>,
) -> Result<Json<SendMessage>> {
    match app.hub.store().queued_message(&thread, &item).await? {
        Some(message) => Ok(Json(message)),
        None => Err(Missing::Queued(item).into()),
    }
}

async fn remove_queued(
    AppState(app): AppState<App>,
    Path((thread, item)): Path<(ThreadId, ItemId)>,
) -> Result<StatusCode> {
    app.hub.store().remove_queued(thread, item).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn change_queued(
    AppState(app): AppState<App>,
    Path((thread, item)): Path<(ThreadId, ItemId)>,
    Json(change): Json<artisan_api::QueuedChange>,
) -> Result<StatusCode> {
    app.hub.store().change_queued(thread, item, change).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn send_from_peer(
    AppState(app): AppState<App>,
    Path(id): Path<String>,
    Json(message): Json<artisan_api::PeerMessage>,
) -> Result<Json<Item>> {
    Ok(Json(app.hub.send_from_peer(&ThreadId(id), message).await?))
}

async fn read_for_peer(
    AppState(app): AppState<App>,
    Path(id): Path<String>,
    Json(arguments): Json<serde_json::Value>,
) -> Result<Json<artisan_api::PeerRead>> {
    let thread = ThreadId(id);
    match forge_mcp::read_for_peer(&app.hub, &thread, arguments).await {
        Ok(text) => Ok(Json(artisan_api::PeerRead { text })),
        Err(forge_mcp::CallToolError::MissingThread { thread }) => {
            Err(Missing::Thread(thread).into())
        }
        Err(error) => Err(error.into()),
    }
}

async fn read_item_for_peer(
    AppState(app): AppState<App>,
    Path(thread): Path<ThreadId>,
    Json(request): Json<artisan_api::PeerItemRequest>,
) -> Result<Json<artisan_api::PeerItemPage>> {
    Ok(Json(
        forge_mcp::read_item_for_peer(&app.hub, Some(&thread), request).await?,
    ))
}

async fn watch_for_peer(
    AppState(app): AppState<App>,
    Path(id): Path<String>,
    Json(watch): Json<artisan_api::PeerWatch>,
) -> Result<Json<artisan_api::PeerAgent>> {
    Ok(Json(app.hub.watch_thread(&ThreadId(id), watch).await?))
}

async fn cancel(AppState(app): AppState<App>, Path(id): Path<String>) -> Result<StatusCode> {
    app.hub.cancel(&ThreadId(id)).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn cancel_restart(
    AppState(app): AppState<App>,
    Path((thread, run, due)): Path<(String, String, artisan_api::Timestamp)>,
) -> Result<StatusCode> {
    app.hub
        .store()
        .cancel_restart(ThreadId(thread), artisan_api::RunId(run), due)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn continue_turn(AppState(app): AppState<App>, Path(id): Path<String>) -> Result<StatusCode> {
    app.hub.continue_turn(&ThreadId(id)).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn clear_goal(AppState(app): AppState<App>, Path(id): Path<String>) -> Result<StatusCode> {
    app.hub.clear_goal(&ThreadId(id)).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn editor_reply(
    AppState(app): AppState<App>,
    Path(id): Path<String>,
    Json(reply): Json<artisan_api::EditorReply>,
) -> Result<StatusCode> {
    Ok(
        match app.hub.answer_distributed_editor_call(&id, reply).await? {
            forge_runs::runtime::EditorCall::Answered => StatusCode::NO_CONTENT,
            forge_runs::runtime::EditorCall::NotWaiting => StatusCode::GONE,
        },
    )
}

async fn answer(
    AppState(app): AppState<App>,
    Path(id): Path<String>,
    Json(answer): Json<Answer>,
) -> Result<StatusCode> {
    app.hub.answer(&ItemId(id), answer).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn daemon_projects(
    AppState(app): AppState<App>,
) -> Result<Json<Vec<artisan_api::daemon::relay::Destination>>> {
    Ok(Json(app.hub.daemon_projects().await?))
}

async fn daemon_task(
    AppState(app): AppState<App>,
    Json(brief): Json<artisan_api::daemon::relay::Brief>,
) -> Result<Json<artisan_api::daemon::relay::Reply>> {
    Ok(Json(app.hub.receive_daemon_task(brief).await?))
}

async fn manage_daemon(
    AppState(app): AppState<App>,
    Json(command): Json<artisan_api::daemon::control::Manage>,
) -> Result<Json<artisan_api::daemon::control::Report>> {
    Ok(Json(app.hub.manage_daemon(command).await?))
}

async fn set_setting(
    AppState(app): AppState<App>,
    Path(key): Path<String>,
    Json(value): Json<serde_json::Value>,
) -> Result<Json<artisan_api::SettingSaved>> {
    if key == artisan_api::THREAD_RETENTION_DAYS_KEY {
        artisan_api::setting_decl(&key)
            .expect("invariant: thread retention is a declared setting")
            .check(&value)
            .map_err(Rejected::from)?;
        let revision = app.hub.store().set_setting(key, value).await?;
        let hub = app.hub.clone();
        app.tasks.spawn(async move {
            if let Err(error) = hub.remove_inactive_threads().await {
                tracing::warn!(
                    error = diagnostics::chain(&error),
                    "remove inactive threads"
                );
            }
        });
        return Ok(Json(artisan_api::SettingSaved { revision }));
    }
    if let Some(setting) = artisan_api::setting_decl(&key).filter(|decl| {
        decl.owner == artisan_api::SettingOwner::Forge
            && matches!(
                decl.kind,
                artisan_api::SettingKind::Bool
                    | artisan_api::SettingKind::SubagentLimit
                    | artisan_api::SettingKind::ModelCustomizations
                    | artisan_api::SettingKind::Daemon
            )
    }) {
        setting.check(&value).map_err(Rejected::from)?;
        let revision = app.hub.store().set_setting(key, value).await?;
        return Ok(Json(artisan_api::SettingSaved { revision }));
    }
    let route = match key.as_str() {
        "global_prompt" => "PUT /prompt",
        "mcp_servers" => "PATCH /mcp",
        "default_engine_config" => "PUT /engines/{engine}/default-model",
        artisan_api::MODEL_CONFIGS_KEY => "PUT /engines/{engine}/model-config",
        artisan_api::MODEL_GROUPS_KEY => "PUT /engines/{engine}/model-groups",
        artisan_api::LAST_PROJECT_KEY => "POST /threads",
        "disabled_skills" => "POST /skills/{id}/{action}",
        _ => return Err(Rejected::UnknownSetting { key }.into()),
    };
    Err(Rejected::OwnRoute { key, route }.into())
}

async fn mutate_mcp(
    AppState(app): AppState<App>,
    Json(mutation): Json<artisan_api::McpMutation>,
) -> Result<Json<Vec<artisan_api::McpServer>>> {
    let servers = app.hub.mcp().mutate(mutation).await?;
    let hub = app.hub.clone();
    app.tasks.spawn(async move { hub.mcp().check_auth().await });
    Ok(Json(servers))
}

async fn set_default_engine(
    AppState(app): AppState<App>,
    Path(engine): Path<EngineId>,
) -> Result<Json<artisan_api::EngineConfig>> {
    Ok(Json(app.hub.store().set_default_engine(engine).await?))
}

async fn set_default_model(
    AppState(app): AppState<App>,
    Path(engine): Path<EngineId>,
    Json(id): Json<String>,
) -> Result<Json<artisan_api::EngineConfig>> {
    let model = available_model(&app, engine, id)?;
    Ok(Json(
        app.hub.store().set_default_model(engine, model).await?,
    ))
}

fn available_model(
    app: &App,
    engine: EngineId,
    id: String,
) -> std::result::Result<artisan_api::Model, Rejected> {
    app.hub
        .engines()
        .cached_listing(engine)
        .models
        .iter()
        .find(|model| model.id == id)
        .cloned()
        .ok_or(Rejected::ModelUnavailable { engine, model: id })
}

async fn set_model_config(
    AppState(app): AppState<App>,
    Path(engine): Path<EngineId>,
    Json(config): Json<artisan_api::EngineConfig>,
) -> Result<Json<artisan_api::EngineConfig>> {
    if config.engine != engine {
        return Err(Rejected::ConfigEngine {
            engine,
            sent: config.engine,
        }
        .into());
    }
    let id = config
        .model
        .clone()
        .ok_or(Rejected::ConfigWithoutModel { engine })?;
    let model = available_model(&app, engine, id)?;
    Ok(Json(
        app.hub.store().set_model_config(config, &model).await?,
    ))
}

async fn set_model_group(
    AppState(app): AppState<App>,
    Path(engine): Path<EngineId>,
    Json(group): Json<artisan_api::ModelGroup>,
) -> Result<StatusCode> {
    app.hub.store().set_model_group(engine, group).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn draft(
    AppState(app): AppState<App>,
    Path(scope): Path<String>,
) -> Result<Json<artisan_api::DraftSnapshot>> {
    Ok(Json(app.hub.store().draft(&scope).await?))
}

async fn set_draft(
    AppState(app): AppState<App>,
    Path(scope): Path<String>,
    Json(request): Json<artisan_api::WriteDraft>,
) -> Result<Json<artisan_api::DraftWriteResult>> {
    Ok(Json(app.hub.store().set_draft(scope, request).await?))
}

async fn put_blob(AppState(app): AppState<App>, body: axum::body::Body) -> Result<Json<BlobRef>> {
    let upload = app.hub.store().admit_blob().await;
    let bytes = axum::body::to_bytes(body, forge_store::MAX_BLOB_BYTES + 1024)
        .await
        .map_err(ReceiveBlobError)?;
    Ok(Json(upload.put(bytes.into()).await?))
}

async fn put_upload(
    AppState(app): AppState<App>,
    Query(query): Query<UploadQuery>,
    body: axum::body::Body,
) -> Result<Json<artisan_api::UploadedFile>> {
    let bytes = axum::body::to_bytes(body, forge_store::MAX_BLOB_BYTES + 1024)
        .await
        .map_err(ReceiveBlobError)?;
    Ok(Json(
        app.hub.store().put_upload(query.name, bytes.into()).await?,
    ))
}

async fn get_blob(
    AppState(app): AppState<App>,
    Path(hash): Path<String>,
    Query(query): Query<BlobQuery>,
) -> Result<Response> {
    let hash = BlobHash(hash);
    let bytes = match ImageSize::requested(query.edge) {
        ImageSize::Original => {
            let Some(path) = app.hub.store().blob_path(&hash) else {
                return Err(Missing::Blob(hash).into());
            };
            match tokio::fs::read(&path).await {
                Ok(bytes) => bytes,
                Err(source) => return Err(ReadBlobError { hash, path, source }.into()),
            }
        }
        ImageSize::Fit(edge) => match app.hub.store().blob_variant(&hash, edge).await? {
            Some(ImageVariant::Original(bytes) | ImageVariant::Webp(bytes)) => bytes,
            None => return Err(Missing::Blob(hash).into()),
        },
    };
    Ok((
        [
            (header::CONTENT_TYPE, "image/webp"),
            (header::CACHE_CONTROL, "private, no-store"),
        ],
        bytes,
    )
        .into_response())
}

async fn token_history(
    AppState(app): AppState<App>,
) -> Result<Json<Vec<artisan_api::TokenBucket>>> {
    Ok(Json(app.hub.store().token_history().await?))
}

async fn engines(
    AppState(app): AppState<App>,
    Query(wire): Query<WireMode>,
) -> Json<Vec<EngineStatus>> {
    Json(
        EngineId::ALL
            .into_iter()
            .map(|engine| {
                let status = app.hub.engines().status(engine);
                if wire.compact {
                    compact_engine_status(status, None, false)
                } else {
                    status
                }
            })
            .collect(),
    )
}

async fn engine_commands(
    AppState(app): AppState<App>,
    Path(engine): Path<EngineId>,
) -> Json<Arc<[artisan_api::SlashCommand]>> {
    Json(app.hub.engines().commands(engine))
}

fn until_shutdown(
    app: &App,
    work: impl Future<Output = ()> + Send + 'static,
) -> tokio::task::JoinHandle<()> {
    let stop = app.shutdown.clone();
    app.tasks.spawn(async move {
        tokio::select! {
            () = stop.cancelled() => {}
            () = work => {}
        }
    })
}

async fn change_version(hub: Hub, engine: EngineId, command: artisan_api::EngineCommand) {
    use artisan_api::EngineCommand as Command;
    let engines = hub.engines();
    let label = command.as_str();
    let result = match command {
        Command::Install {} => engines.install(engine).await.map(drop),
        Command::Update {} => engines.update(engine).await.map(drop),
        Command::Rollback {} => engines.rollback(engine).await.map(drop),
        Command::Use { version } => engines.use_version(engine, &version).await,
        Command::Login { .. }
        | Command::LoginApiKey { .. }
        | Command::LoginCode { .. }
        | Command::CancelLogin { .. }
        | Command::Logout { .. }
        | Command::Refresh { .. }
        | Command::RefreshUsage { .. }
        | Command::Versions { .. }
        | Command::AddAccount { .. }
        | Command::AccountLoginCode { .. }
        | Command::CancelAccountLogin { .. }
        | Command::RemoveAccount { .. }
        | Command::SetPooling { .. } => {
            unreachable!("only installation commands spawn a worker")
        }
    };
    match result {
        Ok(()) => {
            if let Err(error) = hub.extensions().reconcile_global_prompt().await {
                tracing::warn!(%engine, error = diagnostics::chain(&error), "reconcile prompt");
            }
            if let Err(error) = hub.extensions().reconcile_skills().await {
                tracing::warn!(%engine, error = diagnostics::chain(&error), "reconcile skills");
            }
            engines.refresh(engine).await;
        }
        Err(error) => {
            tracing::warn!(%engine, action = label, error = diagnostics::chain(&error), "engine command failed");
        }
    }
}

async fn engine_action(
    AppState(app): AppState<App>,
    Path(engine): Path<EngineId>,
    Json(command): Json<artisan_api::EngineCommand>,
) -> Result<Json<EngineStatus>> {
    use artisan_api::EngineCommand as Command;
    let engines = app.hub.engines().clone();
    if let Command::Use { version } = &command {
        forge_engines::Engines::validate_version(engine, version)
            .map_err(|source| VersionError { engine, source })?;
    }
    match command {
        Command::Install {} | Command::Update {} | Command::Rollback {} | Command::Use { .. } => {
            drop(until_shutdown(
                &app,
                change_version(app.hub.clone(), engine, command),
            ));
        }
        Command::Login {} => engines.login(engine)?,
        Command::LoginApiKey { key } => {
            let value = key.expose();
            if value.is_empty()
                || value.len() > 4096
                || !value.bytes().all(|byte| byte.is_ascii_graphic())
            {
                return Err(Rejected::ApiKeyInvalid { engine }.into());
            }
            engines.login_api_key(engine, key)?;
        }
        Command::LoginCode { code } => engines.submit_login_code(engine, &code).await?,
        Command::CancelLogin {} => engines.cancel_login(engine),
        Command::Logout {} => {
            let slot = forge_engines::credentials::Slot::primary(engine);
            if let Err(error) = crate::credentials::removing(app.hub.data_dir(), &slot).await {
                tracing::warn!(%engine, %error, "cannot record engine account removal");
            }
            engines.logout(engine)?;
        }
        Command::AddAccount {} => {
            engines.add_account(engine)?;
        }
        Command::AccountLoginCode { account, code } => {
            engines.pooled_login_code(engine, &account, &code).await?;
        }
        Command::CancelAccountLogin { account } => engines.cancel_pooled_login(engine, &account)?,
        Command::RemoveAccount { account } => {
            match forge_engines::credentials::Slot::pooled(engine, account.clone()) {
                Ok(slot) => {
                    if let Err(error) =
                        crate::credentials::removing(app.hub.data_dir(), &slot).await
                    {
                        tracing::warn!(%engine, %error, "cannot record engine account removal");
                    }
                }
                Err(error) => tracing::debug!(%engine, %error, "local account only"),
            }
            engines.remove_account(engine, &account)?;
        }
        Command::SetPooling { seat, pooling } => engines.set_pooling(engine, &seat, pooling)?,
        Command::Refresh {} => {
            let refresh = until_shutdown(&app, async move { engines.refresh(engine).await });
            if let Err(error) = refresh.await {
                tracing::warn!(%engine, %error, "refreshing an engine");
            }
        }
        Command::RefreshUsage {} => {
            drop(until_shutdown(&app, async move {
                engines.refresh_all_usage(engine).await;
            }));
        }
        Command::Versions {} => {
            engines.list_versions(engine).await?;
        }
    }
    Ok(Json(app.hub.engines().status(engine)))
}

#[derive(Deserialize)]
struct ListQuery {
    path: Option<String>,
}

async fn list_dir(Query(query): Query<ListQuery>) -> Result<Json<DirListing>> {
    static READS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);
    let path = match query.path {
        Some(path) if !path.is_empty() => PathBuf::from(path),
        _ => dirs::home_dir().ok_or(Rejected::NoHome)?,
    };
    let permit = READS.acquire().await.map_err(ListDirectoryError::Slot)?;
    let listed = path.clone();
    let listing = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        read_directory(&listed)
    })
    .await
    .map_err(|source| ListDirectoryError::Task { path, source })??;
    Ok(Json(listing))
}

fn listing_size(
    path: &std::path::Path,
    previous_entries: usize,
    previous_bytes: usize,
    name: &str,
    entry_path: &str,
) -> std::result::Result<usize, ListDirectoryError> {
    if previous_entries >= LISTING_ENTRIES {
        return Err(ListDirectoryError::TooManyEntries {
            path: path.to_owned(),
        });
    }
    let bytes = previous_bytes
        .saturating_add(name.len())
        .saturating_add(entry_path.len());
    if bytes > LISTING_BYTES {
        return Err(ListDirectoryError::TooManyBytes {
            path: path.to_owned(),
        });
    }
    Ok(bytes)
}

fn read_directory(path: &std::path::Path) -> std::result::Result<DirListing, ListDirectoryError> {
    let reader = std::fs::read_dir(path).map_err(|source| ListDirectoryError::Read {
        path: path.to_owned(),
        source,
    })?;
    let mut entries = Vec::new();
    let mut bytes = 0usize;
    for entry in reader {
        let entry = entry.map_err(|source| ListDirectoryError::Entry {
            path: path.to_owned(),
            source,
        })?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let entry_path = entry.path().to_string_lossy().into_owned();
        bytes = listing_size(path, entries.len(), bytes, &name, &entry_path)?;
        let is_dir = entry
            .file_type()
            .map_err(|source| ListDirectoryError::Inspect {
                entry: entry_path.clone(),
                source,
            })?
            .is_dir();
        let sort_key = name.to_lowercase();
        entries.push((
            DirEntry {
                name,
                path: entry_path,
                is_dir,
            },
            sort_key,
        ));
    }
    entries.sort_by(|(a, ak), (b, bk)| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| ak.cmp(bk))
            .then_with(|| a.name.cmp(&b.name))
    });
    Ok(DirListing {
        parent: path.parent().map(|parent| parent.display().to_string()),
        path: path.display().to_string(),
        entries: entries.into_iter().map(|(entry, _)| entry).collect(),
    })
}

async fn pair(
    AppState(app): AppState<App>,
    Extension(client): Extension<Client>,
    Json(request): Json<PairRequest>,
) -> Result<Json<PairResponse>> {
    if !app.pair_limiter.admit(client.peer) {
        return Err(Unauthorized::PairCode.into());
    }
    let store = app.hub.store();
    let Some(device_id) = store
        .pair_device(
            forge_store::PairCodeHash::of(&request.code),
            request.device_name,
            client.certificate,
        )
        .await?
    else {
        return Err(Unauthorized::PairCode.into());
    };
    Ok(Json(PairResponse { device_id }))
}

async fn retire_certificate(
    AppState(app): AppState<App>,
    Extension(device): Extension<artisan_api::DeviceId>,
    Json(retired): Json<artisan_api::RetireCertificate>,
) -> Result<StatusCode> {
    let store = app.hub.store();
    let certificate = forge_store::DeviceCertificate::parse(&retired.certificate)?;
    if let Some(previous) = store.is_authorized(&certificate).await?
        && previous != device
    {
        store.revoke_device(&previous).await?;
    }
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
#[path = "../tests/routes/listing.rs"]
mod listing;
