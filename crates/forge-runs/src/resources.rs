pub(crate) mod nested;
mod shown;

use self::nested::Nested;
use self::shown::Shown;
use crate::Hub;
#[cfg(windows)]
use crate::beneath;
use crate::scratch::ThreadFolderError;
use crate::wsl::Machine;
use artisan_api::{EngineId, ItemId, Thread, ThreadId};
use forge_engines::claude::permissions::{ReadDenied, Rules};
use pulldown_cmark::{CodeBlockKind, Event, Parser, Tag, TagEnd};
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

const MAX_RESOURCE_BYTES: u64 = artisan_api::TUNNEL_BODY_MAX_BYTES as u64;

const WSL_CONFIG: &str = "/etc/wsl.conf";
const WSL_DRIVES: &str = "/mnt";

static HOST: LazyLock<Host> = LazyLock::new(Host::detect);

#[derive(Debug, thiserror::Error)]
pub enum ResourceError {
    #[error("resource not found")]
    Missing,
    #[error("{path} is not a file URL Forge can read")]
    InvalidUrl {
        path: String,
        #[source]
        source: url::ParseError,
    },
    #[error("the file is in the WSL distribution {distribution}, which Forge does not run in")]
    OtherDistribution { distribution: String },
    #[error("Forge has no home directory")]
    NoHome,
    #[error("{} is not a regular file", path.display())]
    NotRegular { path: PathBuf },
    #[error("{} is {bytes} bytes, more than one response can carry ({MAX_RESOURCE_BYTES})", path.display())]
    TooLarge { path: PathBuf, bytes: u64 },
    #[error("{} changed while reading from byte {start}", path.display())]
    Changed { path: PathBuf, start: u64 },
    #[error("{} may not be read", path.display())]
    Denied {
        path: PathBuf,
        #[source]
        source: ReadDenied,
    },
    #[error("read resource {}", path.display())]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("find the folder resources are read from")]
    Folder(#[source] ThreadFolderError),
    #[error("find out whether the reply keeps its files when first viewed")]
    KeptAtView(#[source] forge_store::KeptAtViewError),
    #[error("save {} as {}", path.display(), target.display())]
    Snapshot {
        path: PathBuf,
        target: PathBuf,
        #[source]
        source: forge_store::ResourceFailure,
    },
    #[error("run the resource read task of thread {thread}")]
    Task {
        thread: ThreadId,
        #[source]
        source: tokio::task::JoinError,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Written {
    pub path: String,
    pub from_home: bool,
}

fn has_scheme(source: &str, scheme: &str) -> bool {
    source
        .get(..scheme.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(scheme))
}

impl Written {
    #[must_use]
    fn parse(source: &str) -> Option<Self> {
        let source = source.trim();
        let remote = ["http://", "https://", "data:"]
            .iter()
            .any(|scheme| has_scheme(source, scheme));
        if source.is_empty() || remote {
            return None;
        }
        let home = match source {
            "~" => Some(""),
            _ => source
                .strip_prefix("~/")
                .or_else(|| source.strip_prefix("~\\")),
        };
        Some(home.filter(|_| !has_scheme(source, "file://")).map_or_else(
            || Self {
                path: source.to_owned(),
                from_home: false,
            },
            |rest| Self {
                path: rest.to_owned(),
                from_home: true,
            },
        ))
    }

    fn unescaped(&self) -> Option<Self> {
        if has_scheme(&self.path, "file://") {
            return None;
        }
        let path = percent_decoded(&self.path);
        (path != self.path).then_some(Self {
            path,
            from_home: self.from_home,
        })
    }
}

fn block_sources(value: &serde_json::Value, found: &mut Vec<String>) {
    match value {
        serde_json::Value::Object(fields) => {
            for (key, value) in fields {
                match (key.as_str(), value) {
                    ("src", serde_json::Value::String(source)) => found.push(source.clone()),
                    (_, nested) => block_sources(nested, found),
                }
            }
        }
        serde_json::Value::Array(entries) => {
            for entry in entries {
                block_sources(entry, found);
            }
        }
        serde_json::Value::Null
        | serde_json::Value::Bool(_)
        | serde_json::Value::Number(_)
        | serde_json::Value::String(_) => {}
    }
}

#[must_use]
#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "collect media destinations and fenced resources"
)]
pub(crate) fn written_sources(markdown: &str) -> Vec<Written> {
    let mut found = Vec::new();
    let mut block: Option<String> = None;
    for event in Parser::new(markdown) {
        match event {
            Event::Start(Tag::Image { dest_url, .. }) => {
                if let Some(link) = artisan_api::media::MediaLink::image(&dest_url) {
                    found.push(link.source.to_owned());
                }
            }
            Event::Start(Tag::Link { dest_url, .. }) => {
                if let Some(link) = artisan_api::media::MediaLink::parse(&dest_url) {
                    found.push(link.source.to_owned());
                }
            }
            Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(info)))
                if matches!(
                    info.split_whitespace().next(),
                    Some("artisan-image-compare" | "artisan-model" | "artisan-audio")
                ) =>
            {
                block = Some(String::new());
            }
            Event::Text(text) => {
                if let Some(body) = &mut block {
                    body.push_str(&text);
                }
            }
            Event::End(TagEnd::CodeBlock) => {
                if let Some(body) = block.take() {
                    match serde_json::from_str::<serde_json::Value>(&body) {
                        Ok(value) => block_sources(&value, &mut found),
                        Err(error) => {
                            tracing::debug!(%error, "an artisan block that isn't JSON names no files");
                        }
                    }
                }
            }
            _ => {}
        }
    }
    let mut seen = std::collections::HashSet::new();
    found
        .into_iter()
        .filter_map(|source| Written::parse(&source))
        .filter(|source| seen.insert(source.clone()))
        .collect()
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Host {
    pub(crate) home: Option<PathBuf>,
    pub(crate) windows_drives: Option<PathBuf>,
    pub(crate) wsl_distribution: Option<String>,
}

#[must_use]
pub(crate) fn automount_root(config: &str) -> PathBuf {
    let mut automount = false;
    let mut root = None;
    for line in config.lines().map(str::trim) {
        if let Some(section) = line.strip_prefix('[') {
            automount = section
                .trim_end_matches(']')
                .trim()
                .eq_ignore_ascii_case("automount");
        } else if let Some((key, value)) = line.split_once('=')
            && automount
            && key.trim().eq_ignore_ascii_case("root")
        {
            root = Some(value.trim().trim_matches('"').to_owned());
        }
    }
    root.filter(|root| !root.is_empty())
        .map_or_else(|| PathBuf::from(WSL_DRIVES), PathBuf::from)
}

fn wsl_config() -> String {
    match std::fs::read_to_string(WSL_CONFIG) {
        Ok(config) => config,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => {
            tracing::warn!(path = WSL_CONFIG, %error, "Windows drives are looked for under the default mount root");
            String::new()
        }
    }
}

impl Host {
    fn detect() -> Self {
        let (windows_drives, wsl_distribution) = match Machine::current() {
            Machine::Native => (None, None),
            Machine::Wsl { distribution } => {
                (Some(automount_root(&wsl_config())), distribution.clone())
            }
        };
        Self {
            home: dirs::home_dir(),
            windows_drives,
            wsl_distribution,
        }
    }
}

fn percent_decoded(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let escaped = (bytes[at] == b'%')
            .then(|| text.get(at + 1..at + 3))
            .flatten()
            .and_then(|pair| u8::from_str_radix(pair, 16).ok());
        if let Some(byte) = escaped {
            decoded.push(byte);
            at += 3;
        } else {
            decoded.push(bytes[at]);
            at += 1;
        }
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

const fn is_drive(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'/' | b'\\')
}

fn without_scheme(path: &str) -> Result<String, ResourceError> {
    if !has_scheme(path, "file://") {
        return Ok(path.to_owned());
    }
    let url = url::Url::parse(path).map_err(|source| ResourceError::InvalidUrl {
        path: path.to_owned(),
        source,
    })?;
    let local = percent_decoded(url.path());
    let share = url
        .host_str()
        .filter(|host| !host.is_empty() && *host != "localhost");
    Ok(share.map_or_else(
        || {
            local
                .strip_prefix('/')
                .filter(|rest| is_drive(rest))
                .map_or_else(|| local.clone(), str::to_owned)
        },
        |host| format!("//{host}{local}"),
    ))
}

fn wsl_share(path: &str) -> Option<(&str, &str)> {
    let mut parts = path
        .strip_prefix("\\\\")
        .or_else(|| path.strip_prefix("//"))?
        .splitn(3, ['\\', '/']);
    let host = parts.next()?;
    let distribution = parts.next()?;
    let rest = parts.next()?;
    (host.eq_ignore_ascii_case("wsl.localhost") || host.eq_ignore_ascii_case("wsl$"))
        .then_some((distribution, rest))
}

fn inside_wsl(
    path: &str,
    drives: &Path,
    own: Option<&str>,
) -> Result<Option<PathBuf>, ResourceError> {
    let forward = |rest: &str| rest.replace('\\', "/");
    if is_drive(path) {
        let (letter, rest) = path.split_at(1);
        let (_, rest) = rest.split_at(2);
        return Ok(Some(
            drives.join(letter.to_ascii_lowercase()).join(forward(rest)),
        ));
    }
    match wsl_share(path) {
        None => Ok(None),
        Some((named, rest)) if own.is_some_and(|own| own.eq_ignore_ascii_case(named)) => {
            Ok(Some(Path::new("/").join(forward(rest))))
        }
        Some((named, _)) => Err(ResourceError::OtherDistribution {
            distribution: named.to_owned(),
        }),
    }
}

pub(crate) fn host_path(
    written: &Written,
    folder: &Path,
    host: &Host,
) -> Result<PathBuf, ResourceError> {
    let local = without_scheme(&written.path)?;
    let translated = match host.windows_drives.as_deref() {
        Some(drives) => inside_wsl(&local, drives, host.wsl_distribution.as_deref())?,
        None => None,
    };
    let path = translated.unwrap_or_else(|| PathBuf::from(&local));
    if written.from_home {
        return host
            .home
            .as_ref()
            .map(|home| home.join(&path))
            .ok_or(ResourceError::NoHome);
    }
    Ok(if path.is_absolute() {
        path
    } else {
        folder.join(path)
    })
}

pub(crate) struct Access {
    rules: Rules,
}

impl Access {
    #[must_use]
    pub(crate) fn load(engine_home: &Path, folder: &Path) -> Self {
        Self {
            rules: Rules::load(engine_home, folder),
        }
    }

    fn may_read(&self, path: &Path) -> Result<(), ResourceError> {
        self.rules
            .may_read(path)
            .map_err(|source| ResourceError::Denied {
                path: path.to_path_buf(),
                source,
            })
    }

    fn open_written(
        &self,
        written: &Written,
        folder: &Path,
        host: &Host,
    ) -> Result<Shown, ResourceError> {
        let unescaped = written.unescaped();
        let spellings = || std::iter::once(written).chain(unescaped.as_ref());
        for spelling in spellings() {
            match self.open_shown(&host_path(spelling, folder, host)?) {
                Err(ResourceError::Missing) => {}
                opened => return opened,
            }
        }
        for spelling in spellings() {
            match self.open_nested(spelling, folder, host) {
                Err(ResourceError::Missing) => {}
                opened => return opened,
            }
        }
        Err(ResourceError::Missing)
    }

    fn open_nested(
        &self,
        written: &Written,
        folder: &Path,
        host: &Host,
    ) -> Result<Shown, ResourceError> {
        let path = Path::new(&written.path);
        if written.from_home
            || path.is_absolute()
            || host_path(written, folder, host)? != folder.join(path)
        {
            return Err(ResourceError::Missing);
        }
        match nested::find(folder, path) {
            Nested::Only(found) => self.open_shown(&found),
            unsettled @ (Nested::Nowhere | Nested::Several | Nested::TooManyFolders) => {
                tracing::debug!(path = %path.display(), ?unsettled, "no single file in the thread's folder matches the link");
                Err(ResourceError::Missing)
            }
        }
    }

    fn open_shown(&self, live: &Path) -> Result<Shown, ResourceError> {
        self.may_read(live)?;
        let resolved = std::fs::canonicalize(live)
            .map(|resolved| without_verbatim_prefix(&resolved))
            .map_err(|error| io_failure(live, error))?;
        self.may_read(&resolved)?;
        let file = open_kept(&resolved).map_err(|error| io_failure(&resolved, error))?;
        #[cfg(target_os = "linux")]
        {
            use std::os::fd::AsRawFd as _;
            let fd_path = format!("/proc/self/fd/{}", file.as_raw_fd());
            let opened = std::fs::read_link(&fd_path).map_err(|source| ResourceError::Read {
                path: resolved.clone(),
                source,
            })?;
            self.may_read(&opened)?;
        }
        #[cfg(windows)]
        {
            let opened = beneath::final_path(&file).map_err(|source| ResourceError::Read {
                path: resolved.clone(),
                source,
            })?;
            self.may_read(&without_verbatim_prefix(&opened))?;
        }
        Ok(Shown::new(file, resolved))
    }
}

fn io_failure(path: &Path, error: std::io::Error) -> ResourceError {
    if error.kind() == std::io::ErrorKind::NotFound {
        ResourceError::Missing
    } else {
        ResourceError::Read {
            path: path.to_path_buf(),
            source: error,
        }
    }
}

#[cfg(unix)]
fn open_kept(path: &Path) -> std::io::Result<std::fs::File> {
    use rustix::fs::{Mode, OFlags};
    rustix::fs::open(
        path,
        OFlags::RDONLY | OFlags::NONBLOCK | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map(std::fs::File::from)
    .map_err(std::io::Error::from)
}

#[cfg(windows)]
fn open_kept(path: &Path) -> std::io::Result<std::fs::File> {
    use std::os::windows::fs::OpenOptionsExt as _;
    use windows::Win32::Storage::FileSystem::FILE_FLAG_BACKUP_SEMANTICS;
    std::fs::File::options()
        .read(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0)
        .open(path)
}

pub(crate) fn read_regular(file: std::fs::File, path: &Path) -> Result<Vec<u8>, ResourceError> {
    let too_large = |bytes| ResourceError::TooLarge {
        path: path.to_path_buf(),
        bytes,
    };
    let metadata = file.metadata().map_err(|error| io_failure(path, error))?;
    if !metadata.is_file() {
        return Err(ResourceError::NotRegular {
            path: path.to_path_buf(),
        });
    }
    if metadata.len() > MAX_RESOURCE_BYTES {
        return Err(too_large(metadata.len()));
    }
    let mut bytes = Vec::new();
    file.take(MAX_RESOURCE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| io_failure(path, error))?;
    if bytes.len() as u64 > MAX_RESOURCE_BYTES {
        Err(too_large(bytes.len() as u64))
    } else {
        Ok(bytes)
    }
}

pub(crate) fn without_verbatim_prefix(path: &Path) -> PathBuf {
    match path.to_str() {
        Some(text) => match (text.strip_prefix(r"\\?\UNC\"), text.strip_prefix(r"\\?\")) {
            (Some(share), _) => PathBuf::from(format!(r"\\{share}")),
            (None, Some(rest)) if rest.as_bytes().get(1) == Some(&b':') => PathBuf::from(rest),
            _ => path.to_path_buf(),
        },
        None => path.to_path_buf(),
    }
}

impl Hub {
    fn resource_access(&self, folder: &Path) -> Access {
        Access::load(&self.engines().home(EngineId::Claude), folder)
    }

    pub async fn read_resource(
        &self,
        thread: &Thread,
        item: Option<&ItemId>,
        written: &Written,
    ) -> Result<Vec<u8>, ResourceError> {
        self.with_resource(thread, item, written, Shown::read).await
    }

    pub async fn resource_range(
        &self,
        thread: &Thread,
        item: Option<&ItemId>,
        written: &Written,
        start: u64,
    ) -> Result<artisan_api::ResourceRange, ResourceError> {
        self.with_resource(thread, item, written, move |opened| opened.range(start))
            .await
    }

    async fn with_resource<T: Send + 'static>(
        &self,
        thread: &Thread,
        item: Option<&ItemId>,
        written: &Written,
        read: impl FnOnce(Shown) -> Result<T, ResourceError> + Send + 'static,
    ) -> Result<T, ResourceError> {
        let snapshot = item.and_then(|item| {
            self.store().resource_snapshot_target(
                &thread.id,
                item,
                &written.path,
                written.from_home,
            )
        });
        let keep_at_view = match item {
            Some(item) => self
                .store()
                .resource_kept_at_view(&thread.id, item)
                .await
                .map_err(ResourceError::KeptAtView)?,
            None => false,
        };
        let folder = self
            .thread_folder(thread)
            .await
            .map_err(ResourceError::Folder)?;
        let written = written.clone();
        let hub = self.clone();
        tokio::task::spawn_blocking(move || {
            if let Some(kept) = snapshot.as_deref() {
                match Shown::kept(kept) {
                    Ok(opened) => return read(opened),
                    Err(ResourceError::Missing) => {}
                    Err(error) => return Err(error),
                }
            }
            let opened = hub
                .resource_access(&folder)
                .open_written(&written, &folder, &HOST)?;
            match snapshot.as_deref().filter(|_| keep_at_view) {
                Some(target) => read(opened.keep_at_view(target)?),
                None => read(opened),
            }
        })
        .await
        .map_err(|source| ResourceError::Task {
            thread: thread.id.clone(),
            source,
        })?
    }

    pub(crate) async fn snapshot_resources(
        &self,
        thread_id: &ThreadId,
        item_id: &ItemId,
        shown: Vec<Written>,
    ) {
        if shown.is_empty() {
            return;
        }
        let thread = match self.store().thread(thread_id).await {
            Ok(Some(thread)) => thread,
            Ok(None) => {
                tracing::warn!(thread = %thread_id, item = %item_id, "resources not kept: the thread is gone");
                return;
            }
            Err(error) => {
                tracing::warn!(thread = %thread_id, item = %item_id, "resources not kept: {}", diagnostics::chain(&error));
                return;
            }
        };
        let folder = match self.thread_folder(&thread).await {
            Ok(folder) => folder,
            Err(error) => {
                tracing::warn!(thread = %thread_id, item = %item_id, "resources not kept: {}", diagnostics::chain(&error));
                return;
            }
        };
        let (hub, thread, item) = (self.clone(), thread_id.clone(), item_id.clone());
        let kept = tokio::task::spawn_blocking(move || {
            let access = hub.resource_access(&folder);
            let targets = shown.into_iter().filter_map(|written| {
                hub.store()
                    .resource_snapshot_target(&thread, &item, &written.path, written.from_home)
                    .map(|target| (written, target))
            });
            for (written, target) in targets {
                if target.is_file() {
                    continue;
                }
                if let Err(error) = access
                    .open_written(&written, &folder, &HOST)
                    .and_then(|mut shown| shown.capture(&target))
                {
                    tracing::debug!(%thread, %item, "resource not kept: {}", diagnostics::chain(&error));
                }
            }
        })
        .await;
        if let Err(error) = kept {
            tracing::warn!(thread = %thread_id, item = %item_id, "resource snapshot task: {error}");
        }
    }
}
