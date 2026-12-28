use artisan_api::{BlobRef, ProjectRepository};
use axum::body::Bytes;
use sha2::Digest as _;
use std::{
    collections::HashMap,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    path::{Path, PathBuf},
    sync::{Arc, PoisonError},
    time::{Duration, Instant, SystemTime},
};
use tokio::sync::{Mutex, Semaphore};
const ENTRIES: usize = 64;
const AVATAR_BYTES: usize = 512 * 1024;
const MAX_REDIRECTS: usize = 3;

#[derive(Debug, thiserror::Error)]
#[error("{host} has no address on the public internet")]
struct NoPublicAddress {
    host: String,
}

struct PublicAddresses;

impl reqwest::dns::Resolve for PublicAddresses {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let host = name.as_str().to_owned();
        Box::pin(async move {
            let public: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), 0))
                .await?
                .filter(|address| is_public(address.ip()))
                .collect();
            if public.is_empty() {
                let refused: Box<dyn std::error::Error + Send + Sync> =
                    Box::new(NoPublicAddress { host });
                return Err(refused);
            }
            let addresses: reqwest::dns::Addrs = Box::new(public.into_iter());
            Ok(addresses)
        })
    }
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum AvatarError {
    #[error("took longer than {0:?}")]
    Slow(Duration),
    #[error("parse avatar URL {url}")]
    InvalidUrl {
        url: String,
        #[source]
        source: url::ParseError,
    },
    #[error("refuse non-public or non-HTTPS avatar URL {url}")]
    NotPublic { url: String },
    #[error("{url} redirected without a location")]
    MissingRedirectLocation { url: String },
    #[error("{url} redirected to an unreadable location")]
    RedirectLocation {
        url: String,
        #[source]
        source: reqwest::header::ToStrError,
    },
    #[error("{url} redirected to an invalid URL")]
    RedirectUrl {
        url: String,
        #[source]
        source: url::ParseError,
    },
    #[error("{url} redirected more than {MAX_REDIRECTS} times")]
    TooManyRedirects { url: String },
    #[error("fetch {url}")]
    Fetch {
        url: String,
        #[source]
        source: reqwest::Error,
    },
    #[error("the response is larger than {limit} bytes")]
    TooLarge { limit: usize },
    #[error("read the {host} repository metadata")]
    Metadata {
        host: &'static str,
        #[source]
        source: serde_json::Error,
    },
}

pub(crate) struct Repositories {
    entries: Mutex<HashMap<PathBuf, Arc<Mutex<Observation>>>>,
    slots: Semaphore,
    http: reqwest::Client,
}
#[derive(Default)]
struct Observation {
    touched: Option<Instant>,
    repository: Option<(Instant, Option<Arc<ObservedRepository>>)>,
}

struct ObservedRepository {
    details: ProjectRepository,
    avatar: Mutex<AvatarCache>,
}

#[derive(Default)]
struct AvatarCache {
    current: Option<(Instant, Option<Avatar>)>,
}

#[derive(Clone)]
pub(crate) struct Avatar {
    digest: [u8; 32],
    bytes: Bytes,
}

impl Avatar {
    pub(crate) fn into_parts(self) -> (IconSource, Bytes) {
        (IconSource::Avatar(self.digest), self.bytes)
    }
}

impl Observation {
    async fn refresh(&mut self, path: &Path) -> Option<Arc<ObservedRepository>> {
        self.touched = Some(Instant::now());
        if let Some((at, repository)) = &self.repository
            && at.elapsed() < Duration::from_secs(2)
        {
            return repository.clone();
        }
        let details = read(path).await;
        if let Some((at, current)) = &mut self.repository
            && current.as_ref().map(|repository| &repository.details) == details.as_ref()
        {
            *at = Instant::now();
            return current.clone();
        }
        let repository = details.map(|details| {
            Arc::new(ObservedRepository {
                details,
                avatar: Mutex::default(),
            })
        });
        self.repository = Some((Instant::now(), repository.clone()));
        repository
    }
}

impl AvatarCache {
    fn remember_avatar(&mut self, downloaded: Option<Vec<u8>>) -> Option<Avatar> {
        let avatar = downloaded.map(|bytes| Avatar {
            digest: sha2::Sha256::digest(&bytes).into(),
            bytes: bytes.into(),
        });
        let retained = avatar.as_ref().map(|image| Avatar {
            digest: image.digest,
            bytes: Bytes::copy_from_slice(&image.bytes),
        });
        self.current = Some((Instant::now(), retained));
        avatar
    }
}

impl Repositories {
    pub(crate) fn new() -> Result<Self, reqwest::Error> {
        Ok(Self {
            entries: Mutex::new(HashMap::new()),
            slots: Semaphore::new(4),
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(3))
                .redirect(reqwest::redirect::Policy::none())
                .no_proxy()
                .dns_resolver(Arc::new(PublicAddresses))
                .user_agent(concat!("Artisan-Forge/", env!("CARGO_PKG_VERSION")))
                .build()?,
        })
    }
    async fn slot(&self) -> tokio::sync::SemaphorePermit<'_> {
        self.slots
            .acquire()
            .await
            .expect("invariant: the repository slots are never closed")
    }
    async fn entry(&self, path: &Path) -> Arc<Mutex<Observation>> {
        let mut entries = self.entries.lock().await;
        if let Some(entry) = entries.get(path) {
            return Arc::clone(entry);
        }
        if entries.len() >= ENTRIES {
            let evict = entries
                .iter()
                .filter(|(_, entry)| Arc::strong_count(entry) == 1)
                .min_by_key(|(_, entry)| entry.try_lock().ok().and_then(|entry| entry.touched))
                .map(|(path, _)| path.clone());
            if let Some(evict) = evict {
                entries.remove(&evict);
            }
        }
        let entry = Arc::new(Mutex::new(Observation::default()));
        entries.insert(path.to_owned(), Arc::clone(&entry));
        entry
    }
    pub(crate) async fn read(&self, path: &Path) -> Option<ProjectRepository> {
        let _permit = self.slot().await;
        let entry = self.entry(path).await;
        entry
            .lock()
            .await
            .refresh(path)
            .await
            .map(|repository| repository.details.clone())
    }

    pub(crate) async fn avatar(&self, path: &Path) -> Option<Avatar> {
        let _permit = self.slot().await;
        let entry = self.entry(path).await;
        let repository = entry.lock().await.refresh(path).await?;
        let mut cache = repository.avatar.lock().await;
        if let Some((at, avatar)) = &cache.current {
            let ttl = if avatar.is_some() {
                Duration::from_secs(300)
            } else {
                Duration::from_secs(5)
            };
            if at.elapsed() < ttl {
                return avatar.clone();
            }
        }
        let limit = Duration::from_secs(8);
        let fetched = tokio::time::timeout(limit, owner_avatar(&self.http, &repository.details))
            .await
            .unwrap_or(Err(AvatarError::Slow(limit)));
        let avatar = fetched.unwrap_or_else(|error| {
            tracing::debug!(
                "owner avatar for {}: {}",
                path.display(),
                diagnostics::chain(&error)
            );
            None
        });
        cache.remember_avatar(avatar)
    }
}

#[derive(Default)]
pub(crate) struct Icons {
    encoded: std::sync::Mutex<HashMap<IconSource, Icon>>,
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) enum IconSource {
    File {
        path: PathBuf,
        modified: SystemTime,
        len: u64,
    },
    Avatar([u8; 32]),
}

#[derive(Clone)]
pub(crate) enum Icon {
    Blob(BlobRef),
    Unusable,
}

impl Icons {
    pub(crate) fn get(&self, source: &IconSource, store: &forge_store::Store) -> Option<Icon> {
        let known = self
            .encoded
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(source)
            .cloned()?;
        match &known {
            Icon::Blob(blob) => store.blob_path(&blob.hash).map(|_| known),
            Icon::Unusable => Some(known),
        }
    }

    pub(crate) fn insert(&self, source: IconSource, icon: Icon) {
        let mut encoded = self.encoded.lock().unwrap_or_else(PoisonError::into_inner);
        if encoded.len() >= ENTRIES * 4 {
            encoded.clear();
        }
        encoded.insert(source, icon);
    }
}

#[derive(Debug, thiserror::Error)]
enum GitError {
    #[error("run git {args} in {path}")]
    Run {
        args: String,
        path: PathBuf,
        #[source]
        source: Box<forge_engines::process::ProbeError>,
    },
    #[error("git {args} in {path} printed text that is not UTF-8")]
    Output {
        args: String,
        path: PathBuf,
        #[source]
        source: std::string::FromUtf8Error,
    },
}

async fn git(path: &Path, args: &[&str]) -> Option<String> {
    match run_git(path, args).await {
        Ok(output) => output,
        Err(error) => {
            tracing::debug!("{}", diagnostics::chain(&error));
            None
        }
    }
}

async fn run_git(path: &Path, args: &[&str]) -> Result<Option<String>, GitError> {
    let mut command = tokio::process::Command::new("git");
    command
        .arg("-C")
        .arg(path)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0");
    let output = forge_engines::process::probe(command, Duration::from_secs(3), 64 * 1024)
        .await
        .map_err(|source| GitError::Run {
            args: args.join(" "),
            path: path.to_owned(),
            source: Box::new(source),
        })?;
    if !output.status.success() {
        return Ok(None);
    }
    let text = String::from_utf8(output.stdout).map_err(|source| GitError::Output {
        args: args.join(" "),
        path: path.to_owned(),
        source,
    })?;
    Ok(Some(text.trim().to_owned()))
}
async fn remote(path: &Path) -> Option<String> {
    let remotes = git(path, &["remote"]).await.unwrap_or_default();
    let name = remotes
        .lines()
        .find(|name| *name == "origin")
        .or_else(|| remotes.lines().next());
    match name {
        Some(name) => git(path, &["remote", "get-url", "--", name]).await,
        None => None,
    }
}

pub(crate) async fn identity(path: &Path) -> Option<String> {
    remote(path)
        .await
        .as_deref()
        .and_then(web_url)
        .map(|url| url.to_lowercase())
}

async fn read(path: &Path) -> Option<ProjectRepository> {
    let observation = git(
        path,
        &[
            "rev-parse",
            "--path-format=absolute",
            "--git-dir",
            "--git-common-dir",
            "--show-toplevel",
        ],
    )
    .await?;
    let fields: Vec<_> = observation.lines().collect();
    let [git_dir, common, top] = fields.as_slice() else {
        return None;
    };
    let head = Path::new(git_dir).join("HEAD");
    let branch = match head_branch(&head).await {
        Ok(branch) => branch,
        Err(error) => {
            tracing::debug!(path = %head.display(), %error, "read the repository HEAD");
            None
        }
    };
    let remote = remote(path).await;
    let web_url = remote.as_deref().and_then(web_url);
    let host = web_url.as_deref().map(|url| host_kind(url).to_owned());
    let worktree = (Path::new(git_dir) != Path::new(common))
        .then(|| {
            Path::new(top)
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
        })
        .flatten();
    Some(ProjectRepository {
        branch,
        host,
        web_url,
        worktree,
    })
}

async fn head_branch(head: &Path) -> std::io::Result<Option<String>> {
    use tokio::io::AsyncReadExt as _;
    const LIMIT: u64 = 64 * 1024;
    let file = match tokio::fs::File::open(head).await {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut bytes = Vec::new();
    file.take(LIMIT + 1).read_to_end(&mut bytes).await?;
    if bytes.len() as u64 > LIMIT {
        return Ok(None);
    }
    Ok(std::str::from_utf8(&bytes)
        .ok()
        .and_then(|head| head.trim().strip_prefix("ref: refs/heads/"))
        .filter(|branch| !branch.is_empty())
        .map(str::to_owned))
}

fn web_url(remote: &str) -> Option<String> {
    let remote = remote.trim();
    let (host, path) = if let Some(rest) = remote
        .strip_prefix("https://")
        .or_else(|| remote.strip_prefix("http://"))
        .or_else(|| remote.strip_prefix("ssh://"))
        .or_else(|| remote.strip_prefix("git://"))
    {
        let (authority, path) = rest.split_once('/')?;
        let host = authority.rsplit('@').next()?;
        let host = if remote.starts_with("ssh://") {
            host.split(':').next()?
        } else {
            host
        };
        (host, path)
    } else if !remote.contains("://") && remote.contains(':') && !remote.starts_with('/') {
        let (authority, path) = remote.split_once(':')?;
        if authority.len() == 1 {
            return None;
        }
        (authority.rsplit('@').next()?, path)
    } else {
        return None;
    };
    let path = path.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    (!host.is_empty() && !path.is_empty()).then(|| format!("https://{host}/{path}"))
}

async fn owner_avatar(
    http: &reqwest::Client,
    repository: &ProjectRepository,
) -> Result<Option<Vec<u8>>, AvatarError> {
    const LIMIT: usize = AVATAR_BYTES;
    let Some((host, domain, path)) = repository
        .web_url
        .as_deref()
        .and_then(|url| url.strip_prefix("https://"))
        .and_then(|rest| rest.split_once('/'))
        .zip(repository.host.as_deref())
        .map(|((domain, path), host)| (host, domain, path))
    else {
        return Ok(None);
    };
    let owner = path.split('/').next().unwrap_or(path);
    let (metadata, fields, host): (String, &[&str], &'static str) = match host {
        "github" if domain == "github.com" => {
            if !valid_owner(owner) {
                return Ok(None);
            }
            (
                format!("https://api.github.com/users/{owner}"),
                &["/avatar_url"],
                "github",
            )
        }
        "gitlab" if domain == "gitlab.com" => (
            format!(
                "https://gitlab.com/api/v4/projects/{}",
                path.replace('/', "%2F")
            ),
            &["/avatar_url", "/namespace/avatar_url", "/owner/avatar_url"],
            "gitlab",
        ),
        "codeberg" if domain == "codeberg.org" => (
            format!("https://codeberg.org/api/v1/repos/{path}"),
            &["/avatar_url", "/owner/avatar_url"],
            "codeberg",
        ),
        _ => return Ok(None),
    };
    let metadata: serde_json::Value =
        serde_json::from_slice(&fetch_public_https(http, &metadata, LIMIT).await?)
            .map_err(|source| AvatarError::Metadata { host, source })?;
    let mut failed = None;
    for url in fields
        .iter()
        .filter_map(|field| metadata.pointer(field).and_then(serde_json::Value::as_str))
        .filter(|url| url.starts_with("https://"))
    {
        match fetch_public_https(http, url, LIMIT).await {
            Ok(bytes) => return Ok(Some(bytes)),
            Err(error) => {
                failed.get_or_insert(error);
            }
        }
    }
    failed.map_or(Ok(None), Err)
}

async fn fetch_public_https(
    http: &reqwest::Client,
    initial: &str,
    limit: usize,
) -> Result<Vec<u8>, AvatarError> {
    let mut url = url::Url::parse(initial).map_err(|source| AvatarError::InvalidUrl {
        url: initial.to_owned(),
        source,
    })?;
    for hops in 0..=MAX_REDIRECTS {
        if !public_https_destination(&url) {
            return Err(AvatarError::NotPublic {
                url: url.to_string(),
            });
        }
        let response = http
            .get(url.clone())
            .send()
            .await
            .map_err(|source| AvatarError::Fetch {
                url: url.to_string(),
                source,
            })?;
        if matches!(response.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
            if hops == MAX_REDIRECTS {
                return Err(AvatarError::TooManyRedirects {
                    url: url.to_string(),
                });
            }
            url = next_redirect(&url, response.headers())?;
            continue;
        }
        let response = response
            .error_for_status()
            .map_err(|source| AvatarError::Fetch {
                url: url.to_string(),
                source,
            })?;
        return bounded_response(response, limit)
            .await
            .map_err(|failure| match failure {
                Bounded::TooLarge => AvatarError::TooLarge { limit },
                Bounded::Read(source) => AvatarError::Fetch {
                    url: url.to_string(),
                    source,
                },
            });
    }
    Err(AvatarError::TooManyRedirects {
        url: url.to_string(),
    })
}

fn next_redirect(
    url: &url::Url,
    headers: &reqwest::header::HeaderMap,
) -> Result<url::Url, AvatarError> {
    let location = headers
        .get(reqwest::header::LOCATION)
        .ok_or_else(|| AvatarError::MissingRedirectLocation {
            url: url.to_string(),
        })?
        .to_str()
        .map_err(|source| AvatarError::RedirectLocation {
            url: url.to_string(),
            source,
        })?;
    let next = url
        .join(location)
        .map_err(|source| AvatarError::RedirectUrl {
            url: url.to_string(),
            source,
        })?;
    if !public_https_destination(&next) {
        return Err(AvatarError::NotPublic {
            url: next.to_string(),
        });
    }
    Ok(next)
}

fn valid_owner(owner: &str) -> bool {
    !owner.is_empty()
        && owner != "."
        && owner != ".."
        && owner
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

fn public_https_destination(url: &url::Url) -> bool {
    url.scheme() == "https"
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

fn is_public(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(address) => is_public_v4(address),
        IpAddr::V6(address) => match V6Route::of(address) {
            V6Route::Native => is_public_v6(address),
            V6Route::Embedded(embedded) => is_public_v4(embedded),
            V6Route::Opaque => false,
        },
    }
}

enum V6Route {
    Native,
    Embedded(Ipv4Addr),
    Opaque,
}

impl V6Route {
    fn of(address: Ipv6Addr) -> Self {
        let v4 = |high: u16, low: u16| {
            let [a, b] = high.to_be_bytes();
            let [c, d] = low.to_be_bytes();
            Ipv4Addr::new(a, b, c, d)
        };
        match address.segments() {
            [0, 0, 0, 0, 0, 0xffff | 0, high, last]
            | [0, 0, 0, 0, 0xffff, 0, high, last]
            | [0x0064, 0xff9b, 0, 0, 0, 0, high, last]
            | [0x2002, high, last, ..] => Self::Embedded(v4(high, last)),
            [0x0064, 0xff9b, 0x0001, ..] | [0x2001, 0, ..] => Self::Opaque,
            _ => Self::Native,
        }
    }
}

fn is_public_v4(address: Ipv4Addr) -> bool {
    let [first, second, third, _] = address.octets();
    !(address.is_unspecified()
        || address.is_loopback()
        || address.is_private()
        || address.is_link_local()
        || address.is_broadcast()
        || address.is_documentation()
        || address.is_multicast()
        || first == 0
        || first >= 240
        || (first == 100 && (64..128).contains(&second))
        || (first == 192 && second == 0 && third == 0)
        || (first == 198 && (18..20).contains(&second)))
}

fn is_public_v6(address: Ipv6Addr) -> bool {
    let [first, second, ..] = address.segments();
    !(address.is_unspecified()
        || address.is_loopback()
        || address.is_multicast()
        || address.is_unique_local()
        || address.is_unicast_link_local()
        || (first & 0xffc0) == 0xfec0
        || (first == 0x2001 && second == 0x0db8))
}

#[derive(Debug)]
pub(crate) enum Bounded {
    TooLarge,
    Read(reqwest::Error),
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum IconFileError {
    #[error("inspect the icon file {path}")]
    Inspect {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("open the icon file {path}")]
    Open {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("read the icon file {path}")]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

pub(crate) async fn icon_file(
    root: &Path,
    relative: &str,
) -> Result<Option<std::fs::File>, IconFileError> {
    let root = root.to_path_buf();
    let relative = relative.to_owned();
    let joined = root.join(&relative);
    tokio::task::spawn_blocking(move || read_icon_beneath(&root, &relative))
        .await
        .map_err(|source| IconFileError::Read {
            path: joined,
            source: std::io::Error::other(source),
        })?
}

fn read_icon_beneath(root: &Path, relative: &str) -> Result<Option<std::fs::File>, IconFileError> {
    let path = root.join(relative);
    let Some(file) = open_icon_beneath(root, relative, &path)? else {
        return Ok(None);
    };
    let metadata = file.metadata().map_err(|source| IconFileError::Inspect {
        path: path.clone(),
        source,
    })?;
    Ok(metadata.is_file().then_some(file))
}

#[cfg(unix)]
fn open_icon_beneath(
    root: &Path,
    relative: &str,
    full_path: &Path,
) -> Result<Option<std::fs::File>, IconFileError> {
    use rustix::fs::{Mode, OFlags};
    use std::path::Component;
    let components: Vec<&std::ffi::OsStr> = Path::new(relative)
        .components()
        .map(|component| match component {
            Component::Normal(name) => Some(name),
            Component::Prefix(_)
            | Component::RootDir
            | Component::CurDir
            | Component::ParentDir => None,
        })
        .collect::<Option<Vec<_>>>()
        .unwrap_or_default();
    let Some((leaf, parents)) = components.split_last() else {
        return Ok(None);
    };
    let mut dir = match rustix::fs::open(
        root,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    ) {
        Ok(fd) => fd,
        Err(error) if std::io::Error::from(error).kind() == std::io::ErrorKind::NotFound => {
            return Ok(None);
        }
        Err(error) => {
            return Err(IconFileError::Open {
                path: full_path.to_owned(),
                source: std::io::Error::from(error),
            });
        }
    };
    for parent in parents {
        dir = match rustix::fs::openat(
            &dir,
            *parent,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        ) {
            Ok(fd) => fd,
            Err(rustix::io::Errno::NOENT | rustix::io::Errno::LOOP | rustix::io::Errno::NOTDIR) => {
                return Ok(None);
            }
            Err(error) => {
                return Err(IconFileError::Open {
                    path: full_path.to_owned(),
                    source: std::io::Error::from(error),
                });
            }
        };
    }
    match rustix::fs::openat(
        &dir,
        *leaf,
        OFlags::RDONLY | OFlags::NONBLOCK | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    ) {
        Ok(fd) => Ok(Some(std::fs::File::from(fd))),
        Err(rustix::io::Errno::NOENT | rustix::io::Errno::LOOP | rustix::io::Errno::NOTDIR) => {
            Ok(None)
        }
        Err(error) => Err(IconFileError::Open {
            path: full_path.to_owned(),
            source: std::io::Error::from(error),
        }),
    }
}

#[cfg(not(unix))]
fn open_icon_beneath(
    root: &Path,
    relative: &str,
    full_path: &Path,
) -> Result<Option<std::fs::File>, IconFileError> {
    use std::path::Component;
    let Ok(canonical_root) = std::fs::canonicalize(root) else {
        return Ok(None);
    };
    let mut current = root.to_path_buf();
    for component in Path::new(relative).components() {
        let Component::Normal(name) = component else {
            return Ok(None);
        };
        current.push(name);
        match std::fs::symlink_metadata(&current) {
            Ok(meta) if meta.file_type().is_symlink() => return Ok(None),
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(source) => {
                return Err(IconFileError::Inspect {
                    path: full_path.to_owned(),
                    source,
                });
            }
        }
    }
    let Ok(canonical_file) = std::fs::canonicalize(&current) else {
        return Ok(None);
    };
    if !canonical_file.starts_with(&canonical_root) {
        return Ok(None);
    }
    match std::fs::File::open(&current) {
        Ok(file) => Ok(Some(file)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(IconFileError::Open {
            path: full_path.to_owned(),
            source,
        }),
    }
}

async fn bounded_response(response: reqwest::Response, limit: usize) -> Result<Vec<u8>, Bounded> {
    use futures::StreamExt as _;
    if response.content_length().is_some_and(|n| n > limit as u64) {
        return Err(Bounded::TooLarge);
    }
    let mut stream = response.bytes_stream();
    let mut bytes = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(Bounded::Read)?;
        if chunk.len() > limit.saturating_sub(bytes.len()) {
            return Err(Bounded::TooLarge);
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

fn host_kind(web_url: &str) -> &'static str {
    let host = web_url
        .trim_start_matches("https://")
        .split('/')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let is = |domain: &str| host == domain || host.ends_with(&format!(".{domain}"));
    if is("github.com") {
        "github"
    } else if is("gitlab.com") || host.starts_with("gitlab.") {
        "gitlab"
    } else if is("bitbucket.org") {
        "bitbucket"
    } else if is("codeberg.org") {
        "codeberg"
    } else if is("sr.ht") {
        "sourcehut"
    } else if is("dev.azure.com") || is("visualstudio.com") {
        "azure"
    } else if host.contains("gitea") {
        "gitea"
    } else {
        "other"
    }
}

#[cfg(test)]
#[path = "../tests/repository/unit.rs"]
mod tests;

#[cfg(test)]
#[path = "../tests/repository/owner.rs"]
mod owner_tests;
