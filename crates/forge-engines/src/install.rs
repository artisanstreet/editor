use crate::engines::{
    Archive, Artifact, CLAUDE_RELEASES, Feed, NPM_REGISTRY, compare_versions, host_spec,
};
use crate::expansion::{Expansion, ExpansionError, Limits};
use artisan_api::{EngineId, InstallState};
use base64::Engine as _;
use sha2::Digest as _;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use tokio::io::AsyncWriteExt;

const MAX_DOWNLOAD_BYTES: u64 = 1024 * 1024 * 1024;
const UNPACK_LIMITS: Limits = Limits {
    bytes: 4 * 1024 * 1024 * 1024,
    files: 10_000,
    folders: 2_000,
    spare_space: 256 * 1024 * 1024,
};
const PROGRESS_STEP_BYTES: u64 = 2 * 1024 * 1024;

#[derive(Debug)]
pub(crate) enum Event {
    Loaded { version: Option<String> },
    Start { version: String },
    Progress { received: u64, total: Option<u64> },
    Downloaded,
    Done { version: String },
    Fail { message: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum State {
    Absent {},
    Installed {
        version: String,
    },
    Downloading {
        version: String,
        received: u64,
        total: Option<u64>,
        serving: Option<String>,
    },
    Verifying {
        version: String,
        serving: Option<String>,
    },
    Failed {
        message: String,
        serving: Option<String>,
    },
}

#[derive(Debug)]
pub(crate) struct Machine {
    state: State,
}

impl Machine {
    pub(crate) const fn state(&self) -> &State {
        &self.state
    }

    pub(crate) fn handle(&mut self, event: &Event) {
        let next = match (&mut self.state, event) {
            (State::Absent {}, Event::Start { version }) => Some(State::Downloading {
                version: version.clone(),
                received: 0,
                total: None,
                serving: None,
            }),
            (State::Absent {}, Event::Fail { message }) => Some(State::Failed {
                message: message.clone(),
                serving: None,
            }),
            (State::Installed { .. }, Event::Loaded { version: None }) => Some(State::Absent {}),
            (
                State::Installed { version, .. },
                Event::Loaded {
                    version: Some(found),
                }
                | Event::Done { version: found },
            ) if found != version => Some(State::Installed {
                version: found.clone(),
            }),
            (State::Installed { version, .. }, Event::Start { version: target }) => {
                Some(State::Downloading {
                    version: target.clone(),
                    received: 0,
                    total: None,
                    serving: Some(version.clone()),
                })
            }
            (State::Installed { version, .. }, Event::Fail { message }) => Some(State::Failed {
                message: message.clone(),
                serving: Some(version.clone()),
            }),
            (
                State::Downloading {
                    received, total, ..
                },
                Event::Progress {
                    received: now,
                    total: of,
                },
            ) => {
                *received = *now;
                *total = *of;
                None
            }
            (
                State::Downloading {
                    version, serving, ..
                },
                Event::Downloaded,
            ) => Some(State::Verifying {
                version: version.clone(),
                serving: serving.clone(),
            }),
            (
                State::Absent {},
                Event::Loaded {
                    version: Some(version),
                }
                | Event::Done { version },
            )
            | (
                State::Downloading { .. } | State::Verifying { .. } | State::Failed { .. },
                Event::Done { version },
            )
            | (
                State::Failed { .. },
                Event::Loaded {
                    version: Some(version),
                },
            ) => Some(State::Installed {
                version: version.clone(),
            }),
            (
                State::Downloading { serving, .. } | State::Verifying { serving, .. },
                Event::Fail { message },
            ) => Some(State::Failed {
                message: message.clone(),
                serving: serving.clone(),
            }),
            (State::Failed { serving, .. }, Event::Start { version }) => Some(State::Downloading {
                version: version.clone(),
                received: 0,
                total: None,
                serving: serving.clone(),
            }),
            _ => None,
        };
        if let Some(next) = next {
            self.state = next;
        }
    }
}

pub(crate) const fn machine() -> Machine {
    Machine {
        state: State::Absent {},
    }
}

pub(crate) fn view(state: &State) -> InstallState {
    match state {
        State::Absent {} => InstallState::Absent,
        State::Downloading {
            version,
            received,
            total,
            ..
        } => InstallState::Downloading {
            version: version.clone(),
            received: *received,
            total: *total,
        },
        State::Verifying { version, .. } => InstallState::Verifying {
            version: version.clone(),
        },
        State::Installed { version } => InstallState::Installed {
            version: version.clone(),
            update: None,
        },
        State::Failed { message, serving } => InstallState::Failed {
            message: serving.as_ref().map_or_else(
                || message.clone(),
                |version| format!("{message} (still using {version})"),
            ),
        },
    }
}

pub(crate) const fn settled(state: &State) -> bool {
    matches!(
        state,
        State::Absent {} | State::Installed { .. } | State::Failed { .. }
    )
}

#[derive(Clone, Debug)]
pub(crate) struct Layout {
    root: PathBuf,
}

impl Layout {
    pub(crate) fn new(data_dir: &Path) -> Self {
        Self {
            root: data_dir.join("engines"),
        }
    }

    fn engine_dir(&self, engine: EngineId) -> PathBuf {
        self.root.join(engine.as_str())
    }

    pub(crate) fn pooled_accounts(&self, engine: EngineId) -> PathBuf {
        self.engine_dir(engine).join("accounts")
    }

    fn versions(&self, engine: EngineId) -> PathBuf {
        self.engine_dir(engine).join("versions")
    }

    pub(crate) fn version_dir(&self, engine: EngineId, version: &str) -> PathBuf {
        self.versions(engine).join(version)
    }

    pub(crate) fn home(&self, engine: EngineId) -> PathBuf {
        self.engine_dir(engine).join("home")
    }

    pub(crate) fn usage_history(&self) -> PathBuf {
        self.root.join("usage-history.sqlite3")
    }

    pub(crate) fn current(&self, engine: EngineId) -> Result<Option<String>, ReadPointerError> {
        read_pointer(&self.engine_dir(engine).join("current"))
    }

    pub(crate) fn previous(&self, engine: EngineId) -> Result<Option<String>, ReadPointerError> {
        read_pointer(&self.engine_dir(engine).join("previous"))
    }

    pub(crate) fn executable(&self, engine: EngineId, version: &str) -> Option<PathBuf> {
        let entry = host_spec(engine).artifact?.entry;
        let path = self.version_dir(engine, version).join(entry);
        path.is_file().then_some(path)
    }

    pub(crate) fn installed(&self, engine: EngineId) -> Result<Option<String>, ReadPointerError> {
        Ok(self
            .current(engine)?
            .filter(|version| self.executable(engine, version).is_some()))
    }

    pub(crate) fn following(&self, engine: EngineId) -> Result<Option<String>, ReadPointerError> {
        let Some(version) = self.installed(engine)? else {
            return Ok(None);
        };
        let pin = self.version_dir(engine, &version).join(".pinned");
        let pinned = pin
            .try_exists()
            .map_err(|source| ReadPointerError::Read { path: pin, source })?;
        Ok((!pinned).then_some(version))
    }

    pub(crate) fn binary(&self, engine: EngineId) -> Result<Option<PathBuf>, ReadPointerError> {
        Ok(self
            .current(engine)?
            .and_then(|version| self.executable(engine, &version)))
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ReadPointerError {
    #[error("read the engine version pointer {}", path.display())]
    Read {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("the engine version pointer {} names an unusable version", path.display())]
    Unusable {
        path: PathBuf,
        #[source]
        source: UnusableVersion,
    },
}

fn read_pointer(path: &Path) -> Result<Option<String>, ReadPointerError> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(source) => {
            return Err(ReadPointerError::Read {
                path: path.to_owned(),
                source,
            });
        }
    };
    let version = text.trim();
    check_version(version).map_err(|source| ReadPointerError::Unusable {
        path: path.to_owned(),
        source,
    })?;
    Ok(Some(version.to_owned()))
}

#[derive(Debug, thiserror::Error)]
#[error("unusable version {version:?}")]
pub struct UnusableVersion {
    pub version: String,
}

pub(crate) fn check_version(version: &str) -> Result<(), UnusableVersion> {
    let usable = !version.is_empty()
        && version.len() <= 64
        && !version.starts_with('.')
        && version
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b".-_+".contains(&byte));
    if usable {
        Ok(())
    } else {
        Err(UnusableVersion {
            version: version.to_owned(),
        })
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SwitchError {
    #[error(transparent)]
    Pointer(ReadPointerError),
    #[error("write {}", path.display())]
    Write {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("remove the version pin {}", path.display())]
    Unpin {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("replace {}", path.display())]
    Replace {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

fn write_pointer(path: &Path, version: &str) -> Result<(), SwitchError> {
    let temporary = path.with_extension("tmp");
    fs::write(&temporary, format!("{version}\n")).map_err(|source| SwitchError::Write {
        path: temporary.clone(),
        source,
    })?;
    fs::rename(&temporary, path).map_err(|source| SwitchError::Replace {
        path: path.to_owned(),
        source,
    })
}

#[derive(Clone, Copy)]
pub(crate) enum Selection {
    Latest,
    Pinned,
}

pub(crate) fn select(
    layout: &Layout,
    engine: EngineId,
    version: &str,
    selection: Selection,
) -> Result<(), SwitchError> {
    let path = layout.version_dir(engine, version).join(".pinned");
    match selection {
        Selection::Pinned => write_pointer(&path, version)?,
        Selection::Latest => match fs::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(source) => return Err(SwitchError::Unpin { path, source }),
        },
    }
    switch(layout, engine, version)
}

pub(crate) fn switch(layout: &Layout, engine: EngineId, version: &str) -> Result<(), SwitchError> {
    let dir = layout.engine_dir(engine);
    let current = layout.current(engine).map_err(SwitchError::Pointer)?;
    if current.as_deref() != Some(version) {
        if let Some(old) = &current {
            write_pointer(&dir.join("previous"), old)?;
        }
        write_pointer(&dir.join("current"), version)?;
        tracing::info!(%engine, version, previous = current.as_deref(), "engine version switched");
    }
    Ok(())
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum UsageLockError {
    #[error("engine home {} has no parent", home.display())]
    NoParent { home: PathBuf },
    #[error("create {}", path.display())]
    Create {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("open the engine usage lock {}", path.display())]
    Open {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

pub(crate) fn usage_lock(home: &Path) -> Result<fs::File, UsageLockError> {
    let dir = home.parent().ok_or_else(|| UsageLockError::NoParent {
        home: home.to_owned(),
    })?;
    fs::create_dir_all(dir).map_err(|source| UsageLockError::Create {
        path: dir.to_owned(),
        source,
    })?;
    let path = dir.join("usage.lock");
    fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)
        .map_err(|source| UsageLockError::Open { path, source })
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum PruneError {
    #[error("open the {} usage lock", engine.display_name())]
    UsageLock {
        engine: EngineId,
        #[source]
        source: UsageLockError,
    },
    #[error("try the {} usage lock", engine.display_name())]
    TryLock {
        engine: EngineId,
        #[source]
        source: io::Error,
    },
    #[error("find the {} versions to keep", engine.display_name())]
    Pointer {
        engine: EngineId,
        #[source]
        source: ReadPointerError,
    },
    #[error("list the installed {} versions in {}", engine.display_name(), path.display())]
    List {
        engine: EngineId,
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

pub(crate) fn prune(layout: &Layout, engine: EngineId) -> Result<(), PruneError> {
    let usage = usage_lock(&layout.home(engine))
        .map_err(|source| PruneError::UsageLock { engine, source })?;
    match fs2::FileExt::try_lock_exclusive(&usage) {
        Ok(()) => {}
        Err(error) if error.kind() == fs2::lock_contended_error().kind() => return Ok(()),
        Err(source) => return Err(PruneError::TryLock { engine, source }),
    }
    let pointer = |source| PruneError::Pointer { engine, source };
    let keep = [
        layout.current(engine).map_err(pointer)?,
        layout.previous(engine).map_err(pointer)?,
    ];
    let versions = layout.versions(engine);
    let entries = match fs::read_dir(&versions) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(source) => {
            return Err(PruneError::List {
                engine,
                path: versions,
                source,
            });
        }
    };
    for entry in entries {
        let entry = entry.map_err(|source| PruneError::List {
            engine,
            path: versions.clone(),
            source,
        })?;
        let name = entry.file_name();
        if keep
            .iter()
            .flatten()
            .any(|version| name == version.as_str())
        {
            continue;
        }
        let path = entry.path();
        let removed = if path.is_dir() {
            fs::remove_dir_all(&path)
        } else {
            fs::remove_file(&path)
        };
        if let Err(error) = removed {
            tracing::warn!(%engine, path = %path.display(), %error, "could not remove an old engine version");
        }
    }
    Ok(())
}

#[derive(Debug, thiserror::Error)]
pub enum LockError {
    #[error("create {}", path.display())]
    Create {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("open {}", path.display())]
    Open {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("lock {}", path.display())]
    Lock {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("wait for the install lock task")]
    Task(#[source] tokio::task::JoinError),
}

pub(crate) async fn lock(layout: &Layout, engine: EngineId) -> Result<fs::File, LockError> {
    let dir = layout.engine_dir(engine);
    tokio::task::spawn_blocking(move || {
        fs::create_dir_all(dir.join("versions")).map_err(|source| LockError::Create {
            path: dir.clone(),
            source,
        })?;
        let path = dir.join("install.lock");
        let file = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&path)
            .map_err(|source| LockError::Open {
                path: path.clone(),
                source,
            })?;
        fs2::FileExt::lock_exclusive(&file).map_err(|source| LockError::Lock { path, source })?;
        Ok(file)
    })
    .await
    .map_err(LockError::Task)?
}

#[derive(Clone, Debug)]
pub(crate) struct Resolved {
    pub version: String,
    pub url: String,
    pub digest: Expected,
}

#[derive(Clone, Debug)]
pub(crate) enum Expected {
    Sha256 { hex: String, size: u64 },
    Sha512(Vec<u8>),
}

#[derive(Debug, thiserror::Error)]
pub enum GetError {
    #[error("fetch {url}")]
    Request {
        url: String,
        #[source]
        source: reqwest::Error,
    },
    #[error("read {url}")]
    Body {
        url: String,
        #[source]
        source: reqwest::Error,
    },
    #[error("parse {url}")]
    Json {
        url: String,
        #[source]
        source: serde_json::Error,
    },
}

async fn get(http: &reqwest::Client, url: &str) -> Result<reqwest::Response, GetError> {
    http.get(url)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|source| GetError::Request {
            url: url.to_owned(),
            source,
        })
}

async fn get_text(http: &reqwest::Client, url: &str) -> Result<String, GetError> {
    get(http, url)
        .await?
        .text()
        .await
        .map_err(|source| GetError::Body {
            url: url.to_owned(),
            source,
        })
}

async fn get_json(http: &reqwest::Client, url: &str) -> Result<serde_json::Value, GetError> {
    let text = get_text(http, url).await?;
    parse_json(url, &text)
}

fn parse_json(url: &str, text: &str) -> Result<serde_json::Value, GetError> {
    serde_json::from_str(text).map_err(|source| GetError::Json {
        url: url.to_owned(),
        source,
    })
}

fn npm_name(package: &str) -> String {
    package.replace('/', "%2f")
}

#[derive(Debug, thiserror::Error)]
pub enum LatestVersionError {
    #[error("ask the feed for the latest version")]
    Get(#[source] GetError),
    #[error("{package} has no {tag:?} tag")]
    NoTag {
        package: &'static str,
        tag: &'static str,
    },
    #[error("{url} names no version")]
    NoVersion { url: String },
    #[error("the feed's latest version is unusable")]
    Unusable(#[source] UnusableVersion),
}

pub(crate) async fn latest_version(
    http: &reqwest::Client,
    feed: Feed,
) -> Result<String, LatestVersionError> {
    let version = match feed {
        Feed::Claude { .. } => get_text(http, &format!("{CLAUDE_RELEASES}/latest"))
            .await
            .map_err(LatestVersionError::Get)?
            .trim()
            .to_owned(),
        Feed::Npm {
            package, dist_tag, ..
        } => {
            let url = format!("{NPM_REGISTRY}/-/package/{}/dist-tags", npm_name(package));
            let tags = get_json(http, &url)
                .await
                .map_err(LatestVersionError::Get)?;
            tags.get(dist_tag)
                .and_then(serde_json::Value::as_str)
                .ok_or(LatestVersionError::NoTag {
                    package,
                    tag: dist_tag,
                })?
                .to_owned()
        }
        Feed::Antigravity { platform, .. } => {
            let url = format!("{ANTIGRAVITY_UPDATER}/manifests/{platform}.json");
            get_json(http, &url)
                .await
                .map_err(LatestVersionError::Get)?
                .get("version")
                .and_then(serde_json::Value::as_str)
                .ok_or_else(|| LatestVersionError::NoVersion { url: url.clone() })?
                .to_owned()
        }
        Feed::Release { repository, .. } => {
            let url =
                format!("https://github.com/{repository}/releases/latest/download/manifest.json");
            get_json(http, &url)
                .await
                .map_err(LatestVersionError::Get)?
                .get("version")
                .and_then(serde_json::Value::as_str)
                .ok_or_else(|| LatestVersionError::NoVersion { url: url.clone() })?
                .to_owned()
        }
    };
    check_version(&version).map_err(LatestVersionError::Unusable)?;
    Ok(version)
}

const CLAUDE_NPM_PACKAGE: &str = "@anthropic-ai/claude-code";
const MAX_LISTED_VERSIONS: usize = 40;

pub(crate) async fn published_versions(
    http: &reqwest::Client,
    feed: Feed,
) -> Result<Vec<String>, GetError> {
    let (package, channel) = match feed {
        Feed::Claude { .. } => (CLAUDE_NPM_PACKAGE, "latest"),
        Feed::Npm {
            package, dist_tag, ..
        } => (package, dist_tag),
        Feed::Release { repository, .. } => return release_versions(http, repository).await,
        Feed::Antigravity { .. } => {
            let releases = antigravity_releases(http).await?;
            let mut versions: Vec<String> = releases
                .into_iter()
                .map(|release| release.version)
                .filter(|version| check_version(version).is_ok())
                .collect();
            versions.sort_by(|left, right| compare_versions(right, left));
            versions.dedup();
            versions.truncate(MAX_LISTED_VERSIONS);
            return Ok(versions);
        }
    };
    let url = format!("{NPM_REGISTRY}/{}", npm_name(package));
    let text = http
        .get(&url)
        .header(
            reqwest::header::ACCEPT,
            "application/vnd.npm.install-v1+json",
        )
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|source| GetError::Request {
            url: url.clone(),
            source,
        })?
        .text()
        .await
        .map_err(|source| GetError::Body {
            url: url.clone(),
            source,
        })?;
    let packument = parse_json(&url, &text)?;
    Ok(channel_versions(&packument, channel))
}

async fn release_versions(
    http: &reqwest::Client,
    repository: &str,
) -> Result<Vec<String>, GetError> {
    let url = format!(
        "https://api.github.com/repos/{repository}/releases?per_page={MAX_LISTED_VERSIONS}"
    );
    Ok(tagged_versions(&get_json(http, &url).await?))
}

fn tagged_versions(releases: &serde_json::Value) -> Vec<String> {
    let mut versions: Vec<String> = releases
        .as_array()
        .into_iter()
        .flatten()
        .filter(|release| release.get("draft").and_then(serde_json::Value::as_bool) != Some(true))
        .filter_map(|release| release.get("tag_name")?.as_str()?.strip_prefix(RELEASE_TAG))
        .filter(|version| check_version(version).is_ok())
        .map(str::to_owned)
        .collect();
    versions.sort_by(|left, right| compare_versions(right, left));
    versions.dedup();
    versions.truncate(MAX_LISTED_VERSIONS);
    versions
}

const RELEASE_TAG: &str = "artisan-v";
const ANTIGRAVITY_UPDATER: &str =
    "https://antigravity-cli-auto-updater-974169037036.us-central1.run.app";
const ANTIGRAVITY_BUCKET: &str =
    "https://storage.googleapis.com/antigravity-public/antigravity-cli";

#[derive(serde::Deserialize)]
struct AntigravityRelease {
    version: String,
    execution_id: String,
}

async fn antigravity_releases(http: &reqwest::Client) -> Result<Vec<AntigravityRelease>, GetError> {
    let url = format!("{ANTIGRAVITY_UPDATER}/releases");
    let listing = get_json(http, &url).await?;
    serde_json::from_value(listing).map_err(|source| GetError::Json { url, source })
}

async fn resolve_antigravity(
    http: &reqwest::Client,
    folder: &'static str,
    version: &str,
) -> Result<(String, Expected), ResolveError> {
    let failed = |source| ResolveError::Get {
        version: version.to_owned(),
        source,
    };
    let release = antigravity_releases(http)
        .await
        .map_err(failed)?
        .into_iter()
        .find(|release| release.version == version)
        .ok_or_else(|| ResolveError::Unlisted {
            version: version.to_owned(),
        })?;
    if !release
        .execution_id
        .bytes()
        .all(|byte| byte.is_ascii_digit())
    {
        return Err(missing(version, folder, "usable build id"));
    }
    let build = format!(
        "{ANTIGRAVITY_BUCKET}/{version}-{}/{folder}/",
        release.execution_id
    );
    let url = format!("{build}manifest.json");
    let manifest = get_manifest(http, &url, version).await?;
    if manifest.get("version").and_then(serde_json::Value::as_str) != Some(version) {
        return Err(ResolveError::OtherVersion {
            url,
            version: version.to_owned(),
        });
    }
    let download = manifest
        .get("url")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| missing(version, folder, "url"))?;
    let file = download
        .strip_prefix(&build)
        .filter(|file| {
            !file.is_empty()
                && file
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b".-_".contains(&byte))
        })
        .ok_or_else(|| ResolveError::OutsideBucket {
            version: version.to_owned(),
            url: download.to_owned(),
        })?;
    let digest = manifest
        .get("sha512")
        .and_then(serde_json::Value::as_str)
        .and_then(|hex| hex::decode(hex).ok())
        .filter(|digest| digest.len() == 64)
        .ok_or_else(|| missing(version, folder, "sha512"))?;
    Ok((format!("{build}{file}"), Expected::Sha512(digest)))
}

fn channel_versions(packument: &serde_json::Value, channel: &str) -> Vec<String> {
    let on_channel = |version: &str| match version.split_once('-') {
        None => channel == "latest",
        Some((_, suffix)) => {
            channel != "latest"
                && suffix
                    .strip_prefix(channel)
                    .and_then(|rest| rest.strip_prefix('-'))
                    .is_some_and(|number| {
                        !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())
                    })
        }
    };
    let mut versions: Vec<String> = packument
        .get("versions")
        .and_then(serde_json::Value::as_object)
        .into_iter()
        .flat_map(serde_json::Map::keys)
        .filter(|version| check_version(version).is_ok() && on_channel(version))
        .cloned()
        .collect();
    versions.sort_by(|left, right| compare_versions(right, left));
    versions.dedup();
    versions.truncate(MAX_LISTED_VERSIONS);
    versions
}

#[derive(Debug, thiserror::Error)]
pub enum ResolveError {
    #[error("resolve the version")]
    Unusable(#[source] UnusableVersion),
    #[error("fetch the manifest for {version}")]
    Get {
        version: String,
        #[source]
        source: GetError,
    },
    #[error("the manifest {url} names another version than {version}")]
    OtherVersion { url: String, version: String },
    #[error("{version} has no {platform} build")]
    NoBuild {
        version: String,
        platform: &'static str,
    },
    #[error("the {platform} build of {version} has no {field}")]
    Missing {
        version: String,
        platform: &'static str,
        field: &'static str,
    },
    #[error("Antigravity's release list has no {version}")]
    Unlisted { version: String },
    #[error("Antigravity {version} points outside Google's release bucket: {url}")]
    OutsideBucket { version: String, url: String },
    #[error("{package} {version} points outside the registry: {tarball}")]
    OutsideRegistry {
        package: &'static str,
        version: String,
        tarball: String,
    },
    #[error("decode the npm integrity of {package} {version}")]
    Integrity {
        package: &'static str,
        version: String,
        #[source]
        source: base64::DecodeError,
    },
}

fn manifest_entry<'a>(
    manifest: &'a serde_json::Value,
    url: &str,
    version: &str,
    platform: &'static str,
) -> Result<&'a serde_json::Value, ResolveError> {
    if manifest.get("version").and_then(serde_json::Value::as_str) != Some(version) {
        return Err(ResolveError::OtherVersion {
            url: url.to_owned(),
            version: version.to_owned(),
        });
    }
    manifest
        .pointer(&format!("/platforms/{platform}"))
        .ok_or_else(|| ResolveError::NoBuild {
            version: version.to_owned(),
            platform,
        })
}

fn missing(version: &str, platform: &'static str, field: &'static str) -> ResolveError {
    ResolveError::Missing {
        version: version.to_owned(),
        platform,
        field,
    }
}

async fn get_manifest(
    http: &reqwest::Client,
    url: &str,
    version: &str,
) -> Result<serde_json::Value, ResolveError> {
    get_json(http, url)
        .await
        .map_err(|source| ResolveError::Get {
            version: version.to_owned(),
            source,
        })
}

pub(crate) async fn resolve(
    http: &reqwest::Client,
    feed: Feed,
    version: &str,
) -> Result<Resolved, ResolveError> {
    check_version(version).map_err(ResolveError::Unusable)?;
    let (url, digest) = match feed {
        Feed::Claude { platform, binary } => {
            let url = format!("{CLAUDE_RELEASES}/{version}/manifest.json");
            let manifest = get_manifest(http, &url, version).await?;
            let entry = manifest_entry(&manifest, &url, version, platform)?;
            let hex = entry
                .get("checksum")
                .and_then(serde_json::Value::as_str)
                .ok_or_else(|| missing(version, platform, "checksum"))?;
            let size = entry
                .get("size")
                .and_then(serde_json::Value::as_u64)
                .ok_or_else(|| missing(version, platform, "size"))?;
            (
                format!("{CLAUDE_RELEASES}/{version}/{platform}/{binary}"),
                Expected::Sha256 {
                    hex: hex.to_ascii_lowercase(),
                    size,
                },
            )
        }
        Feed::Npm {
            package, suffix, ..
        } => {
            let url = format!("{NPM_REGISTRY}/{}/{version}{suffix}", npm_name(package));
            let document = get_manifest(http, &url, version).await?;
            let tarball = document
                .pointer("/dist/tarball")
                .and_then(serde_json::Value::as_str)
                .ok_or_else(|| missing(version, "npm", "tarball"))?;
            if !tarball.starts_with(&format!("{NPM_REGISTRY}/{package}/-/")) {
                return Err(ResolveError::OutsideRegistry {
                    package,
                    version: version.to_owned(),
                    tarball: tarball.to_owned(),
                });
            }
            let integrity = document
                .pointer("/dist/integrity")
                .and_then(serde_json::Value::as_str)
                .and_then(|value| value.strip_prefix("sha512-"))
                .ok_or_else(|| missing(version, "npm", "sha512 integrity"))?;
            let digest = base64::engine::general_purpose::STANDARD
                .decode(integrity)
                .map_err(|source| ResolveError::Integrity {
                    package,
                    version: version.to_owned(),
                    source,
                })?;
            (tarball.to_owned(), Expected::Sha512(digest))
        }
        Feed::Release {
            repository,
            platform,
        } => resolve_release(http, repository, platform, version).await?,
        Feed::Antigravity { folder, .. } => resolve_antigravity(http, folder, version).await?,
    };
    Ok(Resolved {
        version: version.to_owned(),
        url,
        digest,
    })
}

async fn resolve_release(
    http: &reqwest::Client,
    repository: &str,
    platform: &'static str,
    version: &str,
) -> Result<(String, Expected), ResolveError> {
    let release =
        format!("https://github.com/{repository}/releases/download/{RELEASE_TAG}{version}");
    let url = format!("{release}/manifest.json");
    let manifest = get_manifest(http, &url, version).await?;
    let entry = manifest_entry(&manifest, &url, version, platform)?;
    let asset = entry
        .get("asset")
        .and_then(serde_json::Value::as_str)
        .filter(|asset| {
            !asset.is_empty()
                && asset
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b".-_".contains(&byte))
        })
        .ok_or_else(|| missing(version, platform, "usable asset name"))?;
    let hex = entry
        .get("sha256")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| missing(version, platform, "sha256"))?;
    let size = entry
        .get("size")
        .and_then(serde_json::Value::as_u64)
        .ok_or_else(|| missing(version, platform, "size"))?;
    Ok((
        format!("{release}/{asset}"),
        Expected::Sha256 {
            hex: hex.to_ascii_lowercase(),
            size,
        },
    ))
}

enum Hasher {
    Sha256(sha2::Sha256),
    Sha512(sha2::Sha512),
}

#[derive(Debug, thiserror::Error)]
pub enum FetchError {
    #[error("stage {} {version} in {}", engine.display_name(), path.display())]
    Stage {
        engine: EngineId,
        version: String,
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("install {} {version}", engine.display_name())]
    Unusable {
        engine: EngineId,
        version: String,
        #[source]
        source: UnusableVersion,
    },
    #[error("download {} {version}", engine.display_name())]
    Download {
        engine: EngineId,
        version: String,
        #[source]
        source: DownloadError,
    },
    #[error("verify {} {version} from {url}", engine.display_name())]
    Verify {
        engine: EngineId,
        version: String,
        url: String,
        #[source]
        source: VerifyError,
    },
    #[error("unpack {} {version}", engine.display_name())]
    Unpack {
        engine: EngineId,
        version: String,
        #[source]
        source: UnpackError,
    },
    #[error("remove the old {} {version} at {}", engine.display_name(), path.display())]
    RemoveOld {
        engine: EngineId,
        version: String,
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("move {} {version} into {}", engine.display_name(), path.display())]
    Place {
        engine: EngineId,
        version: String,
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("make {} {version} current", engine.display_name())]
    Switch {
        engine: EngineId,
        version: String,
        #[source]
        source: SwitchError,
    },
    #[error("wait for the {} {version} unpack task", engine.display_name())]
    Task {
        engine: EngineId,
        version: String,
        #[source]
        source: tokio::task::JoinError,
    },
}

#[derive(Debug)]
pub(crate) struct Staged {
    scratch: tempfile::TempDir,
    engine: EngineId,
    version: String,
    entry: &'static str,
}

impl Staged {
    fn unpacked(&self) -> PathBuf {
        self.scratch.path().join("unpacked")
    }

    pub(crate) fn program(&self) -> PathBuf {
        self.unpacked().join(self.entry)
    }

    pub(crate) fn home(&self) -> &Path {
        self.scratch.path()
    }

    pub(crate) fn activate(&self, layout: &Layout, selection: Selection) -> Result<(), FetchError> {
        let engine = self.engine;
        let version = &self.version;
        let target = layout.version_dir(engine, version);
        match fs::remove_dir_all(&target) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(source) => {
                return Err(FetchError::RemoveOld {
                    engine,
                    version: version.clone(),
                    path: target,
                    source,
                });
            }
        }
        fs::rename(self.unpacked(), &target).map_err(|source| FetchError::Place {
            engine,
            version: version.clone(),
            path: target,
            source,
        })?;
        select(layout, engine, version, selection).map_err(|source| FetchError::Switch {
            engine,
            version: version.clone(),
            source,
        })
    }
}

pub(crate) async fn stage(
    layout: &Layout,
    http: &reqwest::Client,
    engine: EngineId,
    artifact: Artifact,
    resolved: &Resolved,
    report: &(dyn Fn(Event) + Send + Sync),
) -> Result<Staged, FetchError> {
    let version = &resolved.version;
    check_version(version).map_err(|source| FetchError::Unusable {
        engine,
        version: version.clone(),
        source,
    })?;
    let dir = layout.engine_dir(engine);
    let scratch = tempfile::Builder::new()
        .prefix(".incoming-")
        .tempdir_in(&dir)
        .map_err(|source| FetchError::Stage {
            engine,
            version: version.clone(),
            path: dir,
            source,
        })?;
    let download = scratch.path().join("download");
    report(Event::Start {
        version: version.clone(),
    });
    let (size, digest) = download_to(http, &resolved.url, &download, &resolved.digest, report)
        .await
        .map_err(|source| FetchError::Download {
            engine,
            version: version.clone(),
            source,
        })?;
    report(Event::Downloaded);
    verify(&resolved.digest, size, &digest).map_err(|source| FetchError::Verify {
        engine,
        version: version.clone(),
        url: resolved.url.clone(),
        source,
    })?;
    let staged = Staged {
        scratch,
        engine,
        version: version.clone(),
        entry: artifact.entry,
    };
    tokio::task::spawn_blocking(move || {
        unpack(artifact, &download, &staged.unpacked(), UNPACK_LIMITS).map_err(|source| {
            FetchError::Unpack {
                engine,
                version: staged.version.clone(),
                source,
            }
        })?;
        Ok(staged)
    })
    .await
    .map_err(|source| FetchError::Task {
        engine,
        version: version.clone(),
        source,
    })?
}

#[derive(Debug, thiserror::Error)]
pub enum DownloadError {
    #[error("start the download")]
    Get(#[source] GetError),
    #[error("{url} is {total} bytes, more than we accept")]
    TooLarge { url: String, total: u64 },
    #[error("{url} is larger than we accept")]
    Oversized { url: String },
    #[error("create {}", path.display())]
    Create {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("download {url}")]
    Chunk {
        url: String,
        #[source]
        source: reqwest::Error,
    },
    #[error("write {}", path.display())]
    Write {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("sync {}", path.display())]
    Sync {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

async fn download_to(
    http: &reqwest::Client,
    url: &str,
    path: &Path,
    expected: &Expected,
    report: &(dyn Fn(Event) + Send + Sync),
) -> Result<(u64, Vec<u8>), DownloadError> {
    let mut response = get(http, url).await.map_err(DownloadError::Get)?;
    let total = response.content_length();
    if let Some(total) = total
        && total > MAX_DOWNLOAD_BYTES
    {
        return Err(DownloadError::TooLarge {
            url: url.to_owned(),
            total,
        });
    }
    let write_error = |source| DownloadError::Write {
        path: path.to_owned(),
        source,
    };
    let mut file = tokio::fs::File::create(path)
        .await
        .map_err(|source| DownloadError::Create {
            path: path.to_owned(),
            source,
        })?;
    let mut hasher = match expected {
        Expected::Sha256 { .. } => Hasher::Sha256(sha2::Sha256::new()),
        Expected::Sha512(_) => Hasher::Sha512(sha2::Sha512::new()),
    };
    let (mut received, mut reported) = (0_u64, 0_u64);
    report(Event::Progress { received, total });
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|source| DownloadError::Chunk {
            url: url.to_owned(),
            source,
        })?
    {
        received += chunk.len() as u64;
        if received > MAX_DOWNLOAD_BYTES {
            return Err(DownloadError::Oversized {
                url: url.to_owned(),
            });
        }
        match &mut hasher {
            Hasher::Sha256(hasher) => hasher.update(&chunk),
            Hasher::Sha512(hasher) => hasher.update(&chunk),
        }
        file.write_all(&chunk).await.map_err(write_error)?;
        if received - reported >= PROGRESS_STEP_BYTES {
            reported = received;
            report(Event::Progress { received, total });
        }
    }
    file.flush().await.map_err(write_error)?;
    file.sync_all()
        .await
        .map_err(|source| DownloadError::Sync {
            path: path.to_owned(),
            source,
        })?;
    report(Event::Progress { received, total });
    let digest = match hasher {
        Hasher::Sha256(hasher) => hasher.finalize().to_vec(),
        Hasher::Sha512(hasher) => hasher.finalize().to_vec(),
    };
    Ok((received, digest))
}

#[derive(Debug, thiserror::Error)]
pub enum VerifyError {
    #[error("size {size} does not match the published {want}")]
    Size { size: u64, want: u64 },
    #[error("SHA-256 {got} does not match the published {want}")]
    Sha256 { got: String, want: String },
    #[error("SHA-512 does not match the published integrity")]
    Sha512,
}

fn verify(expected: &Expected, size: u64, digest: &[u8]) -> Result<(), VerifyError> {
    match expected {
        Expected::Sha256 { hex, size: want } => {
            if size != *want {
                return Err(VerifyError::Size { size, want: *want });
            }
            let got = hex::encode(digest);
            if got != *hex {
                return Err(VerifyError::Sha256 {
                    got,
                    want: hex.clone(),
                });
            }
        }
        Expected::Sha512(want) => {
            if digest != want.as_slice() {
                return Err(VerifyError::Sha512);
            }
        }
    }
    Ok(())
}

#[derive(Debug, thiserror::Error)]
pub enum UnpackError {
    #[error("clear {}", path.display())]
    Clear {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("create {}", path.display())]
    Create {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("move the download to {}", path.display())]
    Move {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("open {}", path.display())]
    Open {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("read the archive {}", path.display())]
    Read {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("unsafe archive member {}", member.display())]
    Unsafe { member: PathBuf },
    #[error("the archive is too large to unpack")]
    TooLarge(#[source] ExpansionError),
    #[error("the archive links {} elsewhere", member.display())]
    Link { member: PathBuf },
    #[error("unpack {}", member.display())]
    Member {
        member: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("the download has no {entry}")]
    NoEntry { entry: &'static str },
    #[error("make {} executable", path.display())]
    Permissions {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "every other tar entry type (devices, fifos, GNU and PAX headers) is skipped"
)]
fn unpack(
    artifact: Artifact,
    download: &Path,
    dest: &Path,
    limits: Limits,
) -> Result<(), UnpackError> {
    let create = |path: &Path| {
        fs::create_dir_all(path).map_err(|source| UnpackError::Create {
            path: path.to_owned(),
            source,
        })
    };
    if dest.exists() {
        fs::remove_dir_all(dest).map_err(|source| UnpackError::Clear {
            path: dest.to_owned(),
            source,
        })?;
    }
    create(dest)?;
    match artifact.archive {
        Archive::Binary => {
            let to = dest.join(artifact.entry);
            fs::rename(download, &to)
                .or_else(|_| fs::copy(download, &to).map(drop))
                .map_err(|source| UnpackError::Move { path: to, source })?;
        }
        Archive::TarGz => {
            let read = |source| UnpackError::Read {
                path: download.to_owned(),
                source,
            };
            let file = fs::File::open(download).map_err(|source| UnpackError::Open {
                path: download.to_owned(),
                source,
            })?;
            let mut archive =
                tar::Archive::new(flate2::read::GzDecoder::new(io::BufReader::new(file)));
            let mut expansion = Expansion::new(dest, limits);
            for entry in archive.entries().map_err(read)? {
                let mut entry = entry.map_err(read)?;
                let path = entry.path().map_err(read)?.into_owned();
                let Some(relative) = inside(&path, artifact.strip)? else {
                    continue;
                };
                let to = dest.join(&relative);
                match entry.header().entry_type() {
                    tar::EntryType::Directory => {
                        expansion
                            .admit_folder(&relative)
                            .map_err(UnpackError::TooLarge)?;
                        create(&to)?;
                    }
                    tar::EntryType::Regular | tar::EntryType::Continuous => {
                        expansion
                            .admit_file(&relative, entry.size())
                            .map_err(UnpackError::TooLarge)?;
                        if let Some(parent) = to.parent() {
                            create(parent)?;
                        }
                        entry.unpack(&to).map_err(|source| UnpackError::Member {
                            member: relative,
                            source,
                        })?;
                    }
                    kind if kind.is_symlink() || kind.is_hard_link() => {
                        return Err(UnpackError::Link { member: path });
                    }
                    _ => {}
                }
            }
        }
    }
    let executable = dest.join(artifact.entry);
    if !executable.is_file() {
        return Err(UnpackError::NoEntry {
            entry: artifact.entry,
        });
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let permissions = |source| UnpackError::Permissions {
            path: executable.clone(),
            source,
        };
        let mode = fs::metadata(&executable)
            .map_err(permissions)?
            .permissions()
            .mode();
        fs::set_permissions(&executable, fs::Permissions::from_mode(mode | 0o755))
            .map_err(permissions)?;
    }
    Ok(())
}

fn inside(path: &Path, strip: &str) -> Result<Option<PathBuf>, UnpackError> {
    let Ok(relative) = path.strip_prefix(strip) else {
        return Ok(None);
    };
    if relative.as_os_str().is_empty() {
        return Ok(None);
    }
    if !relative
        .components()
        .all(|part| matches!(part, Component::Normal(_)))
    {
        return Err(UnpackError::Unsafe {
            member: path.to_owned(),
        });
    }
    Ok(Some(relative.to_path_buf()))
}

#[cfg(test)]
#[path = "../tests/install/unit.rs"]
mod tests;

#[cfg(test)]
#[path = "../tests/install/lifecycle.rs"]
mod lifecycle_tests;

#[cfg(test)]
#[path = "../tests/install/unpack.rs"]
mod unpack_tests;
