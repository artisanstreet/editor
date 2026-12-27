use sha2::Digest as _;
use std::path::{Component, Path, PathBuf};

use crate::core::now_sec;

const CONFIG_BUNDLES_LATEST_PATH: &str = "/v1/config/bundles/latest";
const CONFIG_STATE_PATH: &str = "/v1/config/state";
const MANIFEST_FORMAT: &str = "ast-editor-config/1";

fn config_manifest_path(version: u64) -> String {
    format!("/v1/config/bundles/{version}/manifest")
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ConfigState {
    pub bundle_id: String,
    pub version: u64,
    pub content_hash: String,
    pub etag: String,
    #[serde(default)]
    pub mcp_servers: Vec<String>,
    #[serde(default)]
    pub report: AppliedReport,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum AppliedReport {
    #[default]
    Delivered,
    Pending {
        changed: Vec<String>,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct SyncFile {
    applied: Option<ConfigState>,
    claimed_mcp_servers: Vec<String>,
}

#[derive(serde::Deserialize)]
#[serde(untagged)]
enum StoredSync {
    Current(SyncFile),
    Legacy(ConfigState),
}

impl From<StoredSync> for SyncFile {
    fn from(stored: StoredSync) -> Self {
        match stored {
            StoredSync::Current(file) => file,
            StoredSync::Legacy(state) => {
                let claimed_mcp_servers = state.mcp_servers.clone();
                Self {
                    applied: Some(state),
                    claimed_mcp_servers,
                }
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConfigOutcome {
    Current(ConfigState),
    Updated {
        state: ConfigState,
        kept_local: Vec<LocalMcpServerKept>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalMcpServerKept {
    pub name: String,
}

fn sync_state_path(data_dir: &Path) -> PathBuf {
    data_dir.join("ast_sync.json")
}

#[derive(Debug, thiserror::Error)]
pub enum SyncStateError {
    #[error("read {}", path.display())]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("parse {}", path.display())]
    Parse {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error("read the config sync record")]
    Load(#[source] forge_store::ReadSettingError),
    #[error("decode the config sync record")]
    Decode(#[source] serde_json::Error),
    #[error("encode the config sync record")]
    Encode(#[source] serde_json::Error),
    #[error("save the config sync record")]
    Save(#[source] forge_store::SetSettingError),
    #[error("the worker that reads and writes {} stopped", path.display())]
    Worker {
        path: PathBuf,
        #[source]
        source: tokio::task::JoinError,
    },
}

fn read_state(data_dir: &Path) -> Result<SyncFile, SyncStateError> {
    let path = sync_state_path(data_dir);
    match std::fs::read(&path) {
        Ok(bytes) => serde_json::from_slice::<StoredSync>(&bytes)
            .map(SyncFile::from)
            .map_err(|source| SyncStateError::Parse { path, source }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(SyncFile::default()),
        Err(source) => Err(SyncStateError::Read { path, source }),
    }
}

async fn load_state(
    store: &forge_store::Store,
    data_dir: &Path,
) -> Result<SyncFile, SyncStateError> {
    if let Some(record) = store
        .setting(forge_store::CONFIG_SYNC_KEY)
        .await
        .map_err(SyncStateError::Load)?
    {
        return serde_json::from_value(record).map_err(SyncStateError::Decode);
    }
    let dir = data_dir.to_path_buf();
    tokio::task::spawn_blocking(move || read_state(&dir))
        .await
        .map_err(|source| SyncStateError::Worker {
            path: sync_state_path(data_dir),
            source,
        })?
}

async fn save_state(store: &forge_store::Store, file: &SyncFile) -> Result<(), SyncStateError> {
    let record = serde_json::to_value(file).map_err(SyncStateError::Encode)?;
    store
        .set_setting(forge_store::CONFIG_SYNC_KEY.to_owned(), record)
        .await
        .map(drop)
        .map_err(SyncStateError::Save)
}

#[derive(Debug, thiserror::Error)]
pub enum SyncConfigError {
    #[error(transparent)]
    State(#[from] SyncStateError),
    #[error("sign the request for {step}")]
    Proof {
        step: &'static str,
        #[source]
        source: crate::core::ProofHeadersError,
    },
    #[error("reach Core to {step}")]
    Reach {
        step: &'static str,
        #[source]
        source: reqwest::Error,
    },
    #[error("Core refused to {step}")]
    Refused {
        step: &'static str,
        #[source]
        source: reqwest::Error,
    },
    #[error("read Core's answer to {step}")]
    Read {
        step: &'static str,
        #[source]
        source: reqwest::Error,
    },
    #[error("decode the latest config bundle from Core")]
    Latest(#[source] serde_json::Error),
    #[error("the bundle's manifest is larger than {limit} bytes")]
    ManifestTooLarge { limit: usize },
    #[error("Core answered 304 but this Forge has applied no bundle")]
    NotModifiedWithoutBundle,
    #[error("Core has no config bundle yet")]
    NoBundle,
    #[error("apply config bundle {bundle} version {version}")]
    Apply {
        bundle: String,
        version: u64,
        #[source]
        source: Box<ApplyManifestError>,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum ReportError {
    #[error("encode the {status} report of bundle {bundle}")]
    Encode {
        bundle: String,
        status: &'static str,
        #[source]
        source: serde_json::Error,
    },
    #[error("sign the {status} report of bundle {bundle}")]
    Proof {
        bundle: String,
        status: &'static str,
        #[source]
        source: crate::core::ProofHeadersError,
    },
    #[error("reach Core with the {status} report of bundle {bundle}")]
    Reach {
        bundle: String,
        status: &'static str,
        #[source]
        source: reqwest::Error,
    },
    #[error("Core refused the {status} report of bundle {bundle}")]
    Refused {
        bundle: String,
        status: &'static str,
        #[source]
        source: reqwest::Error,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum ApplyManifestError {
    #[error("the manifest does not match the bundle hash {expected}")]
    Hash { expected: String },
    #[error("read the manifest")]
    Parse(#[source] serde_json::Error),
    #[error("unknown manifest format {format}")]
    Format { format: String },
    #[error("the bundle carries {files} skill files; the limit is {limit}")]
    TooManyFiles { files: usize, limit: usize },
    #[error("the bundle's skill files decode to about {bytes} bytes; the limit is {limit}")]
    TooManyBytes { bytes: usize, limit: usize },
    #[error("install skill {skill} from the bundle")]
    InstallSkill {
        skill: String,
        #[source]
        source: Box<InstallBundleError>,
    },
    #[error("read the skill catalog")]
    Catalog(#[source] Box<forge_runs::SkillCatalogError>),
    #[error("skill {skill} is not installed and the bundle carries none")]
    SkillMissing { skill: String },
    #[error("place the bundle's skills")]
    PlaceSkills(#[source] Box<forge_runs::PlaceSkillsError>),
    #[error("read the global prompt and its version")]
    ReadPrompt(#[source] forge_store::ReadPromptError),
    #[error("the global prompt changed while syncing (now version {latest})")]
    PromptChanged { latest: u64 },
    #[error("encode the config sync record")]
    Record(#[source] serde_json::Error),
    #[error("save the bundle's skills, global prompt and MCP servers together")]
    Commit(#[source] forge_store::ApplyConfigBundleError),
    #[error("{failed}; the bundle's skills placed before it couldn't be taken back")]
    Stranded {
        failed: String,
        #[source]
        source: Box<forge_runs::UndoSkillsError>,
    },
    #[error(transparent)]
    Mcp(#[from] ApplyMcpError),
}

#[derive(Debug, thiserror::Error)]
pub enum InstallBundleError {
    #[error("stage a skill bundle")]
    Stage(#[source] std::io::Error),
    #[error("the worker staging a skill bundle stopped")]
    Worker(#[source] tokio::task::JoinError),
    #[error("the bundle has an unsafe path {path}")]
    UnsafePath { path: String },
    #[error("decode {path}")]
    Decode {
        path: String,
        #[source]
        source: base64::DecodeError,
    },
    #[error("create the folder of {path}")]
    Folder {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("write {path}")]
    Write {
        path: String,
        #[source]
        source: std::io::Error,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum ApplyMcpError {
    #[error("the bundle has an MCP server without a name")]
    Unnamed,
    #[error("MCP server {server} in the bundle has neither a command nor a URL")]
    TargetMissing { server: String },
    #[error("the bundle lists MCP server {server} more than once")]
    Duplicate { server: String },
    #[error("read the MCP servers")]
    Read(#[source] forge_store::ReadSettingError),
    #[error("decode the MCP servers")]
    Decode(#[source] serde_json::Error),
}

#[derive(Debug, thiserror::Error)]
pub enum MachineIdentityError {
    #[error("read {}", path.display())]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("read the machine account in {}", path.display())]
    Decode {
        path: PathBuf,
        #[source]
        source: artisan_account::MachineFileError,
    },
}

#[derive(serde::Deserialize)]
struct BundleInfo {
    id: String,
    version: u64,
    content_hash: String,
}

#[derive(serde::Deserialize)]
struct BundleLatest<'a> {
    #[serde(default)]
    bundle: Option<BundleInfo>,
    #[serde(borrow)]
    manifest: Option<&'a serde_json::value::RawValue>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct EditorManifest {
    format: String,
    #[serde(default)]
    mcp_servers: Vec<ManifestMcpServer>,
    #[serde(default)]
    skills: Vec<ManifestSkill>,
    #[serde(default)]
    global_prompt: Option<String>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ManifestMcpServer {
    name: String,
    #[serde(default)]
    command: Option<String>,
    #[serde(default)]
    args: Option<Vec<String>>,
    #[serde(default)]
    url: Option<String>,
}

#[derive(serde::Deserialize)]
struct ManifestSkill {
    name: String,
    #[serde(default)]
    bundle: Option<SkillBundle>,
}

#[derive(serde::Deserialize)]
struct SkillBundle {
    files: Vec<SkillBundleFile>,
}

#[derive(serde::Deserialize)]
struct SkillBundleFile {
    path: String,
    content_base64: String,
}

struct Core<'a> {
    http: &'a reqwest::Client,
    base: &'a str,
    machine_id: &'a str,
    secret: &'a [u8; 32],
}

impl Core<'_> {
    async fn get(
        &self,
        step: &'static str,
        path: &str,
        etag: Option<&str>,
    ) -> Result<reqwest::Response, SyncConfigError> {
        let headers = crate::core::CoreClient::proof_headers(
            self.machine_id,
            self.secret,
            "GET",
            path,
            b"",
            now_sec(),
        )
        .map_err(|source| SyncConfigError::Proof { step, source })?;
        let mut request = self
            .http
            .get(format!("{}{path}", self.base))
            .headers(headers);
        if let Some(etag) = etag {
            request = request.header(reqwest::header::IF_NONE_MATCH, etag);
        }
        request
            .send()
            .await
            .map_err(|source| SyncConfigError::Reach { step, source })?
            .error_for_status()
            .map_err(|source| SyncConfigError::Refused { step, source })
    }

    async fn report(
        &self,
        bundle_id: &str,
        status: &'static str,
        detail: &str,
    ) -> Result<(), ReportError> {
        let bundle = || bundle_id.to_owned();
        let body = serde_json::to_vec(&serde_json::json!({
            "bundleId": bundle_id,
            "status": status,
            "detail": detail,
        }))
        .map_err(|source| ReportError::Encode {
            bundle: bundle(),
            status,
            source,
        })?;
        let headers = crate::core::CoreClient::proof_headers(
            self.machine_id,
            self.secret,
            "POST",
            CONFIG_STATE_PATH,
            &body,
            now_sec(),
        )
        .map_err(|source| ReportError::Proof {
            bundle: bundle(),
            status,
            source,
        })?;
        self.http
            .post(format!("{}{CONFIG_STATE_PATH}", self.base))
            .headers(headers)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(body)
            .send()
            .await
            .map_err(|source| ReportError::Reach {
                bundle: bundle(),
                status,
                source,
            })?
            .error_for_status()
            .map_err(|source| ReportError::Refused {
                bundle: bundle(),
                status,
                source,
            })?;
        Ok(())
    }
}

pub async fn sync_config(
    http: &reqwest::Client,
    core_base_url: &str,
    machine_id: &str,
    secret: &[u8; 32],
    hub: &forge_runs::Hub,
    data_dir: &Path,
) -> Result<ConfigOutcome, SyncConfigError> {
    let core = Core {
        http,
        base: core_base_url,
        machine_id,
        secret,
    };
    let file = load_state(hub.store(), data_dir).await?;
    let latest_step = "fetch the latest config bundle";
    let previous = file
        .applied
        .as_ref()
        .map(|state| state.etag.as_str())
        .filter(|etag| !etag.is_empty());
    let response = core
        .get(latest_step, CONFIG_BUNDLES_LATEST_PATH, previous)
        .await?;
    if response.status() == reqwest::StatusCode::NOT_MODIFIED {
        return current(
            &core,
            hub.store(),
            file,
            SyncConfigError::NotModifiedWithoutBundle,
        )
        .await;
    }
    let etag = response
        .headers()
        .get(reqwest::header::ETAG)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    let body = response
        .bytes()
        .await
        .map_err(|source| SyncConfigError::Read {
            step: latest_step,
            source,
        })?;
    let latest: BundleLatest<'_> =
        serde_json::from_slice(&body).map_err(SyncConfigError::Latest)?;
    let Some(bundle) = latest.bundle else {
        return current(&core, hub.store(), file, SyncConfigError::NoBundle).await;
    };
    if file.applied.as_ref().is_some_and(|state| {
        (&state.bundle_id, &state.content_hash) == (&bundle.id, &bundle.content_hash)
    }) {
        return current(&core, hub.store(), file, SyncConfigError::NoBundle).await;
    }
    let copy = match verified_copy(latest.manifest, &bundle.content_hash) {
        Ok(copy) => copy,
        Err(error) => {
            tracing::debug!(
                bundle = %bundle.id,
                version = bundle.version,
                kind = ?error.classify(),
                "cannot decode inline config, downloading the manifest"
            );
            None
        }
    };
    drop(body);
    let manifest = fetch_manifest(&core, &bundle, copy).await?;
    let stamp = Stamp {
        bundle_id: bundle.id.clone(),
        version: bundle.version,
        content_hash: bundle.content_hash.clone(),
        etag,
    };
    let applied = apply_manifest(hub, manifest, stamp, &file).await;
    let Committed { file, kept_local } = match applied {
        Ok(applied) => applied,
        Err(source) => {
            if let Err(report) = core
                .report(&bundle.id, "failed", &diagnostics::chain(&source))
                .await
            {
                tracing::debug!(
                    error = diagnostics::chain(&report),
                    "report a failed config bundle"
                );
            }
            return Err(SyncConfigError::Apply {
                bundle: bundle.id,
                version: bundle.version,
                source: Box::new(source),
            });
        }
    };
    let state = deliver_report(&core, hub.store(), file).await?;
    Ok(ConfigOutcome::Updated { state, kept_local })
}

async fn current(
    core: &Core<'_>,
    store: &forge_store::Store,
    file: SyncFile,
    unapplied: SyncConfigError,
) -> Result<ConfigOutcome, SyncConfigError> {
    if file.applied.is_none() {
        return Err(unapplied);
    }
    Ok(ConfigOutcome::Current(
        deliver_report(core, store, file).await?,
    ))
}

async fn deliver_report(
    core: &Core<'_>,
    store: &forge_store::Store,
    mut file: SyncFile,
) -> Result<ConfigState, SyncStateError> {
    if let Some(state) = &mut file.applied
        && let AppliedReport::Pending { changed } = &state.report
    {
        match core
            .report(&state.bundle_id, "applied", &changed.join(","))
            .await
        {
            Ok(()) => {
                state.report = AppliedReport::Delivered;
                save_state(store, &file).await?;
            }
            Err(error) => {
                tracing::warn!(
                    bundle = %state.bundle_id,
                    version = state.version,
                    error = diagnostics::chain(&error),
                    "applied a config bundle but could not tell Core; telling it on the next sync"
                );
            }
        }
    }
    Ok(file
        .applied
        .expect("invariant: only an applied bundle has a report to deliver"))
}

const MAX_MANIFEST_BYTES: usize = 64 * 1024 * 1024;
const MAX_BUNDLE_FILES: usize = 4096;
const MAX_BUNDLE_BYTES: usize = 64 * 1024 * 1024;

fn admit_bundles(manifest: &EditorManifest) -> Result<(), ApplyManifestError> {
    let bundles = manifest
        .skills
        .iter()
        .filter_map(|skill| skill.bundle.as_ref());
    let files = bundles
        .clone()
        .map(|bundle| bundle.files.len())
        .sum::<usize>();
    if files > MAX_BUNDLE_FILES {
        return Err(ApplyManifestError::TooManyFiles {
            files,
            limit: MAX_BUNDLE_FILES,
        });
    }
    let bytes = bundles
        .flat_map(|bundle| &bundle.files)
        .map(|file| file.content_base64.len() / 4 * 3 + 3)
        .sum::<usize>();
    if bytes > MAX_BUNDLE_BYTES {
        return Err(ApplyManifestError::TooManyBytes {
            bytes,
            limit: MAX_BUNDLE_BYTES,
        });
    }
    Ok(())
}

enum Manifest {
    Revalidated(EditorManifest),
    Downloaded(Vec<u8>),
}

fn verified_copy(
    raw: Option<&serde_json::value::RawValue>,
    content_hash: &str,
) -> Result<Option<EditorManifest>, serde_json::Error> {
    let Some(raw) = raw.filter(|raw| raw.get().len() <= MAX_MANIFEST_BYTES) else {
        return Ok(None);
    };
    let mut value: serde_json::Value = serde_json::from_str(raw.get())?;
    value.sort_all_objects();
    let (hash, len) = crate::json::measure(&value);
    if len > MAX_MANIFEST_BYTES || hash != content_hash {
        return Ok(None);
    }
    serde_json::from_value(value).map(Some)
}

async fn fetch_manifest(
    core: &Core<'_>,
    bundle: &BundleInfo,
    copy: Option<EditorManifest>,
) -> Result<Manifest, SyncConfigError> {
    let manifest_step = "fetch the bundle's manifest";
    let etag = copy
        .as_ref()
        .map(|_| format!("\"{}\"", bundle.content_hash));
    let mut response = core
        .get(
            manifest_step,
            &config_manifest_path(bundle.version),
            etag.as_deref(),
        )
        .await?;
    if response.status() == reqwest::StatusCode::NOT_MODIFIED
        && let Some(manifest) = copy
    {
        return Ok(Manifest::Revalidated(manifest));
    }
    drop(copy);
    let too_large = SyncConfigError::ManifestTooLarge {
        limit: MAX_MANIFEST_BYTES,
    };
    let expected = response
        .content_length()
        .unwrap_or(MAX_MANIFEST_BYTES as u64);
    if expected > MAX_MANIFEST_BYTES as u64 {
        return Err(too_large);
    }
    let expected = usize::try_from(expected)
        .expect("invariant: a manifest length within the byte limit fits in usize");
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|source| SyncConfigError::Read {
            step: manifest_step,
            source,
        })?
    {
        let size = bytes.len() + chunk.len();
        if size > MAX_MANIFEST_BYTES {
            return Err(too_large);
        }
        if size > bytes.capacity() && size <= expected && bytes.capacity() > expected / 2 {
            bytes.reserve_exact(expected - bytes.len());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(Manifest::Downloaded(bytes))
}

async fn apply_manifest(
    hub: &forge_runs::Hub,
    manifest: Manifest,
    stamp: Stamp,
    file: &SyncFile,
) -> Result<Committed, ApplyManifestError> {
    let manifest = match manifest {
        Manifest::Revalidated(verified) => verified,
        Manifest::Downloaded(bytes) => {
            if hex::encode(sha2::Sha256::digest(&bytes)) != stamp.content_hash {
                return Err(ApplyManifestError::Hash {
                    expected: stamp.content_hash,
                });
            }
            serde_json::from_slice(&bytes).map_err(ApplyManifestError::Parse)?
        }
    };
    if manifest.format != MANIFEST_FORMAT {
        return Err(ApplyManifestError::Format {
            format: manifest.format,
        });
    }
    apply(hub, manifest, stamp, file).await
}

struct Stamp {
    bundle_id: String,
    version: u64,
    content_hash: String,
    etag: String,
}

async fn apply(
    hub: &forge_runs::Hub,
    mut manifest: EditorManifest,
    stamp: Stamp,
    file: &SyncFile,
) -> Result<Committed, ApplyManifestError> {
    let destinations = mcp_destinations(std::mem::take(&mut manifest.mcp_servers))?;
    admit_bundles(&manifest)?;
    let mut staged = Vec::new();
    let applied = apply_staged(hub, &mut manifest, destinations, stamp, file, &mut staged).await;
    if !staged.is_empty() {
        drop(tokio::task::spawn_blocking(move || drop(staged)));
    }
    applied
}

struct Committed {
    file: SyncFile,
    kept_local: Vec<LocalMcpServerKept>,
}

async fn apply_staged(
    hub: &forge_runs::Hub,
    manifest: &mut EditorManifest,
    destinations: Vec<artisan_api::McpServer>,
    stamp: Stamp,
    file: &SyncFile,
    staged: &mut Vec<(String, tempfile::TempDir)>,
) -> Result<Committed, ApplyManifestError> {
    for skill in &mut manifest.skills {
        if let Some(bundle) = &mut skill.bundle {
            let dir =
                stage_bundle(bundle)
                    .await
                    .map_err(|source| ApplyManifestError::InstallSkill {
                        skill: skill.name.clone(),
                        source: Box::new(source),
                    })?;
            staged.push((skill.name.clone(), dir));
        }
    }
    if !manifest.skills.is_empty() {
        let catalog = skill_catalog(hub).await?;
        if let Some(missing) = manifest
            .skills
            .iter()
            .filter(|skill| skill.bundle.is_none())
            .find(|skill| catalog_entry(&catalog, &skill.name).is_none())
        {
            return Err(ApplyManifestError::SkillMissing {
                skill: missing.name.clone(),
            });
        }
    }
    let prompt = plan_prompt(hub.store(), manifest.global_prompt.as_deref()).await?;
    let mcp = plan_mcp(hub.store(), destinations, &file.claimed_mcp_servers).await?;
    let placed = hub
        .extensions()
        .place_skills(
            staged
                .iter()
                .map(|(_, dir)| dir.path().to_path_buf())
                .collect(),
        )
        .await
        .map_err(|source| ApplyManifestError::PlaceSkills(Box::new(source)))?;
    let committed = commit(hub, manifest, &placed, prompt, mcp, stamp, staged).await;
    let (committed, prompt_changed) = match committed {
        Ok(committed) => committed,
        Err(failed) => {
            return Err(match placed.undo().await {
                Ok(()) => failed,
                Err(source) => ApplyManifestError::Stranded {
                    failed: diagnostics::chain(&failed),
                    source: Box::new(source),
                },
            });
        }
    };
    if manifest.skills.is_empty() {
        drop(placed);
    } else if let Err(error) = placed.keep().await {
        tracing::warn!(
            error = diagnostics::chain(&error),
            "applied the config bundle's skills but couldn't put them into the engines yet; the next launch does"
        );
    }
    if prompt_changed && let Err(error) = hub.extensions().reconcile_global_prompt().await {
        tracing::warn!(
            error = diagnostics::chain(&error),
            "applied the config bundle's global prompt but couldn't put it into the engines yet; the next launch does"
        );
    }
    hub.mcp().check_auth().await;
    Ok(committed)
}

async fn skill_catalog(
    hub: &forge_runs::Hub,
) -> Result<Vec<artisan_api::CatalogSkill>, ApplyManifestError> {
    hub.extensions()
        .skill_catalog()
        .await
        .map_err(|error| ApplyManifestError::Catalog(Box::new(error)))
}

async fn plan_prompt(
    store: &forge_store::Store,
    text: Option<&str>,
) -> Result<Option<forge_store::PromptEdit>, ApplyManifestError> {
    let Some(text) = text else {
        return Ok(None);
    };
    let current = store
        .prompt_snapshot()
        .await
        .map_err(ApplyManifestError::ReadPrompt)?;
    if current.text.as_deref() == Some(text) {
        return Ok(None);
    }
    Ok(Some(forge_store::PromptEdit {
        base: current.version,
        text: text.to_owned(),
    }))
}

async fn commit(
    hub: &forge_runs::Hub,
    manifest: &EditorManifest,
    placed: &forge_runs::PlacedSkills,
    prompt: Option<forge_store::PromptEdit>,
    mcp: McpPlan,
    stamp: Stamp,
    staged: &[(String, tempfile::TempDir)],
) -> Result<(Committed, bool), ApplyManifestError> {
    let mut changed: Vec<String> = staged
        .iter()
        .map(|(skill, _)| format!("skill:{skill}"))
        .collect();
    let mut enable_skills: Vec<String> =
        placed.names().map(|name| format!("local.{name}")).collect();
    if !manifest.skills.is_empty() {
        let catalog = skill_catalog(hub).await?;
        for skill in &manifest.skills {
            let Some(entry) = catalog_entry(&catalog, &skill.name) else {
                return Err(ApplyManifestError::SkillMissing {
                    skill: skill.name.clone(),
                });
            };
            if !entry.enabled && !enable_skills.contains(&entry.id) {
                changed.push(format!("skill:{}", entry.id));
                enable_skills.push(entry.id.clone());
            }
        }
    }
    let prompt_changed = prompt.is_some();
    if prompt_changed {
        changed.push("globalPrompt".to_owned());
    }
    let McpPlan {
        mutations,
        changed: mcp_changed,
        placed: mcp_servers,
        kept_local,
    } = mcp;
    changed.extend(mcp_changed);
    let file = SyncFile {
        applied: Some(ConfigState {
            bundle_id: stamp.bundle_id,
            version: stamp.version,
            content_hash: stamp.content_hash,
            etag: stamp.etag,
            mcp_servers: mcp_servers.clone(),
            report: AppliedReport::Pending { changed },
        }),
        claimed_mcp_servers: mcp_servers,
    };
    let record = serde_json::to_value(&file).map_err(ApplyManifestError::Record)?;
    let commit = hub
        .store()
        .apply_config_bundle(forge_store::ConfigBundle {
            enable_skills,
            prompt,
            mcp: mutations,
            record,
        })
        .await
        .map_err(ApplyManifestError::Commit)?;
    match commit {
        forge_store::BundleCommit::Applied { forgotten } => {
            hub.mcp().forget_flows(forgotten).await;
            Ok((Committed { file, kept_local }, prompt_changed))
        }
        forge_store::BundleCommit::PromptChanged { latest } => {
            Err(ApplyManifestError::PromptChanged { latest })
        }
    }
}

fn catalog_entry<'a>(
    catalog: &'a [artisan_api::CatalogSkill],
    name: &str,
) -> Option<&'a artisan_api::CatalogSkill> {
    let suffix = format!(".{name}");
    catalog
        .iter()
        .find(|entry| entry.id == name || entry.name == name || entry.id.ends_with(&suffix))
}

async fn stage_bundle(bundle: &mut SkillBundle) -> Result<tempfile::TempDir, InstallBundleError> {
    let entries = std::mem::take(&mut bundle.files);
    tokio::task::spawn_blocking(move || write_bundle(entries))
        .await
        .map_err(InstallBundleError::Worker)?
}

fn write_bundle(entries: Vec<SkillBundleFile>) -> Result<tempfile::TempDir, InstallBundleError> {
    use base64::Engine as _;
    let mut files = Vec::with_capacity(entries.len());
    for file in entries {
        let relative = Path::new(&file.path);
        if !relative
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
        {
            return Err(InstallBundleError::UnsafePath { path: file.path });
        }
        let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(&file.content_base64)
            .map_err(|source| InstallBundleError::Decode {
                path: file.path.clone(),
                source,
            })?;
        files.push((file.path, bytes));
    }
    let dir = tempfile::tempdir().map_err(InstallBundleError::Stage)?;
    for (relative, bytes) in files {
        let path = dir.path().join(&relative);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|source| InstallBundleError::Folder {
                path: relative.clone(),
                source,
            })?;
        }
        std::fs::write(&path, bytes).map_err(|source| InstallBundleError::Write {
            path: relative,
            source,
        })?;
    }
    Ok(dir)
}

fn mcp_destinations(
    servers: Vec<ManifestMcpServer>,
) -> Result<Vec<artisan_api::McpServer>, ApplyMcpError> {
    let mut destinations: Vec<artisan_api::McpServer> = Vec::with_capacity(servers.len());
    for entry in servers {
        if entry.name.trim().is_empty() {
            return Err(ApplyMcpError::Unnamed);
        }
        let destination = artisan_api::McpServer {
            name: entry.name,
            command: entry.command.unwrap_or_default(),
            args: entry.args.unwrap_or_default(),
            url: entry.url,
            ..artisan_api::McpServer::default()
        };
        if destination.command.trim().is_empty()
            && destination
                .url
                .as_ref()
                .is_none_or(|url| url.trim().is_empty())
        {
            return Err(ApplyMcpError::TargetMissing {
                server: destination.name,
            });
        }
        if destinations
            .iter()
            .any(|placed| placed.name == destination.name)
        {
            return Err(ApplyMcpError::Duplicate {
                server: destination.name,
            });
        }
        destinations.push(destination);
    }
    Ok(destinations)
}

#[derive(Default)]
struct McpPlan {
    mutations: Vec<artisan_api::McpMutation>,
    changed: Vec<String>,
    placed: Vec<String>,
    kept_local: Vec<LocalMcpServerKept>,
}

async fn plan_mcp(
    store: &forge_store::Store,
    destinations: Vec<artisan_api::McpServer>,
    synced_before: &[String],
) -> Result<McpPlan, ApplyMcpError> {
    if destinations.is_empty() && synced_before.is_empty() {
        return Ok(McpPlan::default());
    }
    let current: Vec<artisan_api::McpServer> = store
        .setting("mcp_servers")
        .await
        .map_err(ApplyMcpError::Read)?
        .map(serde_json::from_value)
        .transpose()
        .map_err(ApplyMcpError::Decode)?
        .unwrap_or_default();
    let mut plan = McpPlan::default();
    for destination in destinations {
        let previous = current
            .iter()
            .find(|server| server.name == destination.name);
        let server = match (previous, synced_before.contains(&destination.name)) {
            (Some(_), false) => {
                plan.kept_local.push(LocalMcpServerKept {
                    name: destination.name,
                });
                continue;
            }
            (Some(previous), true) => rebind(previous, destination),
            (None, _) => destination,
        };
        plan.placed.push(server.name.clone());
        if previous != Some(&server) {
            plan.changed.push(format!("mcp:{}", server.name));
            plan.mutations.push(artisan_api::McpMutation::Upsert {
                previous: previous.cloned(),
                server,
            });
        }
    }
    for server in current.into_iter().filter(|server| {
        synced_before.contains(&server.name) && !plan.placed.contains(&server.name)
    }) {
        plan.changed.push(format!("mcp-removed:{}", server.name));
        plan.mutations
            .push(artisan_api::McpMutation::Remove { previous: server });
    }
    Ok(plan)
}

fn rebind(
    previous: &artisan_api::McpServer,
    destination: artisan_api::McpServer,
) -> artisan_api::McpServer {
    if same_destination(previous, &destination) {
        artisan_api::McpServer {
            env: previous.env.clone(),
            headers: previous.headers.clone(),
            sse: previous.sse,
            disabled: previous.disabled,
            ..destination
        }
    } else {
        artisan_api::McpServer {
            sse: previous.sse,
            disabled: previous.disabled,
            ..destination
        }
    }
}

fn same_destination(previous: &artisan_api::McpServer, next: &artisan_api::McpServer) -> bool {
    match (previous.url.as_deref(), next.url.as_deref()) {
        (Some(previous), Some(next)) => match (url::Url::parse(previous), url::Url::parse(next)) {
            (Ok(previous), Ok(next)) => previous.origin() == next.origin(),
            (Err(_), _) | (_, Err(_)) => false,
        },
        (None, None) => previous.command == next.command && previous.args == next.args,
        (Some(_), None) | (None, Some(_)) => false,
    }
}

#[derive(Clone)]
pub struct MachineIdentity {
    pub machine_id: String,
    pub account_id: String,
    pub secret: [u8; 32],
}

impl std::fmt::Debug for MachineIdentity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MachineIdentity")
            .field("machine_id", &self.machine_id)
            .field("account_id", &self.account_id)
            .field("secret", &"redacted")
            .finish()
    }
}

pub fn load_machine_identity(
    data_dir: &Path,
) -> Result<Option<MachineIdentity>, MachineIdentityError> {
    let path = data_dir.join("ast_account.json");
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(source) => return Err(MachineIdentityError::Read { path, source }),
    };
    match artisan_account::MachineAccount::decode(&bytes) {
        Ok(artisan_account::MachineAccount::Enrolled {
            key,
            machine_id,
            account_id,
            ..
        }) => Ok(Some(MachineIdentity {
            machine_id,
            account_id,
            secret: *key.secret(),
        })),
        Ok(
            artisan_account::MachineAccount::Unkeyed
            | artisan_account::MachineAccount::Keyed { .. }
            | artisan_account::MachineAccount::Pending { .. },
        ) => Ok(None),
        Err(source) => Err(MachineIdentityError::Decode { path, source }),
    }
}

pub(crate) async fn run_config_loop(
    data_dir: PathBuf,
    hub: forge_runs::Hub,
    identity: MachineIdentity,
    shutdown: tokio_util::sync::CancellationToken,
    interval: std::time::Duration,
) {
    let base_url = crate::core::core_base_url(None);
    let http = match reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .build()
    {
        Ok(http) => http,
        Err(error) => {
            tracing::warn!(error = %error, "config sync off");
            return;
        }
    };
    let mut failing = false;
    loop {
        let synced = sync_config(
            &http,
            &base_url,
            &identity.machine_id,
            &identity.secret,
            &hub,
            &data_dir,
        )
        .await;
        match synced {
            Ok(outcome) => {
                failing = false;
                if let ConfigOutcome::Updated { state, kept_local } = outcome {
                    tracing::info!(version = state.version, "applied config bundle");
                    for kept in kept_local {
                        tracing::warn!(
                            server = %kept.name,
                            "kept the MCP server created on this machine over the account's server of the same name"
                        );
                    }
                }
            }
            Err(error) if failing => {
                tracing::debug!(error = diagnostics::chain(&error), "config sync failed");
            }
            Err(error) => {
                failing = true;
                tracing::warn!(error = diagnostics::chain(&error), "config sync failed");
            }
        }
        tokio::select! {
            () = shutdown.cancelled() => break,
            () = tokio::time::sleep(interval) => {},
        }
    }
}

#[cfg(test)]
#[path = "../tests/sync.rs"]
mod sync_tests;

#[cfg(test)]
#[path = "../tests/sync/unit.rs"]
mod tests;
