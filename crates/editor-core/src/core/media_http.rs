use crate::core::media::{CollectError, MediaData};
use crate::core::runtime::AbortOnDropHandle;
use crate::core::runtime::runtime;
#[cfg(not(target_arch = "wasm32"))]
use artisan_account::network::public::PublicAddresses;
use artisan_account::network::public::is_public;
use futures::future::BoxFuture;
use std::hash::{Hash as _, Hasher as _};
use std::net::IpAddr;
use std::{
    sync::{Arc, LazyLock},
    time::Duration,
};

const MAX_REDIRECTS: usize = 5;

#[derive(Debug)]
pub struct MediaResponse {
    pub status: reqwest::StatusCode,
    pub body: MediaData,
}

pub trait AddressPolicy: Send + Sync + std::fmt::Debug {
    fn admits(&self, url: &url::Url) -> bool;
}

#[derive(Clone, Copy, Debug)]
pub struct PublicInternet;

impl AddressPolicy for PublicInternet {
    fn admits(&self, url: &url::Url) -> bool {
        matches!(url.scheme(), "http" | "https")
            && match url.host() {
                Some(url::Host::Ipv4(address)) => is_public(IpAddr::V4(address)),
                Some(url::Host::Ipv6(address)) => is_public(IpAddr::V6(address)),
                Some(url::Host::Domain(domain)) => {
                    let domain = domain.trim_end_matches('.').to_ascii_lowercase();
                    domain != "localhost" && !domain.ends_with(".localhost")
                }
                None => false,
            }
    }
}

#[derive(Debug)]
pub struct MediaHttpClient {
    #[cfg(not(target_arch = "wasm32"))]
    http: reqwest::Client,
    policy: Arc<dyn AddressPolicy>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UrlIdentity {
    origin: Option<String>,
    digest: u32,
}

impl UrlIdentity {
    #[must_use]
    fn of(url: &url::Url) -> Self {
        let origin = url.host_str().map(|host| match url.port() {
            Some(port) => format!("{}://{host}:{port}", url.scheme()),
            None => format!("{}://{host}", url.scheme()),
        });
        Self {
            origin,
            digest: digest(url.as_str()),
        }
    }

    #[must_use]
    fn unparsed(text: &str) -> Self {
        Self {
            origin: None,
            digest: digest(text),
        }
    }
}

fn digest(text: &str) -> u32 {
    let mut hasher = std::hash::DefaultHasher::new();
    text.hash(&mut hasher);
    let full = hasher.finish();
    u32::try_from(full >> 32).expect("invariant: the high half of a u64 fits a u32")
}

impl std::fmt::Display for UrlIdentity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.origin {
            Some(origin) => write!(f, "{origin} (#{:08x})", self.digest),
            None => write!(f, "a URL (#{:08x})", self.digest),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum RedirectError {
    #[error("{url} redirected without a location")]
    NoLocation { url: UrlIdentity },
    #[error("{url} redirected to a location that is not visible ASCII")]
    UnreadableLocation {
        url: UrlIdentity,
        #[source]
        source: reqwest::header::ToStrError,
    },
    #[error("{url} redirected to an unreadable location")]
    BadLocation {
        url: UrlIdentity,
        #[source]
        source: url::ParseError,
    },
    #[error("{url} redirected to {to}, which is not on the public internet")]
    NotPublic { url: UrlIdentity, to: UrlIdentity },
    #[error("{url} redirected more than {MAX_REDIRECTS} times")]
    TooMany { url: UrlIdentity },
}

#[derive(Debug, thiserror::Error)]
pub enum MediaFetchError {
    #[cfg(target_arch = "wasm32")]
    #[error("external media requires an approved proxy in the web Editor")]
    BrowserProxyUnavailable,

    #[error("{url} is not a URL")]
    Url {
        url: UrlIdentity,
        #[source]
        source: url::ParseError,
    },
    #[error("{url} is not HTTP or HTTPS")]
    Scheme { url: UrlIdentity },
    #[error("{url} is not on the public internet")]
    NotPublic { url: UrlIdentity },
    #[error("fetch {url}")]
    Fetch {
        url: UrlIdentity,
        #[source]
        source: reqwest::Error,
    },
    #[error("read {url}")]
    Read {
        url: UrlIdentity,
        #[source]
        source: reqwest::Error,
    },
    #[error("store the download from {url}")]
    Collect {
        url: UrlIdentity,
        #[source]
        source: CollectError,
    },
    #[cfg(not(target_arch = "wasm32"))]
    #[error("save the download from {url} at byte {offset}")]
    Write {
        url: UrlIdentity,
        offset: u64,
        #[source]
        source: std::io::Error,
    },
    #[error("follow a redirect")]
    Redirect(#[source] RedirectError),
    #[error("the fetch task for {url} stopped")]
    Task {
        url: UrlIdentity,
        #[source]
        source: tokio::task::JoinError,
    },
}

#[cfg(not(target_arch = "wasm32"))]
fn builder() -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(10))
        .pool_idle_timeout(Duration::from_secs(90))
        .read_timeout(Duration::from_secs(30))
}

#[cfg(not(target_arch = "wasm32"))]
fn public_client() -> reqwest::Client {
    builder()
        .no_proxy()
        .dns_resolver(Arc::new(PublicAddresses))
        .build()
        .expect("invariant: a rustls client with fixed settings and bundled roots always builds")
}

static SHARED: LazyLock<Arc<MediaHttpClient>> =
    LazyLock::new(|| Arc::new(MediaHttpClient::new(PublicInternet)));

pub fn client() -> Arc<MediaHttpClient> {
    Arc::clone(&SHARED)
}

impl MediaHttpClient {
    #[must_use]
    pub fn new(policy: impl AddressPolicy + 'static) -> Self {
        Self {
            #[cfg(not(target_arch = "wasm32"))]
            http: public_client(),
            policy: Arc::new(policy),
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn get(
        &self,
        url: &str,
        follow_redirects: bool,
    ) -> BoxFuture<'static, Result<MediaResponse, MediaFetchError>> {
        self.receive(url, follow_redirects, |mut response, url| async move {
            let status = response.status();
            let mut buffer = crate::core::media::Collector::new();
            let collect = |source| MediaFetchError::Collect {
                url: url.clone(),
                source,
            };
            if status.is_success() {
                let mut offset = 0;
                while let Some(chunk) =
                    response
                        .chunk()
                        .await
                        .map_err(|source| MediaFetchError::Read {
                            url: url.clone(),
                            source: source.without_url(),
                        })?
                {
                    buffer.append(offset, &chunk).await.map_err(collect)?;
                    offset += chunk.len() as u64;
                }
            }
            let body = buffer.finish().await.map_err(collect)?;
            Ok(MediaResponse { status, body })
        })
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn download(
        &self,
        url: &str,
        mut destination: impl tokio::io::AsyncWrite + Send + Unpin + 'static,
    ) -> BoxFuture<'static, Result<reqwest::StatusCode, MediaFetchError>> {
        use tokio::io::AsyncWriteExt as _;
        self.receive(url, true, move |mut response, url| async move {
            let status = response.status();
            if !status.is_success() {
                return Ok(status);
            }
            let mut offset = 0;
            while let Some(chunk) =
                response
                    .chunk()
                    .await
                    .map_err(|source| MediaFetchError::Read {
                        url: url.clone(),
                        source: source.without_url(),
                    })?
            {
                destination
                    .write_all(&chunk)
                    .await
                    .map_err(|source| MediaFetchError::Write {
                        url: url.clone(),
                        offset,
                        source,
                    })?;
                offset += chunk.len() as u64;
            }
            destination
                .flush()
                .await
                .map_err(|source| MediaFetchError::Write {
                    url,
                    offset,
                    source,
                })?;
            Ok(status)
        })
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn receive<
        T: Send + 'static,
        F: Future<Output = Result<T, MediaFetchError>> + Send + 'static,
    >(
        &self,
        url: &str,
        follow_redirects: bool,
        read: impl FnOnce(reqwest::Response, UrlIdentity) -> F + Send + 'static,
    ) -> BoxFuture<'static, Result<T, MediaFetchError>> {
        let client = self.http.clone();
        let policy = Arc::clone(&self.policy);
        let parsed = url::Url::parse(url).map_err(|source| MediaFetchError::Url {
            url: UrlIdentity::unparsed(url),
            source,
        });
        Box::pin(async move {
            let url = parsed?;
            let requested = admit(&url, policy.as_ref())?;
            let task = AbortOnDropHandle::new(runtime().spawn(async move {
                let mut url = url;
                for _ in 0..=MAX_REDIRECTS {
                    let response = client.get(url.clone()).send().await.map_err(|source| {
                        MediaFetchError::Fetch {
                            url: UrlIdentity::of(&url),
                            source: source.without_url(),
                        }
                    })?;
                    let status = response.status();
                    if !follow_redirects || !follows(status) {
                        return read(response, UrlIdentity::of(&url)).await;
                    }
                    url = next_hop(&url, response.headers(), policy.as_ref())
                        .map_err(MediaFetchError::Redirect)?;
                }
                Err(MediaFetchError::Redirect(RedirectError::TooMany {
                    url: UrlIdentity::of(&url),
                }))
            }));
            task.await.map_err(|source| MediaFetchError::Task {
                url: requested,
                source,
            })?
        })
    }
}

#[cfg(target_arch = "wasm32")]
impl MediaHttpClient {
    pub fn get(
        &self,
        url: &str,
        _follow_redirects: bool,
    ) -> BoxFuture<'static, Result<MediaResponse, MediaFetchError>> {
        let result = url::Url::parse(url).map_err(|source| MediaFetchError::Url {
            url: UrlIdentity::unparsed(url),
            source,
        });
        let policy = Arc::clone(&self.policy);
        Box::pin(async move {
            let url = result?;
            admit(&url, policy.as_ref())?;
            Err(MediaFetchError::BrowserProxyUnavailable)
        })
    }
}

fn admit(url: &url::Url, policy: &dyn AddressPolicy) -> Result<UrlIdentity, MediaFetchError> {
    let requested = UrlIdentity::of(url);
    if !matches!(url.scheme(), "http" | "https") {
        return Err(MediaFetchError::Scheme { url: requested });
    }
    if !policy.admits(url) {
        return Err(MediaFetchError::NotPublic { url: requested });
    }
    Ok(requested)
}

fn follows(status: reqwest::StatusCode) -> bool {
    matches!(status.as_u16(), 301 | 302 | 303 | 307 | 308)
}

fn next_hop(
    url: &url::Url,
    headers: &reqwest::header::HeaderMap,
    policy: &dyn AddressPolicy,
) -> Result<url::Url, RedirectError> {
    let location = headers
        .get(reqwest::header::LOCATION)
        .ok_or_else(|| RedirectError::NoLocation {
            url: UrlIdentity::of(url),
        })?
        .to_str()
        .map_err(|source| RedirectError::UnreadableLocation {
            url: UrlIdentity::of(url),
            source,
        })?;
    let next = url
        .join(location)
        .map_err(|source| RedirectError::BadLocation {
            url: UrlIdentity::of(url),
            source,
        })?;
    if !policy.admits(&next) {
        return Err(RedirectError::NotPublic {
            url: UrlIdentity::of(url),
            to: UrlIdentity::of(&next),
        });
    }
    Ok(next)
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "../../tests/core/media_http/timeout.rs"]
mod timeout;
