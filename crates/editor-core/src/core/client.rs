mod content;
mod error;
mod lane;
mod resource;
mod routes;

#[cfg(not(target_arch = "wasm32"))]
use crate::core::runtime::AbortOnDropHandle;
use crate::core::runtime::{TaskFuture, runtime};
#[cfg(not(target_arch = "wasm32"))]
use artisan_api::tls::Identity;
use artisan_api::{
    Answer, ApiError, BlobHash, BlobRef, CreateProject, CreateThread, DirListing, EngineId,
    EngineStatus, ImageSize, Item, ItemId, ItemsPage, ItemsQuery, PairRequest, PairResponse,
    Project, ProjectId, SendMessage, State, Thread, ThreadId, UpdateThread,
};
pub use error::{
    CallError, CallFailure, CopyContentError, ExportContentError, ForgeFault, ForgeName,
    NewClientError, Outdated, RangeError, ReadBodyError, RelayClientError, ResponseError,
};
pub(crate) use lane::Lane;
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::future::ready;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingAck {
    Revision(artisan_api::Seq),
    Unversioned,
}

#[derive(Debug)]
enum InitialState {
    Empty,
    Pending(tokio::sync::oneshot::Receiver<Result<State, CallError>>),
}

#[derive(Debug, Clone)]
pub struct ForgeClient {
    name: Arc<std::sync::RwLock<ForgeName>>,
    http: reqwest::Client,
    transport: Transport,
    initial_state: Arc<std::sync::Mutex<InitialState>>,
    lane: Option<Arc<Lane>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ForgePath {
    SameMachine,
    Lan,
    Overlay,
    Public,
    Relay,
}

#[derive(Clone)]
enum Transport {
    #[cfg(not(target_arch = "wasm32"))]
    Direct(String),
    Relay(Arc<routes::Routes>),
}

impl std::fmt::Debug for Transport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            #[cfg(not(target_arch = "wasm32"))]
            Self::Direct(base) => f.debug_tuple("Direct").field(base).finish(),
            Self::Relay(_) => f.write_str("Relay"),
        }
    }
}

struct Request {
    method: reqwest::Method,
    path: String,
    builder: reqwest::RequestBuilder,
}

impl Request {
    fn query<Q: Serialize + ?Sized>(self, query: &Q) -> Self {
        Self {
            builder: self.builder.query(query),
            ..self
        }
    }

    fn json<B: Serialize + ?Sized>(self, body: &B) -> Self {
        Self {
            builder: self.builder.json(body),
            ..self
        }
    }

    fn body(self, body: Vec<u8>) -> Self {
        Self {
            builder: self.builder.body(body),
            ..self
        }
    }
}

const RELAY_ORIGIN: &str = "https://relay.tunnel";
#[derive(Clone, Copy, Debug)]
struct BodyLimit(usize);

impl BodyLimit {
    const ANSWER: Self = Self::of(32 * 1024 * 1024);
    const RESOURCE: Self = Self::of(artisan_api::TUNNEL_BODY_MAX_BYTES);
    const BLOB: Self = Self::of(artisan_api::TUNNEL_BODY_MAX_BYTES);

    const fn of(bytes: usize) -> Self {
        assert!(
            bytes <= artisan_api::TUNNEL_BODY_MAX_BYTES,
            "invariant: every Forge answer limit fits through the Relay, so both transports accept the same answers"
        );
        Self(bytes)
    }
}

const REFUSAL_BYTES: usize = 64 * 1024;
const RESPONSE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

impl ForgeClient {
    #[cfg(not(target_arch = "wasm32"))]
    pub fn new(
        address: &str,
        fingerprint: &str,
        identity: &Identity,
    ) -> Result<Self, NewClientError> {
        let tls = artisan_api::tls::client_config(identity, fingerprint).map_err(|source| {
            NewClientError::Tls {
                address: address.to_owned(),
                source,
            }
        })?;
        let http = reqwest::Client::builder()
            .use_preconfigured_tls(tls)
            .connect_timeout(std::time::Duration::from_secs(10))
            .tcp_keepalive(std::time::Duration::from_secs(60))
            .pool_idle_timeout(None)
            .zstd(!crate::core::hosts::is_loopback(address))
            .build()
            .map_err(|source| NewClientError::Build {
                address: address.to_owned(),
                source,
            })?;
        Ok(Self {
            name: Arc::new(std::sync::RwLock::new(ForgeName::Unnamed)),
            http,
            transport: Transport::Direct(format!("https://{address}")),
            initial_state: Arc::new(std::sync::Mutex::new(InitialState::Empty)),
            lane: None,
        })
    }

    #[must_use]
    pub(crate) fn on(self, computer: &str) -> Self {
        Self {
            name: Arc::new(std::sync::RwLock::new(ForgeName::on(computer))),
            ..self
        }
    }

    #[must_use]
    pub(crate) fn through(self, lane: &Arc<Lane>) -> Self {
        Self {
            lane: Some(Arc::clone(lane)),
            ..self
        }
    }

    #[must_use]
    pub(crate) fn name(&self) -> ForgeName {
        self.name
            .read()
            .expect("invariant: the Forge name lock is never poisoned")
            .clone()
    }

    pub(crate) fn rename(&self, computer: &str) {
        *self
            .name
            .write()
            .expect("invariant: the Forge name lock is never poisoned") = ForgeName::on(computer);
    }

    #[must_use]
    pub fn path(&self) -> ForgePath {
        use artisan_account::endpoint::EndpointKind;
        use artisan_account::relay_client::Carrier;
        match &self.transport {
            #[cfg(not(target_arch = "wasm32"))]
            Transport::Direct(_) => ForgePath::SameMachine,
            Transport::Relay(routes) => {
                let relay = routes.current();
                match relay.carrier() {
                    Carrier::Relay { .. }
                        if relay.hop() == Some(artisan_account::RelayHop::Local) =>
                    {
                        ForgePath::SameMachine
                    }
                    Carrier::Relay { .. } => ForgePath::Relay,
                    #[cfg(not(target_arch = "wasm32"))]
                    Carrier::Punched { .. } => ForgePath::Public,
                    Carrier::Direct { endpoint } => match endpoint.kind {
                        EndpointKind::Lan => ForgePath::Lan,
                        EndpointKind::Overlay => ForgePath::Overlay,
                        EndpointKind::Public => ForgePath::Public,
                    },
                }
            }
        }
    }

    #[must_use]
    pub(crate) const fn is_relay(&self) -> bool {
        matches!(self.transport, Transport::Relay(_))
    }

    #[must_use]
    pub(crate) fn relay(&self) -> Option<Arc<artisan_account::relay_client::RelayClient>> {
        match &self.transport {
            Transport::Relay(routes) => Some(routes.current()),
            #[cfg(not(target_arch = "wasm32"))]
            Transport::Direct(_) => None,
        }
    }

    pub(crate) async fn accepts_connections(&self) -> bool {
        const PROBE: std::time::Duration = std::time::Duration::from_secs(3);
        match &self.transport {
            #[cfg(not(target_arch = "wasm32"))]
            Transport::Direct(base) => {
                let address = base
                    .strip_prefix("https://")
                    .expect("invariant: a direct transport's base starts with https://");
                matches!(
                    tokio::time::timeout(PROBE, tokio::net::TcpStream::connect(address)).await,
                    Ok(Ok(_))
                )
            }
            Transport::Relay(_) => false,
        }
    }

    pub(crate) fn close_relay(&self) {
        match &self.transport {
            Transport::Relay(routes) => routes.pause(),
            #[cfg(not(target_arch = "wasm32"))]
            Transport::Direct(_) => {}
        }
    }

    pub(super) fn url(&self, path: &str) -> String {
        let origin = match &self.transport {
            #[cfg(not(target_arch = "wasm32"))]
            Transport::Direct(base) => base.as_str(),
            Transport::Relay(_) => RELAY_ORIGIN,
        };
        format!("{origin}{path}")
    }

    pub(crate) const fn raw(&self) -> &reqwest::Client {
        &self.http
    }

    fn request(&self, method: reqwest::Method, path: &str) -> Request {
        let builder = self.http.request(method.clone(), self.url(path));
        Request {
            method,
            path: path.to_owned(),
            builder,
        }
    }

    fn json<B: Serialize + ?Sized>(
        &self,
        method: reqwest::Method,
        path: &str,
        body: &B,
    ) -> Request {
        self.request(method, path).json(body)
    }

    async fn call<T: DeserializeOwned + Send + 'static>(
        &self,
        request: Request,
    ) -> Result<T, CallError> {
        self.call_decoded(request, BodyLimit::ANSWER, |bytes| {
            serde_json::from_slice(&bytes).map_err(CallFailure::Decode)
        })
        .await
    }

    async fn call_empty(&self, request: Request) -> Result<(), CallError> {
        self.receive(request, BodyLimit::ANSWER, |_bytes| ready(Ok(())))
            .await
    }

    async fn call_bytes(&self, request: Request, limit: BodyLimit) -> Result<Vec<u8>, CallError> {
        self.receive(request, limit, |bytes| ready(Ok(bytes))).await
    }

    async fn call_decoded<T: Send + 'static>(
        &self,
        request: Request,
        limit: BodyLimit,
        decode: impl FnOnce(Vec<u8>) -> Result<T, CallFailure> + Send + 'static,
    ) -> Result<T, CallError> {
        self.receive(request, limit, move |bytes| async move {
            #[cfg(not(target_arch = "wasm32"))]
            {
                runtime()
                    .spawn_blocking(move || decode(bytes))
                    .await
                    .map_err(CallFailure::Task)?
            }
            #[cfg(target_arch = "wasm32")]
            {
                decode(bytes)
            }
        })
        .await
    }

    async fn receive<T: Send + 'static, F: TaskFuture<Result<T, CallFailure>>>(
        &self,
        request: Request,
        limit: BodyLimit,
        finish: impl FnOnce(Vec<u8>) -> F + Send + 'static,
    ) -> Result<T, CallError> {
        let transport = self.transport.clone();
        let lane = self.lane.clone();
        let Request {
            method,
            path,
            builder,
        } = request;
        let perform = async move {
            let bytes = match transport {
                #[cfg(not(target_arch = "wasm32"))]
                Transport::Direct(_) => direct_bytes(builder, limit.0).await?,
                Transport::Relay(relay) => {
                    let (method, path, body) = relay_parts(builder)?;
                    let route = relay.current();
                    match lane {
                        Some(lane) => {
                            lane.over(route)
                                .bulk_bytes(&method, &path, body, limit.0)
                                .await
                        }
                        None => route.raw_bytes(&method, &path, body, limit.0).await,
                    }
                    .map_err(CallFailure::Relay)?
                }
            };
            finish(bytes).await
        };
        let failed = |failure| CallError {
            forge: self.name(),
            method: method.clone(),
            path: path.clone(),
            failure: Box::new(failure),
        };
        #[cfg(not(target_arch = "wasm32"))]
        let result = AbortOnDropHandle::new(runtime().spawn(perform))
            .await
            .map_err(|error| failed(CallFailure::Task(error)))?;
        #[cfg(target_arch = "wasm32")]
        let result = perform.await;
        result.map_err(failed)
    }

    pub(crate) fn prefetch_state(&self) {
        let (tx, rx) = tokio::sync::oneshot::channel();
        {
            let mut slot = self
                .initial_state
                .lock()
                .expect("invariant: initial_state mutex is never poisoned");
            if !matches!(*slot, InitialState::Empty) {
                return;
            }
            *slot = InitialState::Pending(rx);
        }
        let client = Self {
            name: Arc::clone(&self.name),
            http: self.http.clone(),
            transport: self.transport.clone(),
            initial_state: Arc::new(std::sync::Mutex::new(InitialState::Empty)),
            lane: None,
        };
        runtime().spawn(async move {
            let result = client.fetch_state().await;
            if tx.send(result).is_err() {
                tracing::trace!("prefetched state was no longer needed");
            }
        });
    }

    pub(crate) async fn resume_state(
        &self,
        since: artisan_api::Seq,
    ) -> Result<(State, bool), CallError> {
        #[derive(serde::Deserialize)]
        struct Coverage {
            resumed_from: Option<artisan_api::Seq>,
        }
        self.call_decoded(
            self.request(reqwest::Method::GET, "/state")
                .query(&[("compact", "true"), ("desktop_approval", "true")])
                .query(&[("resume", since)]),
            BodyLimit::ANSWER,
            move |bytes| {
                let state = decode_state(&bytes)?;
                let coverage: Coverage =
                    serde_json::from_slice(&bytes).map_err(CallFailure::Decode)?;
                Ok((state, coverage.resumed_from == Some(since)))
            },
        )
        .await
    }

    pub(crate) async fn sidebar_state(&self) -> Result<State, CallError> {
        self.call_decoded(
            self.request(reqwest::Method::GET, "/state")
                .query(&[("compact", "true"), ("view", "sidebar")]),
            BodyLimit::ANSWER,
            |bytes| decode_state(&bytes),
        )
        .await
    }

    async fn fetch_state(&self) -> Result<State, CallError> {
        self.call_decoded(
            self.request(reqwest::Method::GET, "/state")
                .query(&[("compact", "true"), ("desktop_approval", "true")]),
            BodyLimit::ANSWER,
            |bytes| decode_state(&bytes),
        )
        .await
    }

    fn take_initial_state(&self) -> InitialState {
        std::mem::replace(
            &mut *self
                .initial_state
                .lock()
                .expect("invariant: initial_state mutex is never poisoned"),
            InitialState::Empty,
        )
    }

    pub(super) fn discard_prefetched_state(&self) {
        drop(self.take_initial_state());
    }

    pub async fn state(&self) -> Result<State, CallError> {
        match self.take_initial_state() {
            InitialState::Pending(rx) => match rx.await {
                Ok(result) => result,
                Err(_dropped) => self.fetch_state().await,
            },
            InitialState::Empty => self.fetch_state().await,
        }
    }

    pub async fn refresh_transcript(
        &self,
        thread: &ThreadId,
        query: &ItemsQuery,
        since: artisan_api::Seq,
    ) -> Result<Option<ItemsPage>, CallError> {
        self.call(
            self.request(
                reqwest::Method::GET,
                &format!("/threads/{thread}/transcript"),
            )
            .query(query)
            .query(&[("compact", "true")])
            .query(&[("resume", since)]),
        )
        .await
    }

    pub async fn transcript(
        &self,
        thread: &ThreadId,
        query: &ItemsQuery,
    ) -> Result<ItemsPage, CallError> {
        self.call(
            self.request(
                reqwest::Method::GET,
                &format!("/threads/{thread}/transcript"),
            )
            .query(query)
            .query(&[("compact", "true")]),
        )
        .await
    }

    pub async fn work(
        &self,
        thread: &ThreadId,
        query: &ItemsQuery,
    ) -> Result<ItemsPage, CallError> {
        self.call(
            self.request(reqwest::Method::GET, &format!("/threads/{thread}/work"))
                .query(query)
                .query(&[("compact", "true")]),
        )
        .await
    }

    pub async fn agent_items(
        &self,
        thread: &ThreadId,
        agent: &ItemId,
        query: &ItemsQuery,
    ) -> Result<ItemsPage, CallError> {
        self.call(
            self.request(
                reqwest::Method::GET,
                &format!("/threads/{thread}/agents/{agent}/items"),
            )
            .query(query)
            .query(&[("compact", "true")]),
        )
        .await
    }

    pub async fn mutate_mcp(
        &self,
        mutation: &artisan_api::McpMutation,
    ) -> Result<Vec<artisan_api::McpServer>, CallError> {
        self.call(self.json(reqwest::Method::PATCH, "/mcp", mutation))
            .await
    }

    pub(crate) async fn pair_browser(&self) -> Result<artisan_api::BrowserPairCode, CallError> {
        self.call(self.request(reqwest::Method::POST, "/browsers/pair"))
            .await
    }

    pub(crate) async fn remove_browser(
        &self,
        browser: &artisan_api::BrowserId,
    ) -> Result<(), CallError> {
        self.call_empty(self.request(reqwest::Method::DELETE, &format!("/browsers/{browser}")))
            .await
    }

    pub(crate) async fn mcp_sign_in_start(
        &self,
        start: &artisan_api::McpSignInStart,
    ) -> Result<artisan_api::McpSignInStarted, CallError> {
        self.call(self.json(reqwest::Method::POST, "/mcp/sign-in/start", start))
            .await
    }

    pub(crate) async fn mcp_sign_in_finish(
        &self,
        finish: &artisan_api::McpSignInFinish,
    ) -> Result<String, CallError> {
        self.call(self.json(reqwest::Method::POST, "/mcp/sign-in/finish", finish))
            .await
    }

    pub(crate) async fn mcp_sign_in_cancel(&self, state: &str) -> Result<(), CallError> {
        self.call_empty(self.json(
            reqwest::Method::POST,
            "/mcp/sign-in/cancel",
            &serde_json::json!({ "state": state }),
        ))
        .await
    }

    pub async fn mcp_sign_out(&self, out: &artisan_api::McpSignOut) -> Result<(), CallError> {
        self.call_empty(self.json(reqwest::Method::POST, "/mcp/sign-out", out))
            .await
    }

    pub(crate) async fn set_model_config(
        &self,
        config: &artisan_api::EngineConfig,
    ) -> Result<artisan_api::EngineConfig, CallError> {
        self.call(self.json(
            reqwest::Method::PUT,
            &format!("/engines/{}/model-config", config.engine),
            config,
        ))
        .await
    }

    pub async fn set_default_engine(
        &self,
        engine: EngineId,
    ) -> Result<artisan_api::EngineConfig, CallError> {
        self.call(self.json(
            reqwest::Method::PUT,
            &format!("/engines/{engine}/default-access"),
            &artisan_api::FullAccess::Full,
        ))
        .await
    }

    pub async fn manage_daemon(
        &self,
        command: &artisan_api::daemon::control::Manage,
    ) -> Result<artisan_api::daemon::control::Report, CallError> {
        self.call(self.json(reqwest::Method::POST, "/daemon", command))
            .await
    }

    pub async fn set_setting(
        &self,
        key: &str,
        value: &serde_json::Value,
    ) -> Result<SettingAck, CallError> {
        self.call_decoded(
            self.json(reqwest::Method::PUT, &format!("/settings/{key}"), value),
            BodyLimit::ANSWER,
            |bytes| {
                if bytes.is_empty() {
                    return Ok(SettingAck::Unversioned);
                }
                serde_json::from_slice::<artisan_api::SettingSaved>(&bytes)
                    .map(|saved| SettingAck::Revision(saved.revision))
                    .map_err(CallFailure::Decode)
            },
        )
        .await
    }

    pub async fn create_project(&self, request: &CreateProject) -> Result<Project, CallError> {
        self.call(self.json(reqwest::Method::POST, "/projects", request))
            .await
    }

    pub async fn remove_project(&self, project: &ProjectId) -> Result<(), CallError> {
        self.call_empty(self.request(reqwest::Method::DELETE, &format!("/projects/{project}")))
            .await
    }

    pub async fn create_thread(&self, request: &CreateThread) -> Result<Thread, CallError> {
        self.call(self.json(reqwest::Method::POST, "/threads", request))
            .await
    }

    pub async fn threads(
        &self,
        query: &artisan_api::ThreadsQuery,
    ) -> Result<artisan_api::ThreadsPage, CallError> {
        self.call(
            self.request(reqwest::Method::GET, "/threads")
                .query(query)
                .query(&[("compact", "true")]),
        )
        .await
    }

    pub async fn text_search(
        &self,
        query: &artisan_api::TextSearchQuery,
    ) -> Result<artisan_api::TextSearchPage, CallError> {
        #[derive(serde::Deserialize)]
        #[serde(untagged)]
        enum Answer {
            Page(artisan_api::TextSearchPage),
            Released(Vec<artisan_api::TextHit>),
        }
        let answer = self
            .call(
                self.request(reqwest::Method::GET, "/search/text")
                    .query(query),
            )
            .await?;
        Ok(match answer {
            Answer::Page(page) => page,
            Answer::Released(hits) => artisan_api::TextSearchPage {
                hits,
                coverage: artisan_api::SearchCoverage::Complete,
            },
        })
    }

    pub async fn thread(&self, id: &ThreadId) -> Result<Thread, CallError> {
        self.call(self.request(reqwest::Method::GET, &format!("/threads/{id}")))
            .await
    }

    pub(crate) async fn update_thread(
        &self,
        id: &ThreadId,
        update: &UpdateThread,
    ) -> Result<Thread, CallError> {
        self.call(self.json(reqwest::Method::PATCH, &format!("/threads/{id}"), update))
            .await
    }

    pub async fn send_message(
        &self,
        thread: &ThreadId,
        message: &SendMessage,
    ) -> Result<Item, CallError> {
        self.call(self.json(
            reqwest::Method::POST,
            &format!("/threads/{thread}/messages"),
            message,
        ))
        .await
    }

    pub(crate) async fn inspector(
        &self,
        id: &ThreadId,
        previous: Option<&artisan_api::InspectorSummary>,
    ) -> Result<artisan_api::InspectorSummary, CallError> {
        let known = previous
            .map(|summary| summary.outline_revision)
            .filter(|revision| *revision > 0);
        let mut summary: artisan_api::InspectorSummary = self
            .call(
                self.request(reqwest::Method::GET, &format!("/threads/{id}/inspector"))
                    .query(&artisan_api::InspectorQuery { outline: known }),
            )
            .await?;
        if let Some(previous) = previous
            && known == Some(summary.outline_revision)
        {
            summary.outline.clone_from(&previous.outline);
        }
        Ok(summary)
    }

    pub(crate) async fn content_range(
        &self,
        source: &artisan_api::ContentRef,
        offset: u64,
        limit: u32,
    ) -> Result<artisan_api::ContentRange, RangeError> {
        self.content_page(source, offset, limit)
            .await
            .map(|(range, _bytes)| range)
    }

    #[expect(
        clippy::suspicious_operation_groupings,
        reason = "range totals are checked against the reference's byte count on purpose"
    )]
    async fn content_page(
        &self,
        source: &artisan_api::ContentRef,
        offset: u64,
        limit: u32,
    ) -> Result<(artisan_api::ContentRange, usize), RangeError> {
        let source_id = source.id.clone();
        if !source.id.is_valid() {
            return Err(RangeError::InvalidSource { source_id });
        }
        if offset > source.bytes
            || !(4..=artisan_api::RESOURCE_RANGE_BYTES).contains(&(limit as usize))
        {
            return Err(RangeError::InvalidRange {
                source_id,
                offset,
                limit: u64::from(limit),
            });
        }
        let expected = source.clone();
        self.call_decoded(
            self.request(reqwest::Method::GET, &format!("/content/{}", source.id))
                .query(&artisan_api::ContentQuery {
                    offset,
                    limit: Some(limit),
                }),
            BodyLimit::of(limit as usize * 6 + 4096),
            move |bytes| {
                let mut range: artisan_api::ContentRange =
                    serde_json::from_slice(&bytes).map_err(CallFailure::Decode)?;
                if !(range.id == expected.id
                    && range.total == expected.bytes
                    && range.start <= offset
                    && offset - range.start <= 3
                    && range.end <= range.total
                    && range.end >= range.start
                    && range.end - range.start == range.text.len() as u64
                    && range.text.len() <= limit as usize
                    && (range.end > offset || offset == expected.bytes))
                {
                    return Err(CallFailure::Inconsistent {
                        check: "source range",
                    });
                }
                range.text.shrink_to_fit();
                Ok((range, bytes.len()))
            },
        )
        .await
        .map_err(|source| RangeError::Call {
            source_id,
            offset,
            source,
        })
    }

    #[expect(
        clippy::suspicious_operation_groupings,
        reason = "range totals are checked against the reference's record count on purpose"
    )]
    pub(crate) async fn collection_range<T: DeserializeOwned + Send + 'static>(
        &self,
        reference: &artisan_api::CollectionRef,
        offset: u64,
        limit: u32,
    ) -> Result<artisan_api::CollectionRange<T>, RangeError> {
        let source_id = reference.source.id.clone();
        if !reference.source.id.is_valid() {
            return Err(RangeError::InvalidSource { source_id });
        }
        if offset > reference.count || !(1..=artisan_api::COLLECTION_RANGE_ENTRIES).contains(&limit)
        {
            return Err(RangeError::InvalidRange {
                source_id,
                offset,
                limit: u64::from(limit),
            });
        }
        let expected = reference.clone();
        self.call_decoded(
            self.request(
                reqwest::Method::GET,
                &format!("/content/{}/records", reference.source.id),
            )
            .query(&artisan_api::CollectionQuery {
                offset,
                limit: Some(limit),
            }),
            BodyLimit::of(artisan_api::COLLECTION_RANGE_BYTES * 6 + 4096),
            move |bytes| {
                let range: artisan_api::CollectionRange<T> =
                    serde_json::from_slice(&bytes).map_err(CallFailure::Decode)?;
                if !(range.source == expected.source
                    && range.total == expected.count
                    && range.start == offset
                    && range.end >= offset
                    && range.end <= expected.count
                    && range.end - offset == range.records.len() as u64
                    && range.records.len() <= limit as usize
                    && (range.end > offset || offset == expected.count))
                {
                    return Err(CallFailure::Inconsistent {
                        check: "collection range",
                    });
                }
                Ok(range)
            },
        )
        .await
        .map_err(|source| RangeError::Call {
            source_id,
            offset,
            source,
        })
    }

    #[expect(
        clippy::suspicious_operation_groupings,
        reason = "leaf offsets are checked against the source's byte count on purpose"
    )]
    pub(crate) async fn source_index_range(
        &self,
        source: &artisan_api::ContentRef,
        format: artisan_api::SourceIndexFormat,
        offset: Option<u64>,
        limit: u32,
    ) -> Result<artisan_api::SourceIndexRange, RangeError> {
        let source_id = source.id.clone();
        if !source.id.is_valid() {
            return Err(RangeError::InvalidSource { source_id });
        }
        if !(1..=artisan_api::SOURCE_INDEX_PAGE_LEAVES).contains(&limit) {
            return Err(RangeError::InvalidRange {
                source_id,
                offset: offset.unwrap_or(0),
                limit: u64::from(limit),
            });
        }
        let expected = source.clone();
        self.call_decoded(
            self.request(
                reqwest::Method::GET,
                &format!("/content/{}/index", source.id),
            )
            .query(&artisan_api::SourceIndexQuery {
                format,
                offset,
                limit: Some(limit),
            }),
            BodyLimit::of(65536),
            move |bytes| {
                let range: artisan_api::SourceIndexRange =
                    serde_json::from_slice(&bytes).map_err(CallFailure::Decode)?;
                if !(range.index.source == expected
                    && range.index.format == format
                    && range.index.version == artisan_api::SOURCE_INDEX_VERSION
                    && range.index.metadata.id.is_valid()
                    && range.start <= range.end
                    && range.end <= range.index.leaves
                    && range.end - range.start == range.leaves.len() as u64
                    && range.leaves.len() <= limit as usize
                    && offset.is_none_or(|offset| range.start == offset.min(range.index.leaves))
                    && (offset.is_some() || range.end == range.index.leaves))
                {
                    return Err(CallFailure::Inconsistent {
                        check: "semantic source header",
                    });
                }
                let leaves_consistent = range.leaves.iter().enumerate().all(|(index, leaf)| {
                    leaf.ordinal == range.start + index as u64
                        && leaf.source_start <= leaf.source_end
                        && leaf.source_end <= expected.bytes
                        && leaf.metadata_start < leaf.metadata_end
                        && leaf.metadata_end <= range.index.metadata.bytes
                });
                if !leaves_consistent {
                    return Err(CallFailure::Inconsistent {
                        check: "semantic leaf descriptor",
                    });
                }
                Ok(range)
            },
        )
        .await
        .map_err(|source| RangeError::Call {
            source_id,
            offset: offset.unwrap_or(0),
            source,
        })
    }

    pub async fn copy_content(
        &self,
        source: &artisan_api::ContentRef,
    ) -> Result<String, CopyContentError> {
        let source_id = source.id.clone();
        let mut text = String::new();
        let mut transfer = content::Transfer::new(self, source);
        let mut offset = 0;
        while offset < source.bytes {
            let range = transfer
                .read(offset)
                .await
                .map_err(|source| CopyContentError::Range {
                    source_id: source_id.clone(),
                    source,
                })?;
            if range.start != offset {
                return Err(CopyContentError::Noncontiguous {
                    source_id,
                    offset,
                    start: range.start,
                });
            }
            if offset == 0 {
                text = range.text;
            } else {
                let reserve = if range.end == source.bytes {
                    text.try_reserve_exact(range.text.len())
                } else {
                    text.try_reserve(range.text.len())
                };
                reserve.map_err(|source| CopyContentError::Allocate {
                    source_id: source_id.clone(),
                    offset,
                    source,
                })?;
                text.push_str(&range.text);
            }
            offset = range.end;
        }
        Ok(text)
    }

    async fn export_range(
        transfer: &mut content::Transfer<'_>,
        source: &artisan_api::ContentRef,
        offset: u64,
    ) -> Result<artisan_api::ContentRange, ExportContentError> {
        let range = transfer
            .read(offset)
            .await
            .map_err(|error| ExportContentError::Range {
                source_id: source.id.clone(),
                source: error,
            })?;
        if range.start != offset {
            return Err(ExportContentError::Noncontiguous {
                source_id: source.id.clone(),
                offset,
                start: range.start,
            });
        }
        Ok(range)
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub async fn export_content(
        &self,
        source: &artisan_api::ContentRef,
        path: std::path::PathBuf,
    ) -> Result<(), ExportContentError> {
        use std::io::Write as _;
        let parent = path
            .parent()
            .ok_or_else(|| ExportContentError::NoParent { path: path.clone() })?
            .to_owned();
        let task = |path: &std::path::PathBuf| {
            let path = path.clone();
            move |source| ExportContentError::Task { path, source }
        };
        let mut file = runtime()
            .spawn_blocking(move || tempfile::NamedTempFile::new_in(parent))
            .await
            .map_err(task(&path))?
            .map_err(|source| ExportContentError::Create {
                path: path.clone(),
                source,
            })?;
        let mut transfer = content::Transfer::new(self, source);
        let mut offset = 0;
        while offset < source.bytes {
            let range = Self::export_range(&mut transfer, source, offset).await?;
            offset = range.end;
            file = runtime()
                .spawn_blocking(move || file.write_all(range.text.as_bytes()).map(|()| file))
                .await
                .map_err(task(&path))?
                .map_err(|source| ExportContentError::Write {
                    path: path.clone(),
                    source,
                })?;
        }
        let destination = path.clone();
        runtime()
            .spawn_blocking(move || {
                file.flush().map_err(|source| ExportContentError::Write {
                    path: destination.clone(),
                    source,
                })?;
                file.persist(&destination)
                    .map(drop)
                    .map_err(|error| ExportContentError::Persist {
                        path: destination,
                        source: error.error,
                    })
            })
            .await
            .map_err(task(&path))?
    }

    #[cfg(target_arch = "wasm32")]
    pub async fn export_content(
        &self,
        source: &artisan_api::ContentRef,
        path: std::path::PathBuf,
    ) -> Result<(), ExportContentError> {
        let name = path.file_name().map_or_else(
            || path.to_string_lossy().into_owned(),
            |name| name.to_string_lossy().into_owned(),
        );
        let parts = js_sys::Array::new();
        let mut transfer = content::Transfer::new(self, source);
        let mut offset = 0;
        while offset < source.bytes {
            let range = Self::export_range(&mut transfer, source, offset).await?;
            parts.push(&wasm_bindgen::JsValue::from_str(&range.text));
            offset = range.end;
        }
        super::browser_download::text(&name, &parts)
            .map_err(|source| ExportContentError::Download { name, source })
    }

    pub async fn item(&self, id: &ItemId) -> Result<Item, CallError> {
        self.call(self.request(reqwest::Method::GET, &format!("/items/{id}")))
            .await
    }

    pub(crate) async fn settle_thread(
        &self,
        id: &ThreadId,
        observed_seq: artisan_api::Seq,
    ) -> Result<Thread, CallError> {
        self.call(self.json(
            reqwest::Method::POST,
            &format!("/threads/{id}/settle"),
            &artisan_api::SettleThread { observed_seq },
        ))
        .await
    }

    pub(crate) async fn mark_unread(&self, id: &ThreadId) -> Result<Thread, CallError> {
        self.call(self.request(reqwest::Method::POST, &format!("/threads/{id}/unread")))
            .await
    }

    pub(crate) async fn dismiss_database_rollback(&self) -> Result<(), CallError> {
        self.call_empty(self.request(reqwest::Method::DELETE, "/database-rollback"))
            .await
    }

    pub(crate) async fn update_forge(&self) -> Result<(), CallError> {
        self.call_empty(self.request(reqwest::Method::POST, artisan_api::UPDATE_PATH))
            .await
    }

    pub async fn cancel(&self, thread: &ThreadId) -> Result<(), CallError> {
        self.call_empty(self.request(reqwest::Method::POST, &format!("/threads/{thread}/cancel")))
            .await
    }

    pub async fn cancel_restart(
        &self,
        thread: &ThreadId,
        run: &artisan_api::RunId,
        due: artisan_api::Timestamp,
    ) -> Result<(), CallError> {
        self.call_empty(self.request(
            reqwest::Method::DELETE,
            &format!("/threads/{thread}/restarts/{run}/{due}"),
        ))
        .await
    }

    pub async fn continue_turn(&self, thread: &ThreadId) -> Result<(), CallError> {
        self.call_empty(self.request(
            reqwest::Method::POST,
            &format!("/threads/{thread}/continue"),
        ))
        .await
    }

    pub async fn queue_message(
        &self,
        thread: &ThreadId,
        message: &SendMessage,
    ) -> Result<artisan_api::Queued, CallError> {
        self.call(self.json(
            reqwest::Method::POST,
            &format!("/threads/{thread}/queue"),
            message,
        ))
        .await
    }

    pub async fn queued_message(
        &self,
        thread: &ThreadId,
        item: &ItemId,
    ) -> Result<SendMessage, CallError> {
        self.call(self.request(
            reqwest::Method::GET,
            &format!("/threads/{thread}/queue/{item}"),
        ))
        .await
    }

    pub async fn remove_queued(&self, thread: &ThreadId, item: &ItemId) -> Result<(), CallError> {
        self.call_empty(self.request(
            reqwest::Method::DELETE,
            &format!("/threads/{thread}/queue/{item}"),
        ))
        .await
    }

    pub async fn change_queued(
        &self,
        thread: &ThreadId,
        item: &ItemId,
        change: &artisan_api::QueuedChange,
    ) -> Result<(), CallError> {
        self.call_empty(self.json(
            reqwest::Method::PATCH,
            &format!("/threads/{thread}/queue/{item}"),
            change,
        ))
        .await
    }

    pub async fn clear_goal(&self, thread: &ThreadId) -> Result<(), CallError> {
        self.call_empty(self.request(
            reqwest::Method::POST,
            &format!("/threads/{thread}/goal/clear"),
        ))
        .await
    }

    pub(crate) async fn reply_editor_call(
        &self,
        id: &str,
        reply: &artisan_api::EditorReply,
    ) -> Result<(), CallError> {
        self.call_empty(self.json(reqwest::Method::POST, &format!("/editor/calls/{id}"), reply))
            .await
    }

    pub async fn answer(&self, item: &ItemId, answer: &Answer) -> Result<(), CallError> {
        self.call_empty(self.json(
            reqwest::Method::POST,
            &format!("/items/{item}/answer"),
            answer,
        ))
        .await
    }

    pub async fn draft(&self, scope: &str) -> Result<artisan_api::DraftSnapshot, CallError> {
        self.call(self.request(reqwest::Method::GET, &format!("/drafts/{scope}")))
            .await
    }

    pub async fn set_draft(
        &self,
        scope: &str,
        value: &artisan_api::WriteDraft,
    ) -> Result<artisan_api::DraftWriteResult, CallError> {
        self.call(self.json(reqwest::Method::PUT, &format!("/drafts/{scope}"), value))
            .await
    }

    pub async fn put_blob(&self, webp: Vec<u8>) -> Result<BlobRef, CallError> {
        self.call(self.request(reqwest::Method::PUT, "/blobs").body(webp))
            .await
    }

    pub async fn put_upload(
        &self,
        name: &str,
        contents: Vec<u8>,
    ) -> Result<artisan_api::UploadedFile, CallError> {
        self.call(
            self.request(reqwest::Method::PUT, "/uploads")
                .query(&[("name", name)])
                .body(contents),
        )
        .await
    }

    pub async fn blob(&self, hash: &BlobHash, size: ImageSize) -> Result<Vec<u8>, CallError> {
        self.call_bytes(
            self.request(reqwest::Method::GET, &format!("/blobs/{hash}"))
                .query(size.edge().map(|edge| ("edge", edge)).as_slice()),
            BodyLimit::BLOB,
        )
        .await
    }

    async fn engine_details<T: DeserializeOwned + Send + 'static>(
        &self,
        request: Request,
    ) -> Result<T, CallError> {
        let result = self.call(request).await;
        if result.is_err() {
            crate::core::runtime::defer(std::time::Duration::from_secs(1)).await;
        }
        result
    }

    pub(crate) async fn engines_compact(&self) -> Result<Vec<EngineStatus>, CallError> {
        self.engine_details(
            self.request(reqwest::Method::GET, "/engines")
                .query(&[("compact", "true")]),
        )
        .await
    }

    pub(crate) async fn engine_commands(
        &self,
        engine: EngineId,
    ) -> Result<Vec<artisan_api::SlashCommand>, CallError> {
        self.engine_details(
            self.request(reqwest::Method::GET, &format!("/engines/{engine}/commands")),
        )
        .await
    }

    pub async fn token_history(&self) -> Result<Vec<artisan_api::TokenBucket>, CallError> {
        self.call(self.request(reqwest::Method::GET, "/usage/tokens"))
            .await
    }

    pub async fn engine_action(
        &self,
        engine: EngineId,
        command: &artisan_api::EngineCommand,
    ) -> Result<EngineStatus, CallError> {
        self.call(self.json(
            reqwest::Method::POST,
            &format!("/engines/{engine}/commands"),
            command,
        ))
        .await
    }

    pub(crate) async fn project_icon(
        &self,
        project: &ProjectId,
    ) -> Result<Option<BlobRef>, CallError> {
        self.call(self.request(reqwest::Method::GET, &format!("/projects/{project}/icon")))
            .await
    }

    pub(crate) async fn project_repository(
        &self,
        project: &ProjectId,
    ) -> Result<Option<artisan_api::ProjectRepository>, CallError> {
        self.call(self.request(
            reqwest::Method::GET,
            &format!("/projects/{project}/repository"),
        ))
        .await
    }

    pub(crate) async fn skill_catalog(&self) -> Result<Vec<artisan_api::CatalogSkill>, CallError> {
        self.call(self.request(reqwest::Method::GET, "/skills/catalog"))
            .await
    }

    pub async fn skill_action(
        &self,
        id: &str,
        action: artisan_api::SkillAction,
    ) -> Result<Vec<artisan_api::CatalogSkill>, CallError> {
        self.call(self.request(
            reqwest::Method::POST,
            &format!("/skills/{id}/{}", action.as_str()),
        ))
        .await
    }

    pub async fn marketplace_search(
        &self,
        query: &str,
    ) -> Result<Vec<artisan_api::Listing>, CallError> {
        self.call(
            self.request(reqwest::Method::GET, "/marketplace/search")
                .query(&[("q", query)]),
        )
        .await
    }

    pub async fn marketplace_install(
        &self,
        id: &str,
    ) -> Result<Vec<artisan_api::CatalogSkill>, CallError> {
        let install = artisan_api::InstallListing { id: id.to_owned() };
        self.call(self.json(reqwest::Method::POST, "/marketplace/install", &install))
            .await
    }

    pub(crate) async fn global_prompt(&self) -> Result<artisan_api::GlobalPrompt, CallError> {
        self.call(self.request(reqwest::Method::GET, "/prompt"))
            .await
    }

    pub async fn save_global_prompt(
        &self,
        save: &artisan_api::SavePrompt,
    ) -> Result<artisan_api::GlobalPrompt, CallError> {
        self.call(self.json(reqwest::Method::PUT, "/prompt", save))
            .await
    }

    pub async fn resolve_global_prompt(
        &self,
        resolution: &artisan_api::ResolvePrompt,
    ) -> Result<artisan_api::GlobalPrompt, CallError> {
        self.call(self.json(reqwest::Method::POST, "/prompt/resolve", resolution))
            .await
    }

    pub async fn memories(&self) -> Result<Vec<artisan_api::MemorySummary>, CallError> {
        self.call(self.request(reqwest::Method::GET, "/memories"))
            .await
    }

    pub async fn memory(
        &self,
        scope: &artisan_api::MemoryScope,
        name: &str,
    ) -> Result<artisan_api::Memory, CallError> {
        self.call(self.request(reqwest::Method::GET, &scope.path(name)))
            .await
    }

    pub async fn revise_memory(
        &self,
        scope: &artisan_api::MemoryScope,
        name: &str,
        revision: &artisan_api::ReviseMemory,
    ) -> Result<artisan_api::Memory, CallError> {
        self.call(self.json(reqwest::Method::PUT, &scope.path(name), revision))
            .await
    }

    pub async fn forget_memory(
        &self,
        scope: &artisan_api::MemoryScope,
        name: &str,
    ) -> Result<(), CallError> {
        self.call_empty(self.request(reqwest::Method::DELETE, &scope.path(name)))
            .await
    }

    pub async fn desktop(
        &self,
        request: &artisan_api::desktop::Request,
    ) -> Result<artisan_api::desktop::Reply, CallError> {
        self.call(self.json(reqwest::Method::POST, "/desktop", request))
            .await
    }

    pub(crate) async fn desktop_session(&self, body: Vec<u8>) -> Result<Vec<u8>, CallError> {
        self.call_bytes(
            self.request(
                reqwest::Method::POST,
                artisan_api::desktop::shared::SESSION_PATH,
            )
            .body(body),
            BodyLimit::RESOURCE,
        )
        .await
    }

    pub async fn open_folders(
        &self,
    ) -> Result<Result<artisan_folders::Opened, artisan_folders::Failure>, CallError> {
        self.call(self.request(reqwest::Method::POST, "/fs/folders/open"))
            .await
    }

    pub async fn folders(
        &self,
        selection: artisan_folders::Selection,
    ) -> Result<Result<Vec<artisan_folders::Folder>, artisan_folders::Failure>, CallError> {
        self.call(self.json(reqwest::Method::POST, "/fs/folders/list", &selection))
            .await
    }

    pub async fn close_folders(
        &self,
        session: artisan_folders::SessionId,
    ) -> Result<(), CallError> {
        self.call_empty(self.json(reqwest::Method::POST, "/fs/folders/close", &session))
            .await
    }

    pub async fn create_from_folder(
        &self,
        id: &ProjectId,
        selection: artisan_folders::Selection,
    ) -> Result<Result<Project, artisan_folders::Failure>, CallError> {
        self.call(self.json(
            reqwest::Method::POST,
            &format!("/projects/{id}/folder"),
            &selection,
        ))
        .await
    }

    pub async fn list_dir(&self, path: Option<&str>) -> Result<DirListing, CallError> {
        let mut request = self.request(reqwest::Method::GET, "/fs/list");
        if let Some(path) = path {
            request = request.query(&[("path", path)]);
        }
        self.call(request).await
    }

    pub(crate) async fn pair(&self, request: &PairRequest) -> Result<PairResponse, CallError> {
        self.call(self.json(reqwest::Method::POST, "/pair", request))
            .await
    }
}

#[cfg(not(target_arch = "wasm32"))]
async fn direct_bytes(
    builder: reqwest::RequestBuilder,
    limit: usize,
) -> Result<Vec<u8>, CallFailure> {
    let (client, request) = builder.timeout(RESPONSE_TIMEOUT).build_split();
    let response = client
        .execute(request.map_err(CallFailure::Build)?)
        .await
        .map_err(CallFailure::Reach)?;
    let response = check(response).await.map_err(CallFailure::Answer)?;
    read_body(response, limit).await.map_err(CallFailure::Read)
}

fn relay_parts(
    builder: reqwest::RequestBuilder,
) -> Result<(String, String, Option<serde_json::Value>), CallFailure> {
    let built = builder.build().map_err(CallFailure::Build)?;
    let method = built.method().as_str().to_owned();
    let url = built.url();
    let mut path = url.path().to_owned();
    if let Some(query) = url.query()
        && !query.is_empty()
    {
        path.push('?');
        path.push_str(query);
    }
    let content_type = match built
        .headers()
        .get("content-type")
        .filter(|value| !value.is_empty())
    {
        None => "application/octet-stream",
        Some(value) => value
            .to_str()
            .expect("invariant: the Editor's requests carry ASCII content types"),
    };
    let raw = built
        .body()
        .map(|body| body.as_bytes().ok_or(CallFailure::StreamingBody))
        .transpose()?;
    let body = match raw {
        None | Some([]) => None,
        Some(bytes) if content_type.starts_with("application/json") => {
            Some(serde_json::from_slice(bytes).map_err(CallFailure::EncodeBody)?)
        }
        Some(bytes) => {
            use artisan_api::BYTES_ENVELOPE_KEY;
            use base64::Engine as _;
            use serde_json::Value;
            let b64u = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes);
            let envelope = Value::from_iter([
                ("content_type", Value::from(content_type)),
                ("b64u", Value::String(b64u)),
            ]);
            Some(Value::from_iter([(BYTES_ENVELOPE_KEY, envelope)]))
        }
    };
    Ok((method, path, body))
}

impl ForgeClient {
    pub(crate) async fn via_relay(
        request: crate::core::services::RelayDialRequest,
        ctx: &artisan_account::relay_client::RelayDialContext,
    ) -> Result<Self, RelayClientError> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let ctx = ctx.clone();
            AbortOnDropHandle::new(
                runtime().spawn(async move { Self::via_relay_inner(request, &ctx).await }),
            )
            .await
            .map_err(RelayClientError::Task)?
        }
        #[cfg(target_arch = "wasm32")]
        Self::via_relay_inner(request, ctx).await
    }

    async fn via_relay_inner(
        request: crate::core::services::RelayDialRequest,
        ctx: &artisan_account::relay_client::RelayDialContext,
    ) -> Result<Self, RelayClientError> {
        let reachable = if cfg!(target_arch = "wasm32") {
            &[][..]
        } else {
            &request.endpoints[..]
        };
        let attempts = artisan_account::connector::ladder(reachable, Some(&ctx.relay_base_url));
        let mut admission = artisan_account::relay_client::InitialTicket::Issued {
            ticket: &request.ticket,
            cnf_secret: &request.cnf_secret,
        };
        let (carrier, relay) = artisan_account::connector::race(attempts, |carrier| {
            artisan_account::relay_client::RelayClient::connect(
                carrier,
                &request.account_id,
                &request.machine_id,
                admission.take(),
                &request.forge_ed25519_b64u,
                artisan_account::relay_client::TicketIssuer::Person {
                    core: ctx.core.clone(),
                    session: ctx.session.clone(),
                },
            )
        })
        .await
        .map_err(|failures| {
            RelayClientError::Connect(artisan_account::connector::Unreached {
                machine: request.machine_id.clone(),
                failures,
            })
        })?;
        tracing::info!(machine = %request.machine_id, %carrier, "connected to the Forge");
        let relay = Arc::new(relay);
        #[cfg(not(target_arch = "wasm32"))]
        if matches!(
            carrier,
            artisan_account::relay_client::Carrier::Relay { .. }
        ) {
            let upgrading = Arc::clone(&relay);
            let machine = request.machine_id.clone();
            runtime().spawn(async move {
                match upgrading
                    .punch(artisan_account::stun::CLOUDFLARE_STUN)
                    .await
                {
                    Ok(forge) => {
                        tracing::info!(%machine, %forge, "moved off the Relay onto a punched path");
                    }
                    Err(error) => tracing::info!(
                        %machine,
                        error = diagnostics::chain(&error),
                        "no punched path; staying on the Relay"
                    ),
                }
            });
        }
        Ok(Self {
            name: Arc::new(std::sync::RwLock::new(ForgeName::Unnamed)),
            http: reqwest::Client::new(),
            transport: Transport::Relay(Arc::new(routes::Routes::new(relay, None))),
            initial_state: Arc::new(std::sync::Mutex::new(InitialState::Empty)),
            lane: None,
        })
    }
}

pub(crate) async fn check(response: reqwest::Response) -> Result<reqwest::Response, ResponseError> {
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let body = read_body(response, REFUSAL_BYTES)
        .await
        .map_err(|source| ResponseError::Unreadable { status, source })?;
    match serde_json::from_slice::<ApiError>(&body) {
        Ok(error) => Err(ResponseError::Refused { status, error }),
        Err(_) => Err(ResponseError::Unexplained {
            status,
            body: String::from_utf8_lossy(&body).trim().to_owned(),
        }),
    }
}

fn decode_state(bytes: &[u8]) -> Result<State, CallFailure> {
    #[derive(serde::Deserialize)]
    struct Version {
        protocol: u32,
        forge_version: String,
    }
    let version = match serde_json::from_slice::<State>(bytes) {
        Ok(state) if bytes.trim_ascii_start().starts_with(b"{") => {
            if state.protocol == artisan_api::PROTOCOL_VERSION {
                return Ok(state);
            }
            Version {
                protocol: state.protocol,
                forge_version: state.forge_version,
            }
        }
        decoded => {
            let version: Version = serde_json::from_slice(bytes).map_err(CallFailure::Decode)?;
            if version.protocol == artisan_api::PROTOCOL_VERSION {
                return decoded.map_err(CallFailure::Decode);
            }
            version
        }
    };
    Err(CallFailure::Incompatible {
        forge_version: version.forge_version,
        protocol: version.protocol,
    })
}

async fn read_body(response: reqwest::Response, limit: usize) -> Result<Vec<u8>, ReadBodyError> {
    use futures::StreamExt as _;
    if response
        .content_length()
        .is_some_and(|size| size > limit as u64)
    {
        return Err(ReadBodyError::TooLarge { limit });
    }
    let mut stream = response.bytes_stream();
    let mut bytes = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(ReadBodyError::Chunk)?;
        if bytes.len().saturating_add(chunk.len()) > limit {
            return Err(ReadBodyError::TooLarge { limit });
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

#[cfg(test)]
#[path = "../../tests/core/client/unit.rs"]
mod tests;
