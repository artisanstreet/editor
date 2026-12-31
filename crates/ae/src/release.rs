use crate::bundle;
use crate::desktop::ARCHIVE;
use crate::ui::Progress;
use artisan_paths::App;
use artisan_paths::launcher::BUNDLE as MAC_APP;
use base64::Engine as _;
use desktop_service::broker::admission::RELEASE_KEY;
use release_signature::{ReleaseKey, SealError};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub(crate) const DEFAULT_FEED: &str =
    "https://github.com/artisanstreet/editor/releases/latest/download/release.json";
pub(crate) const MANIFEST: &str = "release.json";
pub(crate) const MANIFEST_SIGNATURE: &str = "release.json.sig";
pub(crate) const SIGNED_RELEASE: &str = "ARTISAN_SIGNED_RELEASE";
pub(crate) const RELEASES: &str = "https://github.com/artisanstreet/editor/releases/";

#[derive(Debug, Deserialize)]
pub(crate) struct Manifest {
    version: String,
    artifacts: Vec<Artifact>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Artifact {
    app: String,
    os: String,
    arch: String,
    file: String,
    sha256: String,
}

pub(crate) fn carrier(os: &str) -> App {
    if os == "windows" {
        App::Editor
    } else {
        App::Ae
    }
}

pub(crate) fn mac_app_program() -> PathBuf {
    artisan_paths::launcher::program(Path::new(MAC_APP))
}

#[derive(Clone, Debug)]
pub(crate) enum Source {
    Bundled,
    Url(String),
    Pinned(Pin),
    Dir(PathBuf),
}

#[derive(Clone, Debug)]
pub(crate) struct Pin {
    manifest: String,
    version: semver::Version,
}

impl Pin {
    fn tagged(version: semver::Version) -> Self {
        Self {
            manifest: pinned_manifest(&version),
            version,
        }
    }
}

fn tag(version: &semver::Version) -> String {
    let mut untagged = version.clone();
    untagged.build = semver::BuildMetadata::EMPTY;
    format!("v{untagged}")
}

fn pinned_manifest(version: &semver::Version) -> String {
    format!("{RELEASES}download/{}/{MANIFEST}", tag(version))
}

fn beside(manifest: &str, name: &str) -> String {
    match name {
        MANIFEST => manifest.to_owned(),
        _ => format!(
            "{}/{name}",
            manifest.rsplit_once('/').map_or(manifest, |(base, _)| base)
        ),
    }
}

fn pins(pin: &semver::Version, version: &str) -> bool {
    semver::Version::parse(version).is_ok_and(|version| {
        (pin.major, pin.minor, pin.patch, &pin.pre)
            == (version.major, version.minor, version.patch, &version.pre)
            && (pin.build.is_empty() || pin.build == version.build)
    })
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum SourceError {
    #[error("pass either --from or --version")]
    Both,
    #[error("resolve {value}")]
    Resolve {
        value: String,
        #[source]
        source: std::io::Error,
    },
    #[error("unusable version {version:?}")]
    Version {
        version: String,
        #[source]
        source: semver::Error,
    },
}

impl Source {
    pub(crate) fn new(
        from: Option<&str>,
        version: Option<&str>,
        bundled: bool,
    ) -> Result<Self, SourceError> {
        Ok(match (from, version) {
            (Some(_), Some(_)) => return Err(SourceError::Both),
            (Some(value), None)
                if value.starts_with("https://") || value.starts_with("http://") =>
            {
                Self::Url(value.to_owned())
            }
            (Some(value), None) => {
                Self::Dir(
                    std::path::absolute(value).map_err(|source| SourceError::Resolve {
                        value: value.to_owned(),
                        source,
                    })?,
                )
            }
            (None, Some(version)) => Self::Pinned(Pin::tagged(
                semver::Version::parse(version).map_err(|source| SourceError::Version {
                    version: version.to_owned(),
                    source,
                })?,
            )),
            (None, None) if bundled || bundle::FORGE.present() => Self::Bundled,
            (None, None) => Self::Url(DEFAULT_FEED.to_owned()),
        })
    }

    pub(crate) fn argument(&self) -> String {
        match self {
            Self::Bundled => "this installer".to_owned(),
            Self::Url(url) => url.clone(),
            Self::Pinned(pin) => pin.manifest.clone(),
            Self::Dir(dir) => dir.display().to_string(),
        }
    }

    pub(crate) fn update_feed(&self) -> Option<&str> {
        match self {
            Self::Url(url) if url.starts_with(RELEASES) => Some(DEFAULT_FEED),
            Self::Url(url) => Some(url),
            Self::Pinned(_) | Self::Bundled => Some(DEFAULT_FEED),
            Self::Dir(_) => None,
        }
    }

    fn file(&self, name: &str) -> String {
        match self {
            Self::Bundled => name.to_owned(),
            Self::Dir(dir) => dir.join(name).display().to_string(),
            Self::Url(manifest) => beside(manifest, name),
            Self::Pinned(pin) => beside(&pin.manifest, name),
        }
    }

    fn immutable(&self, version: &str) -> Result<Self, ResolveError> {
        match self {
            Self::Url(url) if url.starts_with(RELEASES) => Ok(Self::Pinned(Pin::tagged(
                semver::Version::parse(version).map_err(|source| ResolveError::Version {
                    version: version.to_owned(),
                    source,
                })?,
            ))),
            Self::Bundled | Self::Url(_) | Self::Pinned(_) | Self::Dir(_) => Ok(self.clone()),
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct CarriedEditor {
    pub program: PathBuf,
    pub notices: Option<PathBuf>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Carried {
    pub editor: Option<CarriedEditor>,
    pub linux_ae: Option<PathBuf>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Limits {
    pub connect: Duration,
    pub idle: Duration,
    pub metadata: Duration,
    pub metadata_bytes: u64,
    pub artifact: Duration,
    pub artifact_bytes: u64,
}

pub(crate) const LIMITS: Limits = Limits {
    connect: Duration::from_secs(15),
    idle: Duration::from_secs(30),
    metadata: Duration::from_secs(60),
    metadata_bytes: 1024 * 1024,
    artifact: Duration::from_mins(30),
    artifact_bytes: 1024 * 1024 * 1024,
};

#[derive(Debug, thiserror::Error)]
pub(crate) enum DownloadError {
    #[error("start the HTTP client")]
    Client(#[source] reqwest::Error),
    #[error("download {location}")]
    Request {
        location: String,
        #[source]
        source: reqwest::Error,
    },
    #[error("{location} is larger than the {} it may be", crate::ui::count(*limit, "byte", "bytes"))]
    TooLarge { location: String, limit: u64 },
    #[error("downloading {location} took longer than {after:?}")]
    TimedOut { location: String, after: Duration },
    #[error("save the download from {location} in {}", path.display())]
    Save {
        location: String,
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

pub(crate) fn http_client(limits: &Limits) -> Result<reqwest::Client, DownloadError> {
    reqwest::Client::builder()
        .user_agent(concat!("ae/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(limits.connect)
        .read_timeout(limits.idle)
        .build()
        .map_err(DownloadError::Client)
}

async fn download(
    http: &reqwest::Client,
    location: &str,
    limit: u64,
    deadline: Duration,
    mut sink: impl FnMut(&[u8]) -> Result<(), DownloadError>,
) -> Result<(), DownloadError> {
    let request = |source| DownloadError::Request {
        location: location.to_owned(),
        source,
    };
    let too_large = || DownloadError::TooLarge {
        location: location.to_owned(),
        limit,
    };
    let transfer = async {
        let mut response = http
            .get(location)
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(request)?;
        if response
            .content_length()
            .is_some_and(|length| length > limit)
        {
            return Err(too_large());
        }
        let mut received: u64 = 0;
        while let Some(chunk) = response.chunk().await.map_err(request)? {
            received = received.saturating_add(chunk.len() as u64);
            if received > limit {
                return Err(too_large());
            }
            sink(&chunk)?;
        }
        Ok(())
    };
    match tokio::time::timeout(deadline, transfer).await {
        Ok(result) => result,
        Err(_elapsed) => Err(DownloadError::TimedOut {
            location: location.to_owned(),
            after: deadline,
        }),
    }
}

pub(crate) async fn fetch_metadata(
    http: &reqwest::Client,
    location: &str,
    limits: &Limits,
) -> Result<Vec<u8>, DownloadError> {
    let mut bytes = Vec::new();
    download(
        http,
        location,
        limits.metadata_bytes,
        limits.metadata,
        |chunk| {
            bytes.extend_from_slice(chunk);
            Ok(())
        },
    )
    .await?;
    Ok(bytes)
}

pub(crate) async fn fetch_artifact(
    http: &reqwest::Client,
    location: &str,
    limits: &Limits,
    folder: &Path,
    progress: Option<&Progress>,
) -> Result<(tempfile::NamedTempFile, String), DownloadError> {
    use std::io::Write as _;
    let save = |source| DownloadError::Save {
        location: location.to_owned(),
        path: folder.to_owned(),
        source,
    };
    let mut file = tempfile::Builder::new()
        .prefix(".download-")
        .tempfile_in(folder)
        .map_err(save)?;
    let mut hasher = Sha256::new();
    download(
        http,
        location,
        limits.artifact_bytes,
        limits.artifact,
        |chunk| {
            file.write_all(chunk).map_err(save)?;
            hasher.update(chunk);
            if let Some(progress) = progress {
                progress.advance(chunk.len() as u64);
            }
            Ok(())
        },
    )
    .await?;
    Ok((file, hex::encode(hasher.finalize())))
}

#[derive(Debug)]
struct Signed {
    manifest: Vec<u8>,
    signature: Vec<u8>,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum SignedReleaseError {
    #[error("read {}", path.display())]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("write {}", path.display())]
    Write {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("read Artisan's release key")]
    Key(#[from] ReleaseKeyError),
    #[error("verify the release in {}", folder.display())]
    Signature {
        folder: PathBuf,
        #[source]
        source: SignatureError,
    },
}

impl Signed {
    fn read(folder: &Path, keys: &ReleaseKeys) -> Result<Self, SignedReleaseError> {
        let read = |name: &str| {
            let path = folder.join(name);
            std::fs::read(&path).map_err(|source| SignedReleaseError::Read { path, source })
        };
        let signed = Self {
            manifest: read(MANIFEST)?,
            signature: read(MANIFEST_SIGNATURE)?,
        };
        keys.verify(&signed.manifest, &signed.signature)
            .map_err(|source| SignedReleaseError::Signature {
                folder: folder.to_owned(),
                source,
            })?;
        Ok(signed)
    }

    fn write(&self, folder: &Path) -> Result<(), SignedReleaseError> {
        for (name, bytes) in [
            (MANIFEST, &self.manifest),
            (MANIFEST_SIGNATURE, &self.signature),
        ] {
            let path = folder.join(name);
            std::fs::write(&path, bytes)
                .map_err(|source| SignedReleaseError::Write { path, source })?;
        }
        Ok(())
    }
}

fn keep_signed_release(dest: &Path) -> Result<(), SignedReleaseError> {
    match std::env::var_os(SIGNED_RELEASE) {
        Some(folder) => Signed::read(Path::new(&folder), &release_keys()?)?.write(dest),
        None => Ok(()),
    }
}

pub(crate) struct Feed {
    manifest: Manifest,
    signed: Signed,
    source: Source,
    assets: Source,
    http: reqwest::Client,
    limits: Limits,
}

pub(crate) enum Release {
    Feed(Box<Feed>),
    Local { dir: PathBuf },
    Bundled(Carried),
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum ResolveError {
    #[error("read Artisan's release key")]
    Key(#[source] ReleaseKeyError),
    #[error("{} is neither a release nor a local build", dir.display())]
    NotARelease { dir: PathBuf },
    #[error(transparent)]
    Download(#[from] DownloadError),
    #[error(transparent)]
    Fetch(#[from] FetchError),
    #[error("read release.json from {from}")]
    Manifest {
        from: String,
        #[source]
        source: serde_json::Error,
    },
    #[error("unusable release version {version:?}")]
    UnusableVersion { version: String },
    #[error("unusable release version {version:?}")]
    Version {
        version: String,
        #[source]
        source: semver::Error,
    },
    #[error("verify the release from {from}")]
    Signature {
        from: String,
        #[source]
        source: SignatureError,
    },
    #[error("{from} holds release {found}, not the requested {pin}")]
    WrongPin {
        from: String,
        found: String,
        pin: semver::Version,
    },
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum FetchError {
    #[error("read {location}")]
    Read {
        location: String,
        #[source]
        source: std::io::Error,
    },
    #[error(transparent)]
    Download(#[from] DownloadError),
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum ReleaseKeyError {
    #[error("the release public key isn't hex")]
    Hex(#[source] hex::FromHexError),
    #[error("the release key is not 32 bytes but {length}")]
    Length { length: usize },
    #[error("the release key isn't an Ed25519 key")]
    Key(#[source] ed25519_dalek::SignatureError),
    #[error("read the ML-DSA-65 release key")]
    MlDsa(#[source] release_signature::ReleaseKeyError),
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum SignatureError {
    #[error("decode release.json.sig")]
    Decode(#[source] base64::DecodeError),
    #[error("read release.json.sig")]
    Read(#[source] ed25519_dalek::SignatureError),
    #[error("release.json is not signed by Artisan's release key")]
    Unsigned(#[source] ed25519_dalek::SignatureError),
    #[error("release.json fails its post-quantum signature check")]
    Unsealed(#[source] SealError),
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum FetchCarrierError {
    #[error("release {version} has no installer for {os} {arch}")]
    NoInstaller {
        version: String,
        os: String,
        arch: &'static str,
    },
    #[error("unusable file name {file:?}")]
    UnusableName { file: String },
    #[error("create {}", path.display())]
    CreateDir {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error(transparent)]
    Download(#[from] DownloadError),
    #[error("{file} is corrupt or was tampered with (SHA-256 {actual}, expected {expected})")]
    Corrupt {
        file: String,
        actual: String,
        expected: String,
    },
    #[error("write {}", path.display())]
    Persist {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error(transparent)]
    Runnable(#[from] MakeRunnableError),
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum FetchEditorError {
    #[error("release {version} has no Editor for {os} {arch}")]
    NoEditor {
        version: String,
        os: String,
        arch: &'static str,
    },
    #[error(transparent)]
    Fetch(#[from] FetchCarrierError),
    #[error(transparent)]
    Unpack(#[from] UnpackAppError),
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum UnpackAppError {
    #[error("open {}", archive.display())]
    Open {
        archive: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("read {}", archive.display())]
    Read {
        archive: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("{} holds no {}", archive.display(), program.display())]
    NoProgram { archive: PathBuf, program: PathBuf },
    #[error("unpack {} from {} to {}", program.display(), archive.display(), to.display())]
    Write {
        archive: PathBuf,
        program: PathBuf,
        to: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error(transparent)]
    Runnable(#[from] MakeRunnableError),
}

#[derive(Debug, thiserror::Error)]
#[error("make {} runnable", path.display())]
pub(crate) struct MakeRunnableError {
    path: PathBuf,
    #[source]
    source: std::io::Error,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum ReleaseVersionError {
    #[error("read {}", path.display())]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("unusable version in {}", path.display())]
    Unusable { path: PathBuf },
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum UnpackError {
    #[error("create {}", path.display())]
    CreateDir {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("there is no {}", path.display())]
    Missing { path: PathBuf },
    #[error("copy {} to {}", from.display(), to.display())]
    Copy {
        from: PathBuf,
        to: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error(transparent)]
    Runnable(#[from] MakeRunnableError),
    #[error("a release feed installs through its own installer")]
    Feed,
    #[error(transparent)]
    Signed(#[from] SignedReleaseError),
    #[error("find this ae")]
    CurrentExe(#[source] std::io::Error),
    #[error("write {}", path.display())]
    WriteForge {
        path: PathBuf,
        #[source]
        source: artisan_payload::WritePayloadError,
    },
    #[error("this installer carries no {} for {os}", app.display_name())]
    NotCarried { app: App, os: String },
}

pub(crate) async fn resolve(
    source: &Source,
    carried: Carried,
    limits: Limits,
) -> Result<Release, ResolveError> {
    resolve_signed(
        source,
        carried,
        &release_keys().map_err(ResolveError::Key)?,
        limits,
    )
    .await
}

async fn resolve_signed(
    source: &Source,
    carried: Carried,
    keys: &ReleaseKeys,
    limits: Limits,
) -> Result<Release, ResolveError> {
    match source {
        Source::Bundled => return Ok(Release::Bundled(carried)),
        Source::Dir(dir) if !dir.join(MANIFEST).is_file() => {
            if !dir.is_dir() {
                return Err(ResolveError::NotARelease { dir: dir.clone() });
            }
            return Ok(Release::Local { dir: dir.clone() });
        }
        Source::Dir(_) | Source::Url(_) | Source::Pinned(_) => {}
    }
    let http = http_client(&limits)?;
    let raw = fetch(&http, source, MANIFEST, &limits).await?;
    let manifest: Manifest =
        serde_json::from_slice(&raw).map_err(|error| ResolveError::Manifest {
            from: source.argument(),
            source: error,
        })?;
    if !usable_name(&manifest.version) {
        return Err(ResolveError::UnusableVersion {
            version: manifest.version,
        });
    }
    let assets = source.immutable(&manifest.version)?;
    let signature = fetch(&http, &assets, MANIFEST_SIGNATURE, &limits).await?;
    keys.verify(&raw, &signature)
        .map_err(|error| ResolveError::Signature {
            from: source.argument(),
            source: error,
        })?;
    if let Source::Pinned(pin) = source
        && !pins(&pin.version, &manifest.version)
    {
        return Err(ResolveError::WrongPin {
            from: source.argument(),
            found: manifest.version,
            pin: pin.version.clone(),
        });
    }
    Ok(Release::Feed(Box::new(Feed {
        manifest,
        signed: Signed {
            manifest: raw,
            signature,
        },
        source: source.clone(),
        assets,
        http,
        limits,
    })))
}

async fn fetch(
    http: &reqwest::Client,
    source: &Source,
    name: &str,
    limits: &Limits,
) -> Result<Vec<u8>, FetchError> {
    let location = source.file(name);
    match source {
        Source::Bundled => unreachable!("invariant: bundled releases do not fetch {name}"),
        Source::Dir(_) => std::fs::read(&location).map_err(|error| FetchError::Read {
            location,
            source: error,
        }),
        Source::Url(_) | Source::Pinned(_) => Ok(fetch_metadata(http, &location, limits).await?),
    }
}

fn release_keys() -> Result<ReleaseKeys, ReleaseKeyError> {
    let key_hex = if cfg!(debug_assertions) {
        std::env::var("ARTISAN_RELEASE_PUBLIC_KEY_HEX").unwrap_or_else(|_| RELEASE_KEY.to_owned())
    } else {
        RELEASE_KEY.to_owned()
    };
    let key: [u8; 32] = hex::decode(key_hex.trim())
        .map_err(ReleaseKeyError::Hex)?
        .try_into()
        .map_err(|key: Vec<u8>| ReleaseKeyError::Length { length: key.len() })?;
    Ok(ReleaseKeys {
        ed25519: ed25519_dalek::VerifyingKey::from_bytes(&key).map_err(ReleaseKeyError::Key)?,
        ml_dsa: ReleaseKey::trusted().map_err(ReleaseKeyError::MlDsa)?,
    })
}

#[derive(Debug)]
struct ReleaseKeys {
    ed25519: ed25519_dalek::VerifyingKey,
    ml_dsa: ReleaseKey,
}

impl ReleaseKeys {
    fn verify(&self, manifest: &[u8], signature: &[u8]) -> Result<(), SignatureError> {
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(signature.trim_ascii())
            .map_err(SignatureError::Decode)?;
        let signature =
            ed25519_dalek::Signature::from_slice(&bytes).map_err(SignatureError::Read)?;
        self.ed25519
            .verify_strict(manifest, &signature)
            .map_err(SignatureError::Unsigned)?;
        self.ml_dsa
            .verify(manifest)
            .map_err(SignatureError::Unsealed)
    }
}

impl Feed {
    pub(crate) fn write_signed(&self, folder: &Path) -> Result<(), SignedReleaseError> {
        self.signed.write(folder)
    }

    pub(crate) fn version(&self) -> &str {
        &self.manifest.version
    }

    pub(crate) fn install_origin(&self) -> Option<&str> {
        match &self.source {
            Source::Pinned(pin) => Some(&pin.manifest),
            Source::Url(_) | Source::Bundled | Source::Dir(_) => self.source.update_feed(),
        }
    }

    pub(crate) fn carries(&self, os: &str) -> bool {
        self.ships(carrier(os), os)
    }

    pub(crate) fn ships(&self, app: App, os: &str) -> bool {
        self.artifact(app, os).is_some()
    }

    pub(crate) fn ships_editor_apart(&self, os: &str) -> bool {
        carrier(os) != App::Editor && self.ships(App::Editor, os)
    }

    fn artifact(&self, app: App, os: &str) -> Option<&Artifact> {
        self.manifest.artifacts.iter().find(|artifact| {
            artifact.app == app.id() && artifact.os == os && artifact.arch == std::env::consts::ARCH
        })
    }

    pub(crate) async fn fetch_carrier(
        &self,
        os: &str,
        folder: &Path,
    ) -> Result<PathBuf, FetchCarrierError> {
        let artifact =
            self.artifact(carrier(os), os)
                .ok_or_else(|| FetchCarrierError::NoInstaller {
                    version: self.manifest.version.clone(),
                    os: os.to_owned(),
                    arch: std::env::consts::ARCH,
                })?;
        self.fetch(artifact, "Artisan", folder).await
    }

    pub(crate) async fn fetch_editor(
        &self,
        os: &str,
        folder: &Path,
    ) -> Result<PathBuf, FetchEditorError> {
        let artifact =
            self.artifact(App::Editor, os)
                .ok_or_else(|| FetchEditorError::NoEditor {
                    version: self.manifest.version.clone(),
                    os: os.to_owned(),
                    arch: std::env::consts::ARCH,
                })?;
        let fetched = self.fetch(artifact, "the Editor", folder).await?;
        if os == "macos" {
            Ok(unpack_mac_app(&fetched, folder)?)
        } else {
            Ok(fetched)
        }
    }

    async fn fetch(
        &self,
        artifact: &Artifact,
        what: &str,
        folder: &Path,
    ) -> Result<PathBuf, FetchCarrierError> {
        if !usable_name(&artifact.file) {
            return Err(FetchCarrierError::UnusableName {
                file: artifact.file.clone(),
            });
        }
        let label = format!("Downloading {what} {}", self.manifest.version);
        std::fs::create_dir_all(folder).map_err(|source| FetchCarrierError::CreateDir {
            path: folder.to_owned(),
            source,
        })?;
        let location = self.assets.file(&artifact.file);
        let progress = match &self.assets {
            Source::Url(_) | Source::Pinned(_) => match self.announced_length(&location).await {
                Some(length) => Progress::download(&label, length),
                None => Progress::spinner(&label),
            },
            Source::Dir(_) | Source::Bundled => Progress::spinner(&label),
        };
        let downloaded = match &self.assets {
            Source::Url(_) | Source::Pinned(_) => {
                fetch_artifact(&self.http, &location, &self.limits, folder, Some(&progress)).await
            }
            Source::Dir(_) | Source::Bundled => copy_artifact(&location, folder),
        };
        let (file, actual) = match downloaded {
            Ok(downloaded) => downloaded,
            Err(error) => {
                progress.fail(diagnostics::chain(&error));
                return Err(error.into());
            }
        };
        if !actual.eq_ignore_ascii_case(&artifact.sha256) {
            let error = FetchCarrierError::Corrupt {
                file: artifact.file.clone(),
                actual,
                expected: artifact.sha256.clone(),
            };
            progress.fail(&error);
            return Err(error);
        }
        let path = folder.join(&artifact.file);
        file.persist(&path)
            .map_err(|error| FetchCarrierError::Persist {
                path: path.clone(),
                source: error.error,
            })?;
        make_runnable(&path)?;
        progress.done(format!("Downloaded {what} {}", self.manifest.version));
        Ok(path)
    }

    async fn announced_length(&self, location: &str) -> Option<u64> {
        let head = self.http.head(location).send();
        match tokio::time::timeout(self.limits.metadata, head).await {
            Ok(Ok(response)) => response.content_length(),
            Ok(Err(error)) => {
                tracing::debug!(
                    location,
                    "asking for the download's size failed: {}",
                    diagnostics::chain(&error)
                );
                None
            }
            Err(_elapsed) => {
                tracing::debug!(location, "asking for the download's size timed out");
                None
            }
        }
    }
}

pub(crate) fn unpack_mac_app(archive: &Path, folder: &Path) -> Result<PathBuf, UnpackAppError> {
    let program = mac_app_program();
    let read = |source| UnpackAppError::Read {
        archive: archive.to_owned(),
        source,
    };
    let file = std::fs::File::open(archive).map_err(|source| UnpackAppError::Open {
        archive: archive.to_owned(),
        source,
    })?;
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(file));
    for entry in tar.entries().map_err(read)? {
        let mut entry = entry.map_err(read)?;
        if entry.header().entry_type().is_file() && entry.path().map_err(read)? == program {
            let to = folder.join(App::Editor.binary_name_on("macos"));
            let write = |source| UnpackAppError::Write {
                archive: archive.to_owned(),
                program: program.clone(),
                to: to.clone(),
                source,
            };
            let mut out = std::fs::File::create(&to).map_err(write)?;
            std::io::copy(&mut entry, &mut out).map_err(write)?;
            make_runnable(&to)?;
            return Ok(to);
        }
    }
    Err(UnpackAppError::NoProgram {
        archive: archive.to_owned(),
        program,
    })
}

fn copy_artifact(
    location: &str,
    folder: &Path,
) -> Result<(tempfile::NamedTempFile, String), DownloadError> {
    let save = |source| DownloadError::Save {
        location: location.to_owned(),
        path: folder.to_owned(),
        source,
    };
    let mut file = tempfile::Builder::new()
        .prefix(".download-")
        .tempfile_in(folder)
        .map_err(save)?;
    let mut source = std::fs::File::open(location).map_err(save)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0_u8; 64 * 1024];
    loop {
        use std::io::{Read as _, Write as _};
        let read = source.read(&mut buffer).map_err(save)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        file.write_all(&buffer[..read]).map_err(save)?;
    }
    Ok((file, hex::encode(hasher.finalize())))
}

#[cfg_attr(
    not(unix),
    expect(
        clippy::missing_const_for_fn,
        clippy::unnecessary_wraps,
        reason = "only Unix marks a file runnable"
    )
)]
fn make_runnable(
    #[cfg_attr(
        not(unix),
        expect(unused_variables, reason = "only Unix marks a file runnable")
    )]
    path: &Path,
) -> Result<(), MakeRunnableError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).map_err(
            |source| MakeRunnableError {
                path: path.to_owned(),
                source,
            },
        )?;
    }
    Ok(())
}

impl Release {
    pub(crate) fn version(&self, os: &str) -> Result<String, ReleaseVersionError> {
        match self {
            Self::Feed(feed) => Ok(feed.manifest.version.clone()),
            Self::Bundled(_) => Ok(env!("CARGO_PKG_VERSION").to_owned()),
            Self::Local { dir } => {
                let path = dir.join(os).join("VERSION");
                let version = match std::fs::read_to_string(&path) {
                    Ok(text) => text.trim().to_owned(),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                        "0.0.0-local".to_owned()
                    }
                    Err(source) => return Err(ReleaseVersionError::Read { path, source }),
                };
                if !usable_name(&version) {
                    return Err(ReleaseVersionError::Unusable { path });
                }
                Ok(version)
            }
        }
    }

    pub(crate) const fn is_local(&self) -> bool {
        matches!(self, Self::Local { .. })
    }

    pub(crate) fn has(&self, app: App, os: &str) -> bool {
        let here = os == std::env::consts::OS;
        let into_wsl = cfg!(windows) && os == "linux";
        match self {
            Self::Local { dir } => dir.join(os).join(app.binary_name_on(os)).is_file(),
            Self::Feed(feed) => match app {
                App::Editor => feed.ships(App::Editor, os),
                App::Ae | App::Forge => {
                    (here && feed.carries(os)) || (into_wsl && feed.carries("windows"))
                }
            },
            Self::Bundled(carried) => match app {
                App::Editor => here && carried.editor.is_some(),
                App::Ae => here || (into_wsl && carried.linux_ae.is_some()),
                App::Forge => {
                    (here && bundle::FORGE.present()) || (into_wsl && carried.linux_ae.is_some())
                }
            },
        }
    }

    pub(crate) fn unpack(&self, app: App, os: &str, dest: &Path) -> Result<(), UnpackError> {
        let binary = app.binary_name_on(os);
        let here = os == std::env::consts::OS;
        std::fs::create_dir_all(dest).map_err(|source| UnpackError::CreateDir {
            path: dest.to_owned(),
            source,
        })?;
        let target = dest.join(&binary);
        let copy = |from: &Path| -> Result<(), UnpackError> {
            if !from.is_file() {
                return Err(UnpackError::Missing {
                    path: from.to_owned(),
                });
            }
            std::fs::copy(from, &target).map_err(|source| UnpackError::Copy {
                from: from.to_owned(),
                to: target.clone(),
                source,
            })?;
            Ok(make_runnable(&target)?)
        };
        let not_carried = || UnpackError::NotCarried {
            app,
            os: os.to_owned(),
        };
        match self {
            Self::Feed(_) => Err(UnpackError::Feed),
            Self::Local { dir } => {
                let from = dir.join(os);
                copy(&from.join(&binary))?;
                let desktop = from.join(ARCHIVE);
                if app == App::Forge && desktop.is_file() {
                    let to = dest.join(ARCHIVE);
                    std::fs::copy(&desktop, &to).map_err(|source| UnpackError::Copy {
                        from: desktop,
                        to,
                        source,
                    })?;
                }
                Ok(())
            }
            Self::Bundled(carried) => match (app, here) {
                (App::Ae, true) => copy(&std::env::current_exe().map_err(UnpackError::CurrentExe)?),
                (App::Ae, false) => copy(carried.linux_ae.as_deref().ok_or_else(not_carried)?),
                (App::Forge, true) => {
                    bundle::FORGE.write_program(&target).map_err(|source| {
                        UnpackError::WriteForge {
                            path: target.clone(),
                            source,
                        }
                    })?;
                    if bundle::DESKTOP.present() {
                        let path = dest.join(ARCHIVE);
                        bundle::DESKTOP
                            .write(&path)
                            .map_err(|source| UnpackError::WriteForge { path, source })?;
                    }
                    Ok(keep_signed_release(dest)?)
                }
                (App::Editor, true) => {
                    let editor = carried.editor.as_ref().ok_or_else(not_carried)?;
                    copy(&editor.program)?;
                    if let Some(notices) = &editor.notices {
                        let to = dest.join("NOTICES.txt");
                        std::fs::copy(notices, &to).map_err(|source| UnpackError::Copy {
                            from: notices.clone(),
                            to,
                            source,
                        })?;
                    }
                    Ok(())
                }
                (App::Forge | App::Editor, false) => Err(not_carried()),
            },
        }
    }
}

pub(crate) fn usable_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b".-_+".contains(&byte))
}

pub(crate) fn newer(candidate: &str, installed: &str) -> bool {
    match (
        semver::Version::parse(candidate),
        semver::Version::parse(installed),
    ) {
        (Ok(candidate), Ok(installed)) => candidate.cmp_precedence(&installed).is_gt(),
        _ => candidate != installed,
    }
}

#[cfg(test)]
#[path = "../tests/release/feed.rs"]
mod tests;
