#[cfg(not(target_arch = "wasm32"))]
use crate::core::ae::{Ae, AeError};
#[cfg(not(target_arch = "wasm32"))]
use crate::core::client::{CallError, ForgeClient, NewClientError};
use crate::core::config_file::{self, ReadConfigError, UpdateConfigError, WriteConfigError};
#[cfg(not(target_arch = "wasm32"))]
use crate::core::runtime::runtime;
use artisan_api::ForgePin;
#[cfg(not(target_arch = "wasm32"))]
use artisan_api::PairRequest;
#[cfg(not(target_arch = "wasm32"))]
pub use artisan_api::tls::Identities;
#[cfg(not(target_arch = "wasm32"))]
use artisan_api::tls::Identity;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct HostId(pub String);

impl HostId {
    #[must_use]
    pub fn local() -> Self {
        Self("local-forge".to_owned())
    }
}

impl std::fmt::Display for HostId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostConfig {
    pub id: HostId,
    pub name: String,
    pub address: String,
    pub fingerprint: ForgePin,
    #[serde(default)]
    pub kind: HostKind,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HostKind {
    #[default]
    Local,
    Wsl {
        distro: String,
    },
    Remote,
    Account {
        account: String,
        machine: String,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum DesktopFileError {
    #[error("{path} is on {computer}, not on this computer")]
    AnotherComputer { path: String, computer: String },
    #[error("{path} is relative and its thread has no project folder")]
    NoProject { path: String },
    #[error("{path} can't be written as a path on this computer")]
    Unrepresentable { path: String },
    #[error("{path} is in {distro:?}, which can't be the name of a WSL distribution")]
    InvalidDistribution { path: String, distro: String },
    #[error(
        "{path} isn't on this computer, and {computer} didn't say which WSL distribution it's in"
    )]
    UnknownDistribution { path: String, computer: String },
}

impl DesktopFileError {
    #[must_use]
    pub fn path(&self) -> &str {
        match self {
            Self::AnotherComputer { path, .. }
            | Self::NoProject { path }
            | Self::Unrepresentable { path }
            | Self::InvalidDistribution { path, .. }
            | Self::UnknownDistribution { path, .. } => path,
        }
    }
}

fn on_windows_drive(path: &str) -> bool {
    matches!(path.as_bytes(), [letter, b':', b'/' | b'\\', ..] if letter.is_ascii_alphabetic())
}

impl HostConfig {
    pub fn desktop_file(
        &self,
        project: Option<&str>,
        path: &str,
    ) -> Result<PathBuf, DesktopFileError> {
        let path_text = || path.to_owned();
        if path.is_empty() || path.starts_with("//") || path.starts_with('\\') {
            return Err(DesktopFileError::Unrepresentable { path: path_text() });
        }
        let project = || project.ok_or_else(|| DesktopFileError::NoProject { path: path_text() });
        match &self.kind {
            HostKind::Wsl { .. } if on_windows_drive(path) => Ok(path.replace('/', r"\").into()),
            HostKind::Wsl { distro } => {
                if distro.is_empty()
                    || distro.contains(['/', '\\', ':'])
                    || matches!(distro.as_str(), "." | "..")
                {
                    return Err(DesktopFileError::InvalidDistribution {
                        path: path_text(),
                        distro: distro.clone(),
                    });
                }
                let absolute = if path.starts_with('/') {
                    path_text()
                } else {
                    format!("{}/{path}", project()?)
                };
                if !absolute.starts_with('/') || absolute.contains(['\\', ':']) {
                    return Err(DesktopFileError::Unrepresentable { path: absolute });
                }
                Ok(format!(r"\\wsl.localhost\{distro}{}", absolute.replace('/', r"\")).into())
            }
            HostKind::Remote if is_loopback(&self.address) => self.local_file(project, path),
            HostKind::Local => self.local_file(project, path),
            HostKind::Account { .. } | HostKind::Remote => Err(DesktopFileError::AnotherComputer {
                path: path_text(),
                computer: self.name.clone(),
            }),
        }
    }

    fn local_file<'a>(
        &self,
        project: impl FnOnce() -> Result<&'a str, DesktopFileError>,
        path: &str,
    ) -> Result<PathBuf, DesktopFileError> {
        let file = std::path::Path::new(path);
        let resolved = if file.is_absolute() || path.starts_with('/') {
            file.to_owned()
        } else {
            std::path::Path::new(project()?).join(file)
        };
        if resolved.is_absolute() {
            Ok(resolved)
        } else {
            Err(DesktopFileError::UnknownDistribution {
                path: resolved.display().to_string(),
                computer: self.name.clone(),
            })
        }
    }
}

#[must_use]
pub(crate) fn on_device(address: &str) -> bool {
    address
        .parse::<std::net::SocketAddr>()
        .is_ok_and(|addr| addr.ip().is_loopback())
}

#[must_use]
pub fn is_loopback(address: &str) -> bool {
    match url::Url::parse(&format!("https://{address}")) {
        Ok(url) => match url.host() {
            Some(url::Host::Domain(domain)) => domain == "localhost",
            Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
            Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
            None => false,
        },
        Err(_) => false,
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct HostsFile {
    pub hosts: Vec<HostConfig>,
    pub last: Option<HostId>,
}

pub type EditorSettings = serde_json::Map<String, serde_json::Value>;

#[derive(Clone, Debug)]
pub struct EditorFiles {
    pub dir: PathBuf,
}

#[derive(Debug, thiserror::Error)]
pub enum DataDirError {
    #[error("find the Editor's data directory")]
    Resolve(#[source] artisan_paths::RootError),
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, thiserror::Error)]
pub enum IdentityError {
    #[error("read this device's identity")]
    Read(#[source] ReadConfigError),
    #[error("generate this device's identity")]
    Generate(#[source] artisan_api::tls::GenerateIdentityError),
    #[error("save this device's new identity")]
    Save(#[source] WriteConfigError),
    #[error("{path} was removed while another Editor created it")]
    Vanished { path: PathBuf },
}

#[cfg(not(target_arch = "wasm32"))]
const CLASSICAL_IDENTITY: &str = "identity.json";
#[cfg(not(target_arch = "wasm32"))]
const ML_DSA_IDENTITY: &str = "identity-ml-dsa.json";

impl EditorFiles {
    pub fn default_location() -> Result<Self, DataDirError> {
        let dir = match std::env::var_os("ARTISAN_EDITOR_DATA") {
            Some(dir) => PathBuf::from(dir),
            None => artisan_paths::App::Editor
                .data()
                .map_err(DataDirError::Resolve)?,
        };
        Ok(Self { dir })
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn existing_identities(&self) -> Result<Option<Identities>, ReadConfigError> {
        let read = |name| config_file::read::<Option<Identity>>(&self.dir.join(name));
        Ok(read(CLASSICAL_IDENTITY)?
            .zip(read(ML_DSA_IDENTITY)?)
            .map(|(classical, ml_dsa)| Identities { classical, ml_dsa }))
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn identities(&self) -> Result<Identities, IdentityError> {
        Ok(Identities {
            classical: self.identity(CLASSICAL_IDENTITY, Identity::generate)?,
            ml_dsa: self.identity(ML_DSA_IDENTITY, Identity::generate_ml_dsa)?,
        })
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn identity(
        &self,
        name: &str,
        generate: fn(&str) -> Result<Identity, artisan_api::tls::GenerateIdentityError>,
    ) -> Result<Identity, IdentityError> {
        let path = self.dir.join(name);
        if let Some(identity) =
            config_file::read::<Option<Identity>>(&path).map_err(IdentityError::Read)?
        {
            return Ok(identity);
        }
        let identity = generate("artisan-editor").map_err(IdentityError::Generate)?;
        match config_file::create(&path, &identity) {
            Ok(()) => Ok(identity),
            Err(WriteConfigError::AlreadyExists { .. }) => {
                config_file::read::<Option<Identity>>(&path)
                    .map_err(IdentityError::Read)?
                    .ok_or(IdentityError::Vanished { path })
            }
            Err(error) => Err(IdentityError::Save(error)),
        }
    }

    pub fn hosts(&self) -> Result<HostsFile, ReadConfigError> {
        config_file::read(&self.config_path("hosts.json")?)
    }

    pub fn save_hosts(&self, hosts: &HostsFile) -> Result<(), WriteConfigError> {
        let path = self
            .config_path("hosts.json")
            .map_err(WriteConfigError::ReadLocation)?;
        config_file::write(&path, hosts)
    }

    pub fn update_hosts(
        &self,
        change: impl FnOnce(&mut HostsFile),
    ) -> Result<HostsFile, UpdateConfigError> {
        let path = self
            .config_path("hosts.json")
            .map_err(UpdateConfigError::Read)?;
        config_file::update(&path, change).map(|(hosts, ())| hosts)
    }

    pub(crate) fn settings(&self) -> Result<EditorSettings, ReadConfigError> {
        config_file::read(&self.config_path("settings.json")?)
    }

    pub(crate) fn update_settings(
        &self,
        change: impl FnOnce(&mut EditorSettings),
    ) -> Result<EditorSettings, UpdateConfigError> {
        let path = self
            .config_path("settings.json")
            .map_err(UpdateConfigError::Read)?;
        config_file::update(&path, change).map(|(settings, ())| settings)
    }

    pub(crate) fn snapshot_path(&self, host: &HostId) -> PathBuf {
        let name: String = host
            .0
            .bytes()
            .map(|byte| {
                if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.') {
                    char::from(byte).to_string()
                } else {
                    format!("_{byte:02x}")
                }
            })
            .collect();
        self.dir.join("snapshots").join(format!("{name}.json"))
    }

    pub fn paths(&self) -> Result<artisan_paths::Paths, DataDirError> {
        artisan_paths::App::Editor
            .paths_for(&self.dir)
            .map_err(DataDirError::Resolve)
    }

    #[cfg(target_arch = "wasm32")]
    fn config_path(&self, name: &'static str) -> Result<PathBuf, ReadConfigError> {
        Ok(self.dir.join(name))
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn config_path(&self, name: &'static str) -> Result<PathBuf, ReadConfigError> {
        let resolve = |source| ReadConfigError::Paths {
            name,
            source: Box::new(source),
        };
        artisan_paths::App::Editor
            .paths_for(&self.dir)
            .map_err(resolve)?
            .config_file(name)
            .map_err(|source| resolve(source.into()))
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, thiserror::Error)]
pub enum PairThisMachineError {
    #[error("the invitation for {host} is not on this computer")]
    OffDevice { host: HostId },
    #[error("ask `ae pair --local` for an invite to {host}")]
    Invite {
        host: HostId,
        #[source]
        source: AeError,
    },
    #[error("read the invite `ae pair --local` printed for {host}")]
    ReadInvite {
        host: HostId,
        #[source]
        source: serde_json::Error,
    },
    #[error("read the certificate in the invite for {host}")]
    Certificate {
        host: HostId,
        #[source]
        source: artisan_api::tls::DecodeCertificateError,
    },
    #[error("the invite is to Forge {invited}, but {host} is Forge {pinned}")]
    AnotherForge {
        host: HostId,
        pinned: ForgePin,
        invited: ForgePin,
    },
    #[error("this machine's Forge {host} has no ML-DSA certificate yet")]
    ClassicalForge { host: HostId },
    #[error("pair with this machine's Forge as {host}")]
    Pair {
        host: HostId,
        #[source]
        source: PairError,
    },
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, thiserror::Error)]
pub enum PairError {
    #[error("connect to Forge at {address}")]
    Client {
        address: String,
        #[source]
        source: Box<NewClientError>,
    },
    #[error("pair with Forge at {address}")]
    Pair {
        address: String,
        #[source]
        source: CallError,
    },
    #[error("Forge at {address} has fingerprint {fingerprint:?}, which is too short to name it")]
    Fingerprint {
        address: String,
        fingerprint: String,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum WslCommandError {
    #[cfg(target_arch = "wasm32")]
    #[error("the browser cannot run wsl.exe")]
    Browser,
    #[error("the wsl.exe task stopped")]
    Task(#[source] tokio::task::JoinError),
    #[error("wsl.exe did not finish within {seconds} seconds")]
    TimedOut { seconds: u64 },
    #[error("run wsl.exe")]
    Run(#[source] std::io::Error),
    #[error("wsl.exe exited with {code:?}: {stderr}")]
    Failed { code: Option<i32>, stderr: String },
}

#[derive(Debug, thiserror::Error)]
#[error("read WSL's state")]
pub struct WslStateError(#[source] WslCommandError);

#[derive(Debug, thiserror::Error)]
#[error("start Forge with `ae forge start` in {distro}")]
pub struct StartWslForgeError {
    distro: String,
    #[source]
    source: WslCommandError,
}

#[derive(Debug, thiserror::Error)]
#[error("shut WSL down")]
pub struct ShutdownWslError(#[source] WslCommandError);

#[derive(Debug, thiserror::Error)]
pub enum RecoverWslError {
    #[error("restart WSL before starting Forge in {distro}")]
    Shutdown {
        distro: String,
        #[source]
        source: ShutdownWslError,
    },
    #[error(transparent)]
    Start(#[from] StartWslForgeError),
}

#[derive(Debug, thiserror::Error)]
#[error("keep {distro} awake")]
pub struct KeepWslAwakeError {
    distro: String,
    #[source]
    source: std::io::Error,
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Deserialize)]
struct Invite {
    code: String,
    forge_certificate: String,
    forge_ml_dsa_certificate: Option<String>,
    address: String,
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Debug)]
pub struct Invitation {
    pub address: String,
    pub code: String,
    pub pin: ForgePin,
}

#[cfg(not(target_arch = "wasm32"))]
impl Invite {
    fn pins(
        &self,
    ) -> Result<(ForgePin, Option<ForgePin>), artisan_api::tls::DecodeCertificateError> {
        let classical = artisan_api::tls::fingerprint_of(&self.forge_certificate)?;
        let ml_dsa = self
            .forge_ml_dsa_certificate
            .as_deref()
            .map(artisan_api::tls::ml_dsa_pin)
            .transpose()?;
        Ok((ForgePin::Classical(classical), ml_dsa))
    }
}

#[cfg(not(target_arch = "wasm32"))]
async fn invite_to_this_machine(ae: &Ae, id: &HostId) -> Result<Invite, PairThisMachineError> {
    let standalone = *id == HostId::local();
    let args: &[&str] = if standalone {
        &["pair", "--local", "--standalone"]
    } else {
        &["pair", "--local"]
    };
    let printed = ae
        .run(args)
        .await
        .map_err(|source| PairThisMachineError::Invite {
            host: id.clone(),
            source,
        })?;
    let invite: Invite =
        serde_json::from_str(&printed).map_err(|source| PairThisMachineError::ReadInvite {
            host: id.clone(),
            source,
        })?;
    if standalone && !on_device(&invite.address) {
        return Err(PairThisMachineError::OffDevice { host: id.clone() });
    }
    Ok(invite)
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) async fn pair_this_machine(
    ae: &Ae,
    identities: &Identities,
    device_name: &str,
    id: HostId,
    name: String,
) -> Result<HostConfig, PairThisMachineError> {
    let invite = invite_to_this_machine(ae, &id).await?;
    let (classical, ml_dsa) =
        invite
            .pins()
            .map_err(|source| PairThisMachineError::Certificate {
                host: id.clone(),
                source,
            })?;
    let invitation = Invitation {
        address: invite.address,
        code: invite.code,
        pin: ml_dsa.unwrap_or(classical),
    };
    let config = pair(&invitation, identities, device_name, name, HostKind::Local)
        .await
        .map_err(|source| PairThisMachineError::Pair {
            host: id.clone(),
            source,
        })?;
    Ok(HostConfig { id, ..config })
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) async fn move_to_ml_dsa(
    ae: &Ae,
    identities: &Identities,
    device_name: &str,
    saved: &HostConfig,
) -> Result<HostConfig, PairThisMachineError> {
    let invite = invite_to_this_machine(ae, &saved.id).await?;
    let (classical, ml_dsa) =
        invite
            .pins()
            .map_err(|source| PairThisMachineError::Certificate {
                host: saved.id.clone(),
                source,
            })?;
    if classical != saved.fingerprint {
        return Err(PairThisMachineError::AnotherForge {
            host: saved.id.clone(),
            pinned: saved.fingerprint.clone(),
            invited: classical,
        });
    }
    let pin = ml_dsa.ok_or_else(|| PairThisMachineError::ClassicalForge {
        host: saved.id.clone(),
    })?;
    let invitation = Invitation {
        address: invite.address,
        code: invite.code,
        pin,
    };
    let config = pair(
        &invitation,
        identities,
        device_name,
        saved.name.clone(),
        saved.kind.clone(),
    )
    .await
    .map_err(|source| PairThisMachineError::Pair {
        host: saved.id.clone(),
        source,
    })?;
    Ok(HostConfig {
        id: saved.id.clone(),
        ..config
    })
}

#[cfg(not(target_arch = "wasm32"))]
const AE_IN_WSL: &str = r#"if [ -x "$HOME/.local/bin/ae" ]; then exec "$HOME/.local/bin/ae" "$@"; else exec ae "$@"; fi"#;
#[cfg(not(target_arch = "wasm32"))]
const KEEP_WSL_AWAKE: &str = "while :; do sleep 3600; done";

#[cfg(not(target_arch = "wasm32"))]
fn wsl_exe() -> tokio::process::Command {
    let mut command = tokio::process::Command::new("wsl.exe");
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command.kill_on_drop(true);
    command
}

#[cfg(not(target_arch = "wasm32"))]
async fn run_wsl(
    mut command: tokio::process::Command,
    seconds: u64,
) -> Result<std::process::Output, WslCommandError> {
    let output = runtime()
        .spawn(async move {
            tokio::time::timeout(std::time::Duration::from_secs(seconds), command.output()).await
        })
        .await
        .map_err(WslCommandError::Task)?
        .map_err(|_elapsed| WslCommandError::TimedOut { seconds })?
        .map_err(WslCommandError::Run)?;
    if !output.status.success() {
        return Err(WslCommandError::Failed {
            code: output.status.code(),
            stderr: wsl_text(&output.stderr).trim().to_owned(),
        });
    }
    Ok(output)
}

#[cfg(not(target_arch = "wasm32"))]
async fn wsl_listing(args: &'static [&'static str]) -> Result<String, WslCommandError> {
    let mut command = wsl_exe();
    command.args(args);
    let output = run_wsl(command, 10).await?;
    Ok(wsl_text(&output.stdout))
}

#[cfg(not(target_arch = "wasm32"))]
fn wsl_text(bytes: &[u8]) -> String {
    let text = if bytes.contains(&0) {
        let units: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    };
    text.trim_start_matches('\u{feff}').replace('\0', "")
}

#[cfg(not(target_arch = "wasm32"))]
fn running_or_none(listing: Result<String, WslCommandError>) -> Result<String, WslCommandError> {
    match listing {
        Err(WslCommandError::Failed { code, stderr }) => {
            tracing::info!(
                ?code,
                %stderr,
                "wsl.exe --list --running failed, so no distribution is running"
            );
            Ok(String::new())
        }
        listing => listing,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WslDistro {
    pub name: String,
    pub default: bool,
    pub running: bool,
}

pub fn parse_wsl_listing(verbose: &str, running: &str) -> Vec<WslDistro> {
    let running: std::collections::HashSet<&str> = running.lines().map(str::trim).collect();
    verbose
        .lines()
        .skip(1)
        .filter_map(|line| {
            let line = line.trim();
            let (default, line) = line
                .strip_prefix('*')
                .map_or((false, line), |rest| (true, rest));

            let mut fields = line.split_whitespace();
            let name = fields.next()?;
            fields.next()?;
            Some(WslDistro {
                name: name.to_owned(),
                default,
                running: running.contains(name),
            })
        })
        .collect()
}

#[cfg(not(target_arch = "wasm32"))]
pub async fn wsl_state() -> Result<Vec<WslDistro>, WslStateError> {
    if !cfg!(windows) {
        return Ok(Vec::new());
    }
    let (verbose, running) = tokio::join!(
        wsl_listing(&["--list", "--verbose"]),
        wsl_listing(&["--list", "--running", "--quiet"]),
    );
    let verbose = verbose.map_err(WslStateError)?;
    let running = running_or_none(running).map_err(WslStateError)?;
    Ok(parse_wsl_listing(&verbose, &running))
}

#[cfg(not(target_arch = "wasm32"))]
const WSL_RESPONSE_SECONDS: u64 = 10;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WslProbe {
    pub(crate) distros: Vec<WslDistro>,
    pub(crate) responsive: Option<bool>,
}

impl WslProbe {
    #[must_use]
    pub fn new(distros: Vec<WslDistro>, responsive: Option<bool>) -> Self {
        Self {
            distros,
            responsive,
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) async fn probe_wsl(target: Option<String>) -> Result<WslProbe, WslStateError> {
    let distros = wsl_state().await?;
    let running = target.or_else(|| {
        distros
            .iter()
            .find(|distro| distro.default)
            .map(|distro| distro.name.clone())
    });
    let responsive = match running {
        Some(name)
            if distros
                .iter()
                .any(|distro| distro.name == name && distro.running) =>
        {
            Some(wsl_responds(&name).await.map_err(WslStateError)?)
        }
        Some(_) | None => None,
    };
    Ok(WslProbe {
        distros,
        responsive,
    })
}

#[cfg(not(target_arch = "wasm32"))]
async fn wsl_responds(distro: &str) -> Result<bool, WslCommandError> {
    let mut command = wsl_exe();
    command.args(["-d", distro, "--exec", "true"]);
    match run_wsl(command, WSL_RESPONSE_SECONDS).await {
        Ok(_) => Ok(true),
        Err(WslCommandError::TimedOut { .. }) => Ok(false),
        Err(error) => Err(error),
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) async fn restart_wsl_forge(distro: String) -> Result<(), RecoverWslError> {
    let mut command = wsl_exe();
    command.arg("--shutdown");
    run_wsl(command, 60)
        .await
        .map_err(|source| RecoverWslError::Shutdown {
            distro: distro.clone(),
            source: ShutdownWslError(source),
        })?;
    start_wsl_forge(distro)
        .await
        .map_err(RecoverWslError::Start)
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) async fn start_wsl_forge(distro: String) -> Result<(), StartWslForgeError> {
    let mut command = wsl_exe();
    command.args([
        "-d", &distro, "--exec", "sh", "-c", AE_IN_WSL, "ae", "forge", "start",
    ]);
    run_wsl(command, 60)
        .await
        .map(drop)
        .map_err(|source| StartWslForgeError { distro, source })
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn browser_start_wsl_forge(distro: String) -> StartWslForgeError {
    StartWslForgeError {
        distro,
        source: WslCommandError::Browser,
    }
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn browser_keep_wsl_awake(distro: &str) -> KeepWslAwakeError {
    KeepWslAwakeError {
        distro: distro.to_owned(),
        source: std::io::ErrorKind::Unsupported.into(),
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn keep_wsl_awake(distro: &str) -> Result<tokio::process::Child, KeepWslAwakeError> {
    let _runtime = runtime().enter();
    wsl_exe()
        .args(["-d", distro, "--exec", "sh", "-c", KEEP_WSL_AWAKE])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|source| KeepWslAwakeError {
            distro: distro.to_owned(),
            source,
        })
}

#[cfg(not(target_arch = "wasm32"))]
pub fn client_of(
    config: &HostConfig,
    identities: &Identities,
) -> Result<ForgeClient, NewClientError> {
    ForgeClient::new(
        &config.address,
        &config.fingerprint,
        identities.facing(&config.fingerprint),
    )
}

#[cfg(not(target_arch = "wasm32"))]
pub async fn pair(
    invitation: &Invitation,
    identities: &Identities,
    device_name: &str,
    name: String,
    kind: HostKind,
) -> Result<HostConfig, PairError> {
    let Invitation { address, code, pin } = invitation;
    let short = pin
        .digest()
        .get(..8)
        .ok_or_else(|| PairError::Fingerprint {
            address: address.clone(),
            fingerprint: pin.digest().to_owned(),
        })?;
    let client = ForgeClient::new(address, pin, identities.facing(pin)).map_err(|source| {
        PairError::Client {
            address: address.clone(),
            source: Box::new(source),
        }
    })?;
    client
        .pair(&PairRequest {
            code: code.clone(),
            device_name: device_name.to_owned(),
        })
        .await
        .map_err(|source| PairError::Pair {
            address: address.clone(),
            source,
        })?;
    Ok(HostConfig {
        id: HostId(format!("{}-{short}", address.replace([':', '.'], "-"))),
        name,
        address: address.clone(),
        fingerprint: pin.clone(),
        kind,
    })
}

#[cfg(test)]
#[path = "../../tests/core/hosts/wsl_command.rs"]
mod wsl_command_tests;
