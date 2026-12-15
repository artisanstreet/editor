use std::collections::HashSet;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use super::resource_cache::ResourceCache;
use serde::Deserialize;

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct MediaRequest {
    pub scope: String,
    pub path: String,
    pub from_home: bool,
    pub item: Option<Arc<str>>,
    pub size: artisan_api::ImageSize,
}

pub type MediaCause = Arc<dyn std::error::Error + Send + Sync>;

#[derive(Clone, Debug, thiserror::Error)]
pub enum MediaFailure {
    #[error("the file does not exist")]
    Missing,
    #[error("Forge did not answer")]
    ForgeUnreachable(#[source] MediaCause),
    #[error("the web server did not answer")]
    ServerUnreachable(#[source] MediaCause),
    #[error("the file could not be read")]
    Unreadable(#[source] MediaCause),
}

impl PartialEq for MediaFailure {
    fn eq(&self, other: &Self) -> bool {
        std::mem::discriminant(self) == std::mem::discriminant(other)
    }
}

impl Eq for MediaFailure {}

#[derive(Debug, thiserror::Error)]
#[error("the web server answered {status}")]
pub struct ServerStatus {
    status: u16,
}

pub(super) fn received(status: u16) -> Result<(), MediaLoadError> {
    match status {
        200..=299 => Ok(()),
        404 | 410 => Err(MediaLoadError::Fetch(MediaFailure::Missing)),
        status => Err(MediaLoadError::Fetch(MediaFailure::Unreadable(Arc::new(
            ServerStatus { status },
        )))),
    }
}

#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum MediaLoadError {
    #[error("the path is not valid")]
    Invalid,
    #[error(transparent)]
    Fetch(MediaFailure),
    #[error("the media is too large to keep in memory")]
    TooLarge,
}

impl From<editor_core::client::CallError> for MediaLoadError {
    fn from(error: editor_core::client::CallError) -> Self {
        use artisan_api::{ErrorCode, Failure, ResourceFailure, ThreadFailure};
        if error.too_large() {
            return Self::TooLarge;
        }
        if matches!(
            error.failure.as_ref(),
            editor_core::client::CallFailure::WriteResource { .. }
                | editor_core::client::CallFailure::Preview(_)
                | editor_core::client::CallFailure::Inconsistent { .. }
        ) {
            return Self::Fetch(MediaFailure::Unreadable(Arc::new(error)));
        }
        Self::Fetch(match error.refused() {
            Some(
                Failure::Resource(ResourceFailure::FileNotFound { .. })
                | Failure::Thread(ThreadFailure::NotFound { .. })
                | Failure::Legacy {
                    code: ErrorCode::NotFound,
                },
            ) => MediaFailure::Missing,
            Some(_) => MediaFailure::Unreadable(Arc::new(error)),
            None => MediaFailure::ForgeUnreachable(Arc::new(error)),
        })
    }
}

pub type MediaFetch = editor_core::runtime::BoxFuture<'static, Result<Arc<[u8]>, MediaLoadError>>;

static MEDIA_WORK: LazyLock<Arc<tokio::sync::Semaphore>> =
    LazyLock::new(|| Arc::new(tokio::sync::Semaphore::new(4)));

pub(super) async fn media_permit() -> tokio::sync::OwnedSemaphorePermit {
    Arc::clone(&MEDIA_WORK)
        .acquire_owned()
        .await
        .expect("invariant: the media work semaphore is never closed")
}

#[derive(Debug)]
pub struct MediaBytes {
    pub bytes: Arc<[u8]>,
    pub permit: tokio::sync::OwnedSemaphorePermit,
}

#[derive(Debug)]
pub struct PreviewInput {
    pub(super) data: editor_core::media::MediaData,
    permit: tokio::sync::OwnedSemaphorePermit,
}

impl PreviewInput {
    pub fn decode(
        self,
        images: &aqua::ImageAssets,
    ) -> Result<aqua::ImageHandle, aqua::ImageAssetError> {
        match self.data {
            editor_core::media::MediaData::Bytes(bytes) => {
                images.decode_preview_with_guard(bytes, self.permit)
            }
            #[cfg(not(target_arch = "wasm32"))]
            editor_core::media::MediaData::File(file) => {
                images.decode_preview_file_with_guard(file, self.permit)
            }
        }
    }
}

#[derive(Default)]
struct RemoteConsent(Mutex<HashSet<Arc<str>>>);

impl RemoteConsent {
    fn allows(&self, item: &str) -> bool {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(item)
    }

    fn allow(&self, item: Arc<str>) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(item);
    }
}

enum Loader {
    Forge {
        client: editor_core::client::ForgeClient,
        thread: artisan_api::ThreadId,
    },
    Bytes(Box<dyn Fn(MediaRequest) -> MediaFetch + Send + Sync>),
}

impl Loader {
    fn fetch(&self, request: MediaRequest) -> MediaFetch {
        match self {
            Self::Bytes(fetch) => fetch(request),
            Self::Forge { client, thread } => {
                let client = client.clone();
                let thread = thread.clone();
                Box::pin(async move {
                    client
                        .resource(
                            &thread,
                            &request.path,
                            request.from_home,
                            request.item.as_deref(),
                            request.size,
                        )
                        .await
                        .map(Arc::<[u8]>::from)
                        .map_err(MediaLoadError::from)
                })
            }
        }
    }
}

#[derive(Clone)]
pub struct MediaFetcher {
    scope: String,
    item: Option<Arc<str>>,
    owner: Arc<[u64]>,
    revision: u64,
    loader: Arc<Loader>,
    resources: Arc<ResourceCache>,
    remote: Arc<RemoteConsent>,
}

impl std::fmt::Debug for MediaFetcher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MediaFetcher").finish_non_exhaustive()
    }
}

impl MediaFetcher {
    pub fn new(
        scope: impl Into<String>,
        fetch: impl Fn(MediaRequest) -> MediaFetch + Send + Sync + 'static,
    ) -> Self {
        Self::with_loader(scope.into(), Loader::Bytes(Box::new(fetch)))
    }

    #[must_use]
    pub fn forge(
        scope: String,
        client: editor_core::client::ForgeClient,
        thread: artisan_api::ThreadId,
    ) -> Self {
        Self::with_loader(scope, Loader::Forge { client, thread })
    }

    fn with_loader(scope: String, loader: Loader) -> Self {
        Self {
            scope,
            item: None,
            owner: Arc::from([]),
            revision: 0,
            loader: Arc::new(loader),
            resources: ResourceCache::new(),
            remote: Arc::default(),
        }
    }

    pub(crate) fn waits_for_consent(&self, source: &MediaSource) -> bool {
        matches!(source.parsed(), Parsed::Url(_))
            && !self
                .item
                .as_deref()
                .is_some_and(|item| self.remote.allows(item))
    }

    pub(crate) fn allow_remote(&self) {
        if let Some(item) = &self.item {
            self.remote.allow(Arc::clone(item));
        }
    }

    #[must_use]
    pub fn owned_by(mut self, owner: &[u64], revision: u64) -> Self {
        self.owner = Arc::from(owner);
        self.revision = revision;
        self
    }

    #[must_use]
    pub fn showing(mut self, item: &str) -> Self {
        self.item = Some(Arc::from(item));
        self
    }

    pub fn owner(&self) -> &Arc<[u64]> {
        &self.owner
    }

    pub(crate) fn scope(&self) -> &str {
        &self.scope
    }

    pub fn resources(&self) -> &Arc<ResourceCache> {
        &self.resources
    }

    pub fn asset_owner(&self, part: &str, immutable: bool) -> String {
        if immutable {
            format!("resource-{}", self.resources.id())
        } else if self.owner.is_empty() {
            format!("{part}-revision-{}", self.revision)
        } else {
            format!(
                "resource-{}-{:?}-revision-{}",
                self.resources.id(),
                self.owner,
                self.revision
            )
        }
    }

    pub fn retain_resources(&self, owners: &[Vec<u64>]) {
        self.resources.retain_owners(owners);
    }

    pub fn close_resources(&self) {
        self.resources.close();
    }

    pub fn provider(&self) -> MediaProvider {
        MediaProvider {
            scope: self.scope.clone(),
            owner: self.resources.id(),
            loader: Arc::clone(&self.loader),
            item: self.item.clone(),
        }
    }
}

impl PartialEq for MediaFetcher {
    fn eq(&self, other: &Self) -> bool {
        self.scope == other.scope && self.resources.id() == other.resources.id()
    }
}

impl Eq for MediaFetcher {}

impl Hash for MediaFetcher {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.scope.hash(state);
        self.resources.id().hash(state);
    }
}

#[derive(Clone)]
pub struct MediaProvider {
    scope: String,
    owner: u64,
    loader: Arc<Loader>,
    item: Option<Arc<str>>,
}

impl std::fmt::Debug for MediaProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MediaProvider").finish_non_exhaustive()
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) enum Download<'a> {
    Url(&'a str),
    File {
        client: &'a editor_core::client::ForgeClient,
        thread: &'a artisan_api::ThreadId,
        path: &'a str,
        from_home: bool,
        item: Option<&'a str>,
    },
    Buffered,
}

impl MediaProvider {
    async fn preview(
        &self,
        request: MediaRequest,
    ) -> Result<editor_core::media::MediaData, MediaLoadError> {
        #[cfg(not(target_arch = "wasm32"))]
        if let Loader::Forge { client, thread } = self.loader.as_ref() {
            return client
                .resource_preview(
                    thread,
                    &request.path,
                    request.from_home,
                    request.item.as_deref().or(self.item.as_deref()),
                    request.size,
                )
                .await
                .map_err(MediaLoadError::from);
        }
        self.fetch(request)
            .await
            .map(editor_core::media::MediaData::Bytes)
    }

    pub(crate) fn scope(&self) -> &str {
        &self.scope
    }
    pub fn fetch(&self, request: MediaRequest) -> MediaFetch {
        self.loader.fetch(MediaRequest {
            item: request.item.or_else(|| self.item.clone()),
            ..request
        })
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn download<'a>(&'a self, source: &'a MediaSource) -> Download<'a> {
        match source.parsed() {
            Parsed::Url(url) => Download::Url(url),
            Parsed::File { path, from_home } => match self.loader.as_ref() {
                Loader::Forge { client, thread } => Download::File {
                    client,
                    thread,
                    path,
                    from_home: *from_home,
                    item: self.item.as_deref(),
                },
                Loader::Bytes(_) => Download::Buffered,
            },
            Parsed::Data(_) | Parsed::Invalid => Download::Buffered,
        }
    }
}

impl PartialEq for MediaProvider {
    fn eq(&self, other: &Self) -> bool {
        self.scope == other.scope && self.owner == other.owner
    }
}
impl Eq for MediaProvider {}
impl Hash for MediaProvider {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.scope.hash(state);
        self.owner.hash(state);
    }
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct Owned<T> {
    pub(crate) owner: String,
    pub(crate) source: T,
}

impl<T> Owned<T> {
    pub fn new(owner: impl Into<String>, source: T) -> Self {
        Self {
            owner: owner.into(),
            source,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Payload {
    id: u64,
    pub(crate) bytes: Arc<[u8]>,
}

impl Payload {
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
}

impl PartialEq for Payload {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id && (Arc::ptr_eq(&self.bytes, &other.bytes) || self.bytes == other.bytes)
    }
}
impl Eq for Payload {}
impl Hash for Payload {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.id.hash(state);
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(from = "String")]
pub struct MediaSource {
    raw: Arc<str>,
    parsed: Parsed,
}

impl From<String> for MediaSource {
    fn from(raw: String) -> Self {
        let parsed = parse(&raw);
        Self {
            raw: raw.into(),
            parsed,
        }
    }
}

impl std::ops::Deref for MediaSource {
    type Target = str;

    fn deref(&self) -> &str {
        &self.raw
    }
}

impl MediaSource {
    #[must_use]
    pub(crate) fn raw(&self) -> &str {
        &self.raw
    }

    #[must_use]
    pub const fn parsed(&self) -> &Parsed {
        &self.parsed
    }

    pub(crate) fn resident_bytes(&self) -> usize {
        self.raw.len()
            + match &self.parsed {
                Parsed::Url(url) => url.capacity(),
                Parsed::Data(payload) => payload.bytes.len(),
                Parsed::File { path, .. } => path.capacity(),
                Parsed::Invalid => 0,
            }
    }
    pub(crate) fn is_empty(&self) -> bool {
        self.raw.trim().is_empty()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Parsed {
    Url(String),
    Data(Payload),
    File { path: String, from_home: bool },
    Invalid,
}

pub fn parse(src: &str) -> Parsed {
    let src = src.trim();
    if src.is_empty() {
        return Parsed::Invalid;
    }
    if has_scheme(src, "http://") || has_scheme(src, "https://") {
        return match url::Url::parse(src) {
            Ok(url) if url.host().is_some() => Parsed::Url(src.to_owned()),
            Ok(_) | Err(_) => Parsed::Invalid,
        };
    }
    if has_scheme(src, "data:") {
        let url = match data_url::DataUrl::process(src) {
            Ok(url) => url,
            Err(error) => {
                tracing::debug!(bytes = src.len(), ?error, "parse embedded media URL");
                return Parsed::Invalid;
            }
        };
        let (bytes, _) = match url.decode_to_vec() {
            Ok(decoded) => decoded,
            Err(error) => {
                tracing::debug!(bytes = src.len(), ?error, "decode embedded media");
                return Parsed::Invalid;
            }
        };
        let mut hasher = std::hash::DefaultHasher::new();
        bytes.hash(&mut hasher);
        return Parsed::Data(Payload {
            id: hasher.finish(),
            bytes: bytes.into(),
        });
    }
    if has_scheme(src, "file://") {
        return Parsed::File {
            path: src.to_owned(),
            from_home: false,
        };
    }
    let rest = if src == "~" {
        Some("")
    } else {
        src.strip_prefix("~/").or_else(|| src.strip_prefix("~\\"))
    };
    let (path, from_home) = rest.map_or((src, false), |rest| (rest, true));
    Parsed::File {
        path: path.to_owned(),
        from_home,
    }
}

fn has_scheme(source: &str, prefix: &str) -> bool {
    source
        .get(..prefix.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
}

pub async fn load_image_bytes(
    source: &MediaSource,
    fetcher: Option<&MediaFetcher>,
    http: &editor_core::media_http::MediaHttpClient,
    size: artisan_api::ImageSize,
) -> Result<MediaBytes, MediaLoadError> {
    let provider = fetcher.map(MediaFetcher::provider);
    let PreviewInput { data, permit } = load_preview(source, provider.as_ref(), http, size).await?;
    let bytes = data
        .into_bytes()
        .await
        .map_err(|error| MediaLoadError::Fetch(MediaFailure::Unreadable(Arc::new(error))))?;
    Ok(MediaBytes { bytes, permit })
}

pub async fn load_preview(
    source: &MediaSource,
    fetcher: Option<&MediaProvider>,
    http: &editor_core::media_http::MediaHttpClient,
    size: artisan_api::ImageSize,
) -> Result<PreviewInput, MediaLoadError> {
    let permit = media_permit().await;
    let data = match &source.parsed() {
        Parsed::Url(url) => {
            let response = http.get(url, true).await.map_err(|error| {
                tracing::warn!(error = %::diagnostics::chain(&error), "fetch image");
                MediaLoadError::Fetch(MediaFailure::ServerUnreachable(Arc::new(error)))
            })?;
            received(response.status.as_u16())?;
            Ok(response.body)
        }
        Parsed::Data(payload) => Ok(editor_core::media::MediaData::Bytes(Arc::clone(
            &payload.bytes,
        ))),
        Parsed::File { path, from_home } => {
            let fetcher = fetcher.ok_or(MediaLoadError::Invalid)?;
            fetcher
                .preview(MediaRequest {
                    scope: fetcher.scope.clone(),
                    path: path.clone(),
                    from_home: *from_home,
                    item: fetcher.item.clone(),
                    size,
                })
                .await
                .inspect_err(|failure| {
                    tracing::warn!(
                        path,
                        error = %::diagnostics::chain(failure),
                        "fetch media from Forge"
                    );
                })
        }
        Parsed::Invalid => Err(MediaLoadError::Invalid),
    }?;
    Ok(PreviewInput { data, permit })
}

#[cfg(test)]
#[path = "../../../tests/ui/media/source.rs"]
mod tests;
