use crate::legacy::{self, MigrateError};
use crate::paths::{self, LocateError};
use crate::platform::{
    self, AddToPathError, IntegrateEditorError, RegisterUninstallError,
    RemoveEditorIntegrationError, RemoveFromPathError,
};
use crate::release::{
    self, Carried, Feed, FetchCarrierError, FetchEditorError, Release, ReleaseVersionError,
    ResolveError, Source, SourceError, UnpackError,
};
use crate::service::{AddressError, AutostartError, StartError, StopError};
use crate::sys::{self, RemoveError, RunError, SpawnError};
use crate::ui::{self, AskError};
use crate::{service, wsl};
use swap::{JournalError, ReplaceError, RestoreFailures, Undone, Unreplaced, replace};

pub(crate) mod automatic;
mod swap;
use artisan_paths::{App, ChooseRootError, EnvPathError, RootError};
use clap::Args;
use forge_store::admin::StorageVersion;
use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitStatus;
use std::time::Duration;

const SCHEMA_PROBE_DEADLINE: Duration = Duration::from_secs(30);
const DATA_RELEASE_DEADLINE: Duration = Duration::from_secs(120);
const LEGACY_INSTALL_LOCK: &str = ".install.lock";
const ORIGIN_FILE: &str = "release-feed";

#[derive(Debug, thiserror::Error)]
pub(crate) enum InstallError {
    #[error(transparent)]
    Automatic(#[from] automatic::ApplyError),
    #[error("--editor windows is for installing from inside WSL")]
    EditorWindowsOutsideWsl,
    #[error("--forge wsl:<distro> is for installing from Windows")]
    ForgeWslOffWindows,
    #[error(transparent)]
    Source(#[from] SourceError),
    #[error("start the async runtime")]
    Runtime(#[source] io::Error),
    #[error(transparent)]
    Resolve(#[from] ResolveError),
    #[error(transparent)]
    Version(#[from] ReleaseVersionError),
    #[error("resolve {}", path.display())]
    Location {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("find the install folder")]
    Root(#[source] RootError),
    #[error("Artisan is already installed in {}; uninstall it before choosing another folder", root.display())]
    AlreadyInstalled { root: PathBuf },
    #[error(transparent)]
    Installed(#[from] InstalledError),
    #[error(transparent)]
    Ask(#[from] AskError),
    #[error("Artisan {version} has no {} for {system}", app.display_name())]
    Missing {
        app: App,
        version: String,
        system: &'static str,
    },
    #[error(transparent)]
    PlaceAe(#[from] PlaceAeError),
    #[error("remember {} as the install folder", root.display())]
    ChooseRoot {
        root: PathBuf,
        #[source]
        source: ChooseRootError,
    },
    #[error("a release feed installs through its own installer")]
    FeedApply,
    #[error("{feed:?} is not a release feed URL")]
    NotAFeed { feed: String },
    #[error(transparent)]
    HandOver(#[from] HandOverError),
    #[error(transparent)]
    Apply(#[from] ApplyError),
    #[error(transparent)]
    Recover(#[from] RecoverError),
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum InstallLockError {
    #[error("find the default install folder")]
    Default(#[source] EnvPathError),
    #[error("create {}", path.display())]
    Create {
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
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum StagingError {
    #[error("create {}", path.display())]
    Create {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("make a staging folder in {}", path.display())]
    Temp {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum WindowsTempError {
    #[error("find Windows' temp folder")]
    Cmd(#[source] io::Error),
    #[error("convert Windows' temp folder for WSL")]
    Convert(#[source] RunError),
    #[error("make a staging folder in {}", path.display())]
    Temp {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum HandOverError {
    #[error(transparent)]
    Signed(#[from] release::SignedReleaseError),
    #[error(transparent)]
    WindowsTemp(#[from] WindowsTempError),
    #[error(transparent)]
    Carrier(#[from] FetchCarrierError),
    #[error(transparent)]
    Editor(#[from] FetchEditorError),
    #[error(transparent)]
    Installed(#[from] InstalledError),
    #[error("run {}", program.display())]
    Run {
        program: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("installing Artisan {version} on Windows failed ({status})")]
    WindowsFailed { version: String, status: ExitStatus },
    #[error(transparent)]
    Locate(#[from] LocateError),
    #[error(transparent)]
    Staging(#[from] StagingError),
    #[error("installing Artisan {version} failed ({status})")]
    Failed { version: String, status: ExitStatus },
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum RememberedFeedError {
    #[error(transparent)]
    Locate(#[from] LocateError),
    #[error(transparent)]
    Installed(#[from] InstalledError),
    #[error("{} should name a release feed URL or `local` but holds {text:?}", path.display())]
    Unparseable { path: PathBuf, text: String },
    #[error("read {}", path.display())]
    Read {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("this install came from a local build; install again to change it")]
    Local,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum InstallEditorError {
    #[error(transparent)]
    Feed(#[from] RememberedFeedError),
    #[error(transparent)]
    Install(#[from] InstallError),
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum ApplyError {
    #[error(transparent)]
    Lock(#[from] InstallLockError),
    #[error(transparent)]
    Recover(#[from] RecoverError),
    #[error("migrate the custom installation location")]
    Location(#[source] RootError),
    #[error(transparent)]
    Migrate(#[from] MigrateError),
    #[error(transparent)]
    Here(#[from] InstallHereError),
    #[error("remove the earlier install after installing over it")]
    Retire(#[source] MigrateError),
    #[error(transparent)]
    Wsl(#[from] InstallInWslError),
    #[error(transparent)]
    Windows(#[from] InstallInWindowsError),
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum InstallHereError {
    #[error(transparent)]
    Version(#[from] ReleaseVersionError),
    #[error("install {} {version}", app.display_name())]
    App {
        app: App,
        version: String,
        #[source]
        source: Box<InstallAppError>,
    },
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum InstallAppError {
    #[cfg(target_os = "macos")]
    #[error(transparent)]
    SignEditor(#[from] platform::SignEditorError),
    #[error("Forge is still handling requests")]
    Busy,
    #[error(transparent)]
    Activity(#[from] forge_runs::maintenance::LockError),
    #[error("check whether Forge runs before replacing it")]
    Running(#[source] service::RunningError),
    #[error(transparent)]
    Locate(#[from] LocateError),
    #[error("remove the old installation files")]
    Retire(#[source] RemoveError),
    #[error("read the storage version of Forge's database in {} before stopping it", data.display())]
    DatabaseVersion {
        data: PathBuf,
        #[source]
        source: forge_store::admin::StorageVersionError,
    },
    #[error("copy Forge's database in {} before stopping it", data.display())]
    CopyDatabase {
        data: PathBuf,
        #[source]
        source: Box<forge_store::CopyAheadError>,
    },
    #[error("create {}", path.display())]
    CreateDir {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("read {}", path.display())]
    Leftovers {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error(transparent)]
    Staging(#[from] StagingError),
    #[error(transparent)]
    Unpack(#[from] UnpackError),
    #[cfg(unix)]
    #[error(transparent)]
    Online(#[from] UpgradeOnlineError),
    #[error("prepare Forge's service to stop")]
    PrepareStop(#[source] AutostartError),
    #[error(transparent)]
    Stop(#[from] StopError),
    #[error("close the running Editor")]
    Close(#[source] platform::StopError),
    #[error(transparent)]
    Replace(#[from] ReplaceError),
    #[error("write {}", path.display())]
    Write {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("write {}", path.display())]
    Notices {
        path: PathBuf,
        #[source]
        source: artisan_payload::WritePayloadError,
    },
    #[error(transparent)]
    Register(#[from] RegisterUninstallError),
    #[error(transparent)]
    Path(#[from] AddToPathError),
    #[error("make Forge start at login")]
    Autostart(#[source] AutostartError),
    #[error(transparent)]
    Start(#[from] StartError),
    #[error(transparent)]
    Address(#[from] AddressError),
    #[error(transparent)]
    Integrate(#[from] IntegrateEditorError),
    #[error("the install failed and {outcome}")]
    PutBack {
        #[source]
        failed: Box<Self>,
        outcome: PutBack,
    },
    #[error("check whether {} is already installed", path.display())]
    Existing {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("{failed}; what this first install registered stays behind: {}", diagnostics::chain(.withdraw))]
    Withdraw {
        #[source]
        failed: Box<Self>,
        withdraw: WithdrawError,
    },
    #[error("the new files are in place, but the next install would put the previous ones back")]
    Settle(#[source] JournalError),
    #[error("{failed}; the next install would also put the previous files back: {}", diagnostics::chain(.settle))]
    Unsettled {
        #[source]
        failed: Box<Self>,
        settle: JournalError,
    },
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum WithdrawError {
    #[error("remove the uninstall entry of {}", app.display_name())]
    Unregister {
        app: App,
        #[source]
        source: RunError,
    },
    #[error("stop Forge starting at login")]
    Autostart(#[source] AutostartError),
}

#[derive(Clone, Copy)]
enum Previous {
    Installed,
    Nothing,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum RecoverError {
    #[error(transparent)]
    Locate(#[from] LocateError),
    #[error(transparent)]
    Lock(#[from] InstallLockError),
    #[error(
        "finish what an interrupted install of {} left behind; to give up on it, run `ae services uninstall {}`, or delete {} and install again",
        app.display_name(),
        app.id(),
        journal.display()
    )]
    Interrupted {
        app: App,
        journal: PathBuf,
        #[source]
        source: Box<RecoverFailure>,
    },
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum RecoverFailure {
    #[error(transparent)]
    Files(#[from] swap::RecoverError),
    #[error("stop the Forge the interrupted install started")]
    PrepareStop(#[source] AutostartError),
    #[error("stop the Forge the interrupted install started")]
    Stop(#[source] StopError),
    #[error("the previous Forge's files are back, but its database couldn't be put back")]
    Database(#[source] Box<RestoreDatabaseError>),
    #[error("the previous files are back, but the record of the interrupted install stays")]
    Settle(#[source] JournalError),
}

#[derive(Debug)]
pub(crate) enum PutBack {
    NotRestored(Box<RestoreFailures>),
    DatabaseNotRestored(Box<RestoreDatabaseError>),
    Settled(Settled),
}

#[derive(Debug)]
pub(crate) enum Settled {
    Restored,
    Restarted,
    NotRestarted(Box<StartError>),
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum RestoreDatabaseError {
    #[error(transparent)]
    Locate(#[from] LocateError),
    #[error("stop the Forge that failed to start")]
    Stop(#[source] StopError),
    #[error("restore the previous Forge's startup entry")]
    Autostart(#[source] AutostartError),
    #[error("take Forge's data folder to restore its database")]
    Lock(#[source] forge_store::WaitForDataError),
    #[error("put back the schema {schema} database the previous Forge used in {}", data.display())]
    RollBack {
        data: PathBuf,
        schema: usize,
        #[source]
        source: Box<forge_store::RollbackError>,
    },
    #[error("set aside the database in {} that the previous Forge never had", data.display())]
    Clear {
        data: PathBuf,
        #[source]
        source: Box<forge_store::RollbackError>,
    },
}

impl std::fmt::Display for PutBack {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotRestored(failures) => write!(
                f,
                "putting the previous version back also failed: {}",
                diagnostics::chain(failures)
            ),
            Self::DatabaseNotRestored(error) => write!(
                f,
                "the previous Forge is back in place but its database couldn't be put back, so it wasn't started: {}",
                diagnostics::chain(error)
            ),
            Self::Settled(settled) => settled.fmt(f),
        }
    }
}

impl std::fmt::Display for Settled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Restored => f.write_str("the previous version is back in place"),
            Self::Restarted => f.write_str("the previous Forge is back in place and running"),
            Self::NotRestarted(error) => write!(
                f,
                "the previous Forge is back in place but didn't start: {}",
                diagnostics::chain(error)
            ),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum IncomingSchemaError {
    #[error("run {} --schema-version", forge.display())]
    Probe {
        forge: PathBuf,
        #[source]
        source: sys::BoundedRunError,
    },
    #[error("{} --schema-version failed ({status})", forge.display())]
    ProbeFailed { forge: PathBuf, status: ExitStatus },
    #[error("read the storage version of {}", forge.display())]
    ProbeOutput {
        forge: PathBuf,
        #[source]
        source: serde_json::Error,
    },
}

#[cfg(unix)]
#[derive(Debug, thiserror::Error)]
pub(crate) enum UpgradeOnlineError {
    #[error(transparent)]
    Locate(#[from] LocateError),
    #[error("check whether Forge is running")]
    Running(#[source] service::RunningError),
    #[error("check whether Forge hands over to a new version")]
    Gateway(#[source] forge_http::upgrade::GatewayRecordError),
    #[error(transparent)]
    Incoming(#[from] IncomingSchemaError),
    #[error("start the async runtime")]
    Runtime(#[source] io::Error),
    #[error("hand Forge over to {}", forge.display())]
    Replace {
        forge: PathBuf,
        #[source]
        source: forge_http::upgrade::ReplaceError,
    },
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum InstallInWslError {
    #[error("make a staging folder")]
    Staging(#[source] io::Error),
    #[error(transparent)]
    Unpack(#[from] UnpackError),
    #[error("convert {} for WSL in {distro}", path.display())]
    Convert {
        distro: String,
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("wslpath failed in {distro} for {} ({status})", path.display())]
    ConvertFailed {
        distro: String,
        path: PathBuf,
        status: ExitStatus,
    },
    #[error("wslpath in {distro} printed a path that isn't UTF-8")]
    NotUtf8 {
        distro: String,
        #[source]
        source: std::string::FromUtf8Error,
    },
    #[error("run the installer in {distro} (WSL)")]
    Run {
        distro: String,
        #[source]
        source: io::Error,
    },
    #[error("installing in {distro} failed ({status})")]
    Failed { distro: String, status: ExitStatus },
    #[error("check for an ae that isn't Artisan's in {distro} (WSL)")]
    Check {
        distro: String,
        #[source]
        source: io::Error,
    },
    #[error("checking for an ae that isn't Artisan's in {distro} (WSL) failed ({status})")]
    CheckFailed { distro: String, status: ExitStatus },
    #[error(transparent)]
    Ask(#[from] AskError),
    #[error(
        "left ~/.local/bin/ae in {distro} (WSL) alone, so Forge wasn't installed there: the Editor starts Forge through that path"
    )]
    ForeignAeKept { distro: String },
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum InstallInWindowsError {
    #[error("this installer carries no Editor for Windows")]
    NotCarried,
    #[error(transparent)]
    Temp(#[from] WindowsTempError),
    #[error(transparent)]
    Unpack(#[from] UnpackError),
    #[error("convert {} for Windows", dir.display())]
    Convert {
        dir: PathBuf,
        #[source]
        source: RunError,
    },
    #[error("run the installer on Windows")]
    Run(#[source] io::Error),
    #[error("installing on Windows failed ({status})")]
    Failed { status: ExitStatus },
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum UpdateError {
    #[error("nothing is installed here; run `ae services install`")]
    NothingInstalled,
    #[error(transparent)]
    Installed(#[from] InstalledError),
    #[error(transparent)]
    Feed(#[from] RememberedFeedError),
    #[error(transparent)]
    Source(#[from] SourceError),
    #[error("start the async runtime")]
    Runtime(#[source] io::Error),
    #[error(transparent)]
    Resolve(#[from] ResolveError),
    #[error(transparent)]
    Ask(#[from] AskError),
    #[error(transparent)]
    PlaceAe(#[from] PlaceAeError),
    #[error(transparent)]
    HandOver(#[from] HandOverError),
    #[error(transparent)]
    Recover(#[from] RecoverError),
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum UninstallError {
    #[error("nothing was uninstalled, because remote desktop is still set up here")]
    Desktop(#[source] Box<crate::desktop::DesktopError>),
    #[error(transparent)]
    Ask(#[from] AskError),
    #[error(transparent)]
    Installed(#[from] InstalledError),
    #[error("check whether {} has data in {}", app.display_name(), path.display())]
    Data {
        app: App,
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("find {}'s data folder", app.display_name())]
    DataFolder {
        app: App,
        #[source]
        source: RootError,
    },
    #[error(
        "ae is what manages and uninstalls Forge and the Editor; uninstall them first, or together with ae"
    )]
    Orphans,
    #[error(transparent)]
    Remove(#[from] RemoveChosenError),
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum RemoveChosenError {
    #[error(transparent)]
    Lock(#[from] InstallLockError),
    #[error(transparent)]
    Installed(#[from] InstalledError),
    #[error("remove {}", app.display_name())]
    App {
        app: App,
        #[source]
        source: RemoveAppError,
    },
    #[error("remove the claude.ai browser profile")]
    BrowserProfile(#[source] RemoveBrowserProfileError),
    #[error(transparent)]
    Forget(#[from] ForgetRootError),
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum RemoveBrowserProfileError {
    #[error("find the claude.ai browser profile")]
    Locate(#[source] RootError),
    #[error(transparent)]
    Remove(#[from] RemoveError),
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum ForgetRootError {
    #[error("find the install folder")]
    Root(#[source] RootError),
    #[error("remove the install lock an earlier ae kept in the install folder")]
    LegacyLock(#[source] RemoveError),
    #[error(transparent)]
    RemoveDir(#[from] RemoveDirError),
    #[error("forget the install folder")]
    Forget(#[source] ChooseRootError),
}

#[derive(Debug, thiserror::Error)]
#[error("remove {}", path.display())]
pub(crate) struct RemoveDirError {
    path: PathBuf,
    #[source]
    source: io::Error,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum RemoveAppError {
    #[error(transparent)]
    Stop(#[from] StopError),
    #[error("stop Forge starting at login")]
    Autostart(#[source] AutostartError),
    #[cfg(target_os = "macos")]
    #[error(transparent)]
    Unload(#[from] service::UnloadAgentError),
    #[error(transparent)]
    Locate(#[from] LocateError),
    #[error("close the running Editor")]
    Close(#[source] platform::StopError),
    #[error(transparent)]
    Integration(#[from] RemoveEditorIntegrationError),
    #[error(transparent)]
    Path(#[from] RemoveFromPathError),
    #[error("remove the Settings → Apps entry")]
    Unregister(#[source] RunError),
    #[error("read {}", path.display())]
    Read {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error(transparent)]
    Remove(#[from] RemoveError),
    #[error(transparent)]
    RemoveDir(#[from] RemoveDirError),
    #[error(transparent)]
    Later(#[from] RemoveSelfLaterError),
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum RemoveSelfLaterError {
    #[error("find the install folder")]
    Root(#[source] RootError),
    #[error("find the default install folder")]
    Default(#[source] EnvPathError),
    #[error(transparent)]
    Spawn(#[from] SpawnError),
}

#[derive(Args, Default)]
pub(crate) struct InstallArgs {
    #[arg(long, value_name = "WHERE", value_parser = EditorPlace::parse, help = "Where the Editor goes: here, windows (from WSL), keep or none")]
    editor: Option<EditorPlace>,
    #[arg(long, value_name = "WHERE", value_parser = ForgePlace::parse, help = "Where Forge goes: here, wsl:<distro> (from Windows), keep or none")]
    forge: Option<ForgePlace>,
    #[arg(
        long,
        value_name = "VERSION",
        help = "Install this version instead of the newest (also how you go back)"
    )]
    version: Option<String>,
    #[arg(
        long,
        value_name = "SOURCE",
        help = "A release feed URL, a folder holding a release, or a local build"
    )]
    from: Option<String>,
    #[arg(
        long,
        value_name = "FOLDER",
        help = "The folder to install into instead of the default (first install only)"
    )]
    location: Option<PathBuf>,
    #[arg(
        long,
        short,
        help = "Don't ask to confirm the install (conflicts are still asked about in a terminal)"
    )]
    yes: bool,
    #[arg(
        long,
        value_enum,
        value_name = "CHOICE",
        help = "Set up remote desktop with Forge (asks for administrator rights once), or skip it"
    )]
    desktop: Option<crate::desktop::DesktopChoice>,
    #[arg(long, hide = true)]
    feed: Option<String>,
    #[arg(long, hide = true)]
    apply: bool,
    #[arg(long, hide = true, requires_all = ["apply","feed"], conflicts_with_all = ["from","version","location"])]
    automatic: Option<semver::Version>,
    #[arg(long, hide = true)]
    bundled_editor: Option<PathBuf>,
    #[arg(long, hide = true, requires = "bundled_editor")]
    bundled_editor_notices: Option<PathBuf>,
    #[arg(long, hide = true)]
    bundled_linux_ae: Option<PathBuf>,
    #[arg(long, hide = true, value_name = "PATH", requires = "replace_ae_found")]
    replace_ae: Option<PathBuf>,
    #[arg(long, hide = true, value_name = "WHAT", value_parser = platform::Found::parse, requires = "replace_ae")]
    replace_ae_found: Option<platform::Found>,
}

impl InstallArgs {
    fn carried(&self) -> Carried {
        Carried {
            editor: self
                .bundled_editor
                .as_ref()
                .map(|program| release::CarriedEditor {
                    program: program.clone(),
                    notices: self.bundled_editor_notices.clone(),
                }),
            linux_ae: self.bundled_linux_ae.clone(),
        }
    }

    fn agreed(&self) -> Option<platform::Consent> {
        Some(platform::Consent {
            path: self.replace_ae.clone()?,
            found: self.replace_ae_found.clone()?,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum EditorPlace {
    Here,
    Windows,
    Keep,
    Skip,
}

impl EditorPlace {
    fn parse(value: &str) -> Result<Self, String> {
        match value {
            "here" => Ok(Self::Here),
            "windows" => Ok(Self::Windows),
            "keep" => Ok(Self::Keep),
            "none" => Ok(Self::Skip),
            _ => Err("the Editor goes here, windows (from WSL), keep or none".to_owned()),
        }
    }

    const fn argument(&self) -> &'static str {
        match self {
            Self::Here => "here",
            Self::Windows => "windows",
            Self::Keep => "keep",
            Self::Skip => "none",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ForgePlace {
    Here,
    Wsl(String),
    Keep,
    Skip,
}

impl ForgePlace {
    fn parse(value: &str) -> Result<Self, String> {
        match value {
            "here" => Ok(Self::Here),
            "keep" => Ok(Self::Keep),
            "none" => Ok(Self::Skip),
            _ => match value.strip_prefix("wsl:") {
                Some(distro) if !distro.is_empty() => Ok(Self::Wsl(distro.to_owned())),
                _ => Err("Forge goes here, wsl:<distro> (from Windows), keep or none".to_owned()),
            },
        }
    }

    fn argument(&self) -> String {
        match self {
            Self::Here => "here".to_owned(),
            Self::Wsl(distro) => format!("wsl:{distro}"),
            Self::Keep => "keep".to_owned(),
            Self::Skip => "none".to_owned(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Origin {
    Feed(String),
    Local,
}

impl Origin {
    fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        let url = text
            .strip_prefix("https://")
            .or_else(|| text.strip_prefix("http://"));
        match url {
            _ if text == "local" => Some(Self::Local),
            Some(rest) if !rest.is_empty() && !text.contains(char::is_whitespace) => {
                Some(Self::Feed(text.to_owned()))
            }
            Some(_) | None => None,
        }
    }

    fn record(&self) -> String {
        match self {
            Self::Feed(url) => format!("{url}\n"),
            Self::Local => "local\n".to_owned(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EditorTarget {
    Here,
    Windows,
    Nowhere,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OpenEditor {
    Always,
    IfClosed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RunningEditor {
    Untouched,
    Closed,
}

const fn opens_editor(open: OpenEditor, running: RunningEditor, installed: bool) -> bool {
    matches!(running, RunningEditor::Closed) || (installed && matches!(open, OpenEditor::Always))
}

#[derive(Debug, PartialEq, Eq)]
struct Plan {
    editor: EditorTarget,
    open_editor: OpenEditor,
    forge_here: bool,
    distros: Vec<String>,
}

impl Plan {
    fn settle(
        editor_place: &EditorPlace,
        forge: &ForgePlace,
        release: &Release,
    ) -> Result<Self, InstalledError> {
        let editor = match editor_place {
            EditorPlace::Here => EditorTarget::Here,
            EditorPlace::Windows => EditorTarget::Windows,
            EditorPlace::Keep => {
                match (
                    installed(App::Editor)?.is_present(),
                    release.has(App::Editor, os()),
                ) {
                    (true, true) => EditorTarget::Here,
                    (true, false) => {
                        ui::info("This installer doesn't carry the Editor; yours stays as it is.");
                        EditorTarget::Nowhere
                    }
                    (false, _) => EditorTarget::Nowhere,
                }
            }
            EditorPlace::Skip => EditorTarget::Nowhere,
        };
        let open_editor = match editor_place {
            EditorPlace::Here => OpenEditor::Always,
            EditorPlace::Windows | EditorPlace::Keep | EditorPlace::Skip => OpenEditor::IfClosed,
        };
        let (forge_here, distros) = match forge {
            ForgePlace::Here => (true, Vec::new()),
            ForgePlace::Wsl(distro) => (false, vec![distro.clone()]),
            ForgePlace::Keep => (installed(App::Forge)?.is_present(), kept_in_wsl()),
            ForgePlace::Skip => (false, Vec::new()),
        };
        Ok(Self {
            editor,
            open_editor,
            forge_here,
            distros,
        })
    }

    fn check(&self, release: &Release, version: &str) -> Result<(), InstallError> {
        let missing = |app: App, system: &'static str| InstallError::Missing {
            app,
            version: version.to_owned(),
            system,
        };
        if self.forge_here && !release.has(App::Forge, os()) {
            return Err(missing(App::Forge, os()));
        }
        if self.editor == EditorTarget::Here && !release.has(App::Editor, os()) {
            return Err(missing(App::Editor, os()));
        }
        if self.editor == EditorTarget::Windows && !release.has(App::Editor, "windows") {
            return Err(missing(App::Editor, "windows"));
        }
        if !self.distros.is_empty() && !release.has(App::Forge, "linux") {
            return Err(missing(App::Forge, "WSL"));
        }
        Ok(())
    }

    fn here(&self) -> Vec<App> {
        let mut apps = Vec::new();
        if self.forge_here {
            apps.push(App::Forge);
        }
        apps.push(App::Ae);
        if self.editor == EditorTarget::Here {
            apps.push(App::Editor);
        }
        apps
    }

    fn summary(&self, version: &str, root: &Path) -> Result<Vec<String>, InstalledError> {
        let mut lines = Vec::new();
        for app in self.here() {
            lines.push(summary_line(
                app,
                &installed(app)?,
                version,
                &app.install_dir_under(root)
                    .map_err(|source| InstalledError::Locate {
                        app,
                        source: RootError::Default(source),
                    })?
                    .display()
                    .to_string(),
            ));
        }
        for distro in &self.distros {
            lines.push(format!("Forge    {version} → {distro} (WSL), with ae"));
        }
        if self.editor == EditorTarget::Windows {
            lines.push(format!("Editor   {version} → Windows, with ae"));
        }
        Ok(lines)
    }
}

fn kept_in_wsl() -> Vec<String> {
    if !cfg!(windows) {
        return Vec::new();
    }
    match wsl::distros_with_forge() {
        Ok(distros) => distros,
        Err(error) => {
            ui::warning(format!(
                "Couldn't look for Forge in WSL: {}",
                diagnostics::chain(&error)
            ));
            Vec::new()
        }
    }
}

#[cfg(unix)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ForgeUpgrade {
    Online,
    Restart,
}

#[cfg(unix)]
fn forge_upgrade(
    hands_over: bool,
    database: Option<StorageVersion>,
    incoming: StorageVersion,
) -> ForgeUpgrade {
    match database {
        Some(database) if hands_over && database == incoming => ForgeUpgrade::Online,
        Some(_) | None => ForgeUpgrade::Restart,
    }
}

const LICENSE: &str = include_str!("../../../LICENSE.md");

const fn os() -> &'static str {
    std::env::consts::OS
}

const fn this_machine() -> &'static str {
    if cfg!(windows) {
        "this PC"
    } else {
        "this machine"
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Installed {
    Absent,
    Present(InstalledVersion),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum InstalledVersion {
    Known(String),
    Missing,
    Unreadable { path: PathBuf, kind: io::ErrorKind },
}

impl Installed {
    pub(crate) const fn is_present(&self) -> bool {
        match self {
            Self::Absent => false,
            Self::Present(_) => true,
        }
    }
}

impl std::fmt::Display for InstalledVersion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Known(version) => f.write_str(version),
            Self::Missing | Self::Unreadable { .. } => f.write_str("unknown version"),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum InstalledError {
    #[error("find where {} is installed", app.display_name())]
    Locate {
        app: App,
        #[source]
        source: RootError,
    },
    #[error("check whether {} is installed at {}", app.display_name(), path.display())]
    Binary {
        app: App,
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

pub(crate) fn installed(app: App) -> Result<Installed, InstalledError> {
    let locate = |source| InstalledError::Locate { app, source };
    let binary = app.binary().map_err(locate)?;
    match std::fs::metadata(&binary) {
        Ok(metadata) if metadata.is_file() => {}
        Ok(_not_a_file) => return Ok(Installed::Absent),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Installed::Absent),
        Err(source) => {
            return Err(InstalledError::Binary {
                app,
                path: binary,
                source,
            });
        }
    }
    let path = app.dir().map_err(locate)?.join("version");
    match std::fs::read_to_string(&path) {
        Ok(version) => Ok(Installed::Present(InstalledVersion::Known(
            version.trim().to_owned(),
        ))),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            Ok(Installed::Present(InstalledVersion::Missing))
        }
        Err(error) => Ok(Installed::Present(InstalledVersion::Unreadable {
            path,
            kind: error.kind(),
        })),
    }
}

fn resolve(
    runtime: &tokio::runtime::Runtime,
    source: &Source,
    carried: Carried,
) -> Result<Release, ResolveError> {
    if matches!(source, Source::Bundled) {
        return runtime.block_on(release::resolve(source, carried, release::LIMITS));
    }
    let release = ui::task("Checking the release", "Checked the release", || {
        runtime.block_on(release::resolve(source, carried, release::LIMITS))
    })?;
    if release.is_local() {
        ui::info(format!(
            "Installing a local build from {} (not signed)",
            source.argument()
        ));
    }
    Ok(release)
}

fn relocation(location: &Path) -> Result<Option<PathBuf>, InstallError> {
    let location = std::path::absolute(location).map_err(|source| InstallError::Location {
        path: location.to_owned(),
        source,
    })?;
    let current = artisan_paths::root().map_err(InstallError::Root)?;
    if location == current {
        return Ok(None);
    }
    for app in App::ALL {
        if installed(app)?.is_present() {
            return Err(InstallError::AlreadyInstalled { root: current });
        }
    }
    Ok(Some(location))
}

fn install_lock_path(default_root: &Path) -> PathBuf {
    let mut name = default_root
        .file_name()
        .expect("invariant: the default install folder has a name")
        .to_owned();
    name.push(".install.lock");
    default_root.with_file_name(name)
}

fn install_lock() -> Result<Installing, InstallLockError> {
    let path =
        install_lock_path(&artisan_paths::default_root().map_err(InstallLockError::Default)?);
    let parent = path
        .parent()
        .expect("invariant: the install lock sits beside the default install folder");
    std::fs::create_dir_all(parent).map_err(|source| InstallLockError::Create {
        path: parent.to_owned(),
        source,
    })?;
    let lock = |source| InstallLockError::Lock {
        path: path.clone(),
        source,
    };
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&path)
        .map_err(lock)?;
    match file.try_lock() {
        Ok(()) => {}
        Err(std::fs::TryLockError::WouldBlock) => {
            ui::info("Waiting for another installer to finish");
            file.lock().map_err(lock)?;
        }
        Err(std::fs::TryLockError::Error(error)) => return Err(lock(error)),
    }
    Ok(Installing { _lock: file })
}

struct Installing {
    _lock: std::fs::File,
}

fn interrupted_apps() -> Result<Vec<(App, PathBuf)>, RecoverError> {
    let mut interrupted = Vec::new();
    for app in App::ALL {
        let dirs =
            std::collections::BTreeSet::from([paths::legacy_dir(app)?, paths::install_dir(app)?]);
        for dir in dirs {
            if swap::interrupted(&dir).map_err(|source| RecoverError::Interrupted {
                app,
                journal: swap::journal(&dir),
                source: Box::new(source.into()),
            })? {
                interrupted.push((app, dir));
            }
        }
    }
    Ok(interrupted)
}

pub(crate) fn recover_interrupted() -> Result<(), RecoverError> {
    if interrupted_apps()?.is_empty() {
        return Ok(());
    }
    let installing = install_lock()?;
    recover_holding(&installing)
}

fn recover_holding(_installing: &Installing) -> Result<(), RecoverError> {
    for (app, dir) in interrupted_apps()? {
        recover_app(app, &dir).map_err(|source| RecoverError::Interrupted {
            app,
            journal: swap::journal(&dir),
            source: Box::new(source),
        })?;
    }
    Ok(())
}

fn recover_app(app: App, dir: &Path) -> Result<(), RecoverFailure> {
    let Some(pending) = swap::pending::<Before>(dir)? else {
        return Ok(());
    };
    let progress = ui::Progress::spinner(format!(
        "Finishing an interrupted install of {}",
        app.display_name()
    ));
    let recovered = recover_pending(pending, &progress);
    match &recovered {
        Ok(settled) => progress.done(format!(
            "Put back the {} files an interrupted install left half replaced; {settled}",
            app.display_name()
        )),
        Err(error) => progress.fail(diagnostics::chain(error)),
    }
    recovered.map(drop)
}

fn recover_pending(
    pending: swap::Pending<Before>,
    progress: &ui::Progress,
) -> Result<Settled, RecoverFailure> {
    match pending.before() {
        Before::Forge { .. } | Before::RelocatedForge { .. } => {
            progress.message("Stopping the Forge the interrupted install started");
            service::prepare_bootstrap_stop().map_err(RecoverFailure::PrepareStop)?;
            service::stop().map_err(RecoverFailure::Stop)?;
        }
        Before::Files => {}
    }
    let undone = pending.put_back()?;
    let (settled, forgotten) = settle(undone, progress).map_err(RecoverFailure::Database)?;
    forgotten.map_err(RecoverFailure::Settle)?;
    Ok(settled)
}

fn staging_in(dir: &Path, prefix: &str) -> Result<tempfile::TempDir, StagingError> {
    std::fs::create_dir_all(dir).map_err(|source| StagingError::Create {
        path: dir.to_owned(),
        source,
    })?;
    tempfile::Builder::new()
        .prefix(prefix)
        .tempdir_in(dir)
        .map_err(|source| StagingError::Temp {
            path: dir.to_owned(),
            source,
        })
}

pub(crate) fn install(args: &InstallArgs) -> Result<(), InstallError> {
    if let Some(version) = &args.automatic {
        return Ok(automatic::apply(args, version)?);
    }
    if !args.apply {
        ui::intro("Artisan installer");
    }
    if args.editor == Some(EditorPlace::Windows) && !platform::in_wsl() {
        return Err(InstallError::EditorWindowsOutsideWsl);
    }
    if matches!(args.forge, Some(ForgePlace::Wsl(_))) && !cfg!(windows) {
        return Err(InstallError::ForgeWslOffWindows);
    }
    recover_interrupted()?;
    let source = Source::new(args.from.as_deref(), args.version.as_deref(), args.apply)?;
    let runtime = tokio::runtime::Runtime::new().map_err(InstallError::Runtime)?;
    let release = resolve(&runtime, &source, args.carried())?;
    let version = release.version(os())?;
    let relocated = match &args.location {
        Some(location) => relocation(location)?,
        None => None,
    };
    let root = match &relocated {
        Some(root) => root.clone(),
        None => artisan_paths::root().map_err(InstallError::Root)?,
    };

    let editor = match &args.editor {
        Some(place) => place.clone(),
        None if args.apply => {
            return Err(ui::needs_flag("where the Editor goes", "--editor").into());
        }
        None => choose_editor(&release, &version)?,
    };
    let forge = match &args.forge {
        Some(place) => place.clone(),
        None if args.apply => return Err(ui::needs_flag("where Forge goes", "--forge").into()),
        None => choose_forge(&release, &version)?,
    };
    let plan = Plan::settle(&editor, &forge, &release)?;
    plan.check(&release, &version)?;

    if !args.apply {
        ui::note("Install", plan.summary(&version, &root)?.join("\n"));
        if !args.yes && ui::interactive() && !confirmed("Install?")? {
            ui::outro("Nothing was installed.");
            return Ok(());
        }
    }
    let Some(placement) = place_ae(args.yes, args.apply, args.agreed().as_ref())? else {
        ui::outro("Nothing was installed.");
        return Ok(());
    };
    if let Some(root) = &relocated {
        artisan_paths::choose_root(root).map_err(|source| InstallError::ChooseRoot {
            root: root.clone(),
            source,
        })?;
    }

    if let Release::Feed(feed) = &release {
        if args.apply {
            return Err(InstallError::FeedApply);
        }
        let forwarded = Forwarded::Manual {
            yes: args.yes,
            replace_ae: placement.agreed,
        };
        hand_over(&runtime, feed, &editor, &forge, &forwarded)?;
    } else {
        let origin = match args.feed.as_deref() {
            Some(feed) => Origin::parse(feed).ok_or_else(|| InstallError::NotAFeed {
                feed: feed.to_owned(),
            })?,
            None => source
                .update_feed()
                .map_or(Origin::Local, |feed| Origin::Feed(feed.to_owned())),
        };
        apply(
            &release,
            &source,
            &origin,
            &plan,
            args.yes,
            &placement.replaceable,
        )?;
    }
    conclude(args, &plan);
    Ok(())
}

fn conclude(args: &InstallArgs, plan: &Plan) {
    let editor_somewhere = plan.editor != EditorTarget::Nowhere;
    let forge_somewhere = plan.forge_here || !plan.distros.is_empty();
    if plan.forge_here && (!args.apply || args.desktop.is_some()) {
        crate::desktop::after_install(
            args.desktop,
            if args.apply || args.yes || !ui::interactive() {
                crate::desktop::Person::Absent
            } else {
                crate::desktop::Person::Asked
            },
        );
    }
    if forge_somewhere && !args.apply {
        crate::firewall::run_after_install();
    }
    let headless_here = plan.forge_here && !editor_somewhere;
    if headless_here && !args.apply && !args.yes && ui::interactive() {
        crate::account::after_install();
    }
    ui::outro(if editor_somewhere && forge_somewhere {
        "Done. Pair the Editor with Forge from its Home screen."
    } else if forge_somewhere {
        "Done. `ae account` shows whether this computer is paired."
    } else {
        "Done."
    });
}

fn confirmed(question: &str) -> Result<bool, AskError> {
    cliclack::confirm(question)
        .initial_value(true)
        .interact()
        .map_err(ui::prompt_error)
}

struct AePlacement {
    replaceable: platform::Replaceable,
    agreed: Option<platform::Consent>,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum PlaceAeError {
    #[error("look for an `ae` that isn't Artisan's")]
    Existing(#[from] platform::ExistingAeError),
    #[error(transparent)]
    Ask(#[from] AskError),
}

fn place_ae(
    yes: bool,
    apply: bool,
    agreed: Option<&platform::Consent>,
) -> Result<Option<AePlacement>, PlaceAeError> {
    let (file, replaceable) = match platform::existing_ae()? {
        platform::ExistingAe::Artisans(replaceable) => {
            return Ok(Some(AePlacement {
                replaceable,
                agreed: None,
            }));
        }
        platform::ExistingAe::Foreign { path, replaceable } => (path, replaceable),
    };
    let found = replaceable.consent(&file);
    let replace = if agreed == Some(&found) {
        true
    } else if ui::interactive() && !apply {
        confirmed(&format!(
            "{} is a file that isn't Artisan's. Replace it with Artisan's `ae`?",
            file.display()
        ))?
    } else if yes {
        true
    } else {
        return Err(
            ui::needs_flag(&format!("whether to replace {}", file.display()), "--yes").into(),
        );
    };
    Ok(replace.then_some(AePlacement {
        replaceable,
        agreed: Some(found),
    }))
}

#[derive(Debug)]
enum Forwarded {
    Manual {
        yes: bool,
        replace_ae: Option<platform::Consent>,
    },
    Automatic {
        version: semver::Version,
    },
}

impl Forwarded {
    fn arguments(&self) -> Vec<std::ffi::OsString> {
        let mut arguments = Vec::new();
        let (yes, replace_ae) = match self {
            Self::Automatic { version } => {
                return vec!["--automatic".into(), version.to_string().into()];
            }
            Self::Manual { yes, replace_ae } => (*yes, replace_ae),
        };
        if yes {
            arguments.push("--yes".into());
        }
        if let Some(consent) = replace_ae {
            arguments.push("--replace-ae".into());
            arguments.push(consent.path.clone().into_os_string());
            arguments.push("--replace-ae-found".into());
            arguments.push(consent.found.argument().into());
        }
        arguments
    }
}

fn apply(
    release: &Release,
    source: &Source,
    origin: &Origin,
    plan: &Plan,
    yes: bool,
    replaceable: &platform::Replaceable,
) -> Result<(), ApplyError> {
    let mut editor = RunningEditor::Untouched;
    let applied = apply_all(release, source, origin, plan, yes, replaceable, &mut editor);
    if plan.editor == EditorTarget::Here && opens_editor(plan.open_editor, editor, applied.is_ok())
    {
        match platform::launch_editor() {
            Ok(()) => ui::success("Opened the Editor"),
            Err(error) => ui::warning(format!(
                "Couldn't open the Editor: {}",
                diagnostics::chain(&error)
            )),
        }
    }
    applied
}

fn apply_all(
    release: &Release,
    source: &Source,
    origin: &Origin,
    plan: &Plan,
    yes: bool,
    replaceable: &platform::Replaceable,
    editor: &mut RunningEditor,
) -> Result<(), ApplyError> {
    let installing = install_lock()?;
    recover_holding(&installing)?;
    artisan_paths::migrate_location().map_err(ApplyError::Location)?;
    let here = plan.here();
    let earlier = legacy::migrate(&here)?;
    install_here(release, origin, &here, Mode::Manual(replaceable), editor)?;
    earlier.retire().map_err(ApplyError::Retire)?;
    for distro in &plan.distros {
        install_in_wsl(release, source, origin, distro, yes)?;
    }
    if plan.editor == EditorTarget::Windows {
        install_in_windows(release, source)?;
    }
    Ok(())
}

fn hand_over(
    runtime: &tokio::runtime::Runtime,
    feed: &Feed,
    editor: &EditorPlace,
    forge: &ForgePlace,
    forwarded: &Forwarded,
) -> Result<(), HandOverError> {
    let remembered: Vec<&str> = feed
        .install_origin()
        .map_or_default(|url| vec!["--feed", url]);
    let mut editor = editor.clone();
    if editor == EditorPlace::Windows {
        let (staging, windows_folder) = windows_temp()?;
        let carrier = runtime.block_on(feed.fetch_carrier("windows", staging.path()))?;
        ui::step("Installing the Editor on Windows");
        let status = std::process::Command::new(&carrier)
            .args(["--install", "--editor", "here", "--forge", "none"])
            .args(&remembered)
            .current_dir("/mnt/c")
            .status()
            .map_err(|source| HandOverError::Run {
                program: PathBuf::from(windows_folder),
                source,
            })?;
        if !status.success() {
            return Err(HandOverError::WindowsFailed {
                version: feed.version().to_owned(),
                status,
            });
        }
        editor = EditorPlace::Skip;
    }
    let staging = staging_in(&paths::dir(App::Ae)?, ".installer-")?;
    let carrier = runtime.block_on(feed.fetch_carrier(os(), staging.path()))?;
    feed.write_signed(staging.path())?;
    let mut command = std::process::Command::new(&carrier);
    command.env(release::SIGNED_RELEASE, staging.path());
    if cfg!(windows) {
        command.arg("--install");
    } else {
        command.args(["install", "--apply"]);
    }
    if feed.ships_editor_apart(os()) && editor_goes_here(&editor)? {
        let editor = runtime.block_on(feed.fetch_editor(os(), staging.path()))?;
        command.arg("--bundled-editor").arg(editor);
    }
    #[cfg(windows)]
    if matches!(forwarded, Forwarded::Automatic { .. }) {
        use std::os::windows::process::CommandExt as _;
        command.creation_flags(0x0800_0000);
    }
    let status = command
        .args(["--editor", editor.argument()])
        .args(["--forge", &forge.argument()])
        .args(&remembered)
        .args(forwarded.arguments())
        .status()
        .map_err(|source| HandOverError::Run {
            program: carrier.clone(),
            source,
        })?;
    if !status.success() {
        return Err(HandOverError::Failed {
            version: feed.version().to_owned(),
            status,
        });
    }
    Ok(())
}

fn editor_goes_here(editor: &EditorPlace) -> Result<bool, InstalledError> {
    Ok(match editor {
        EditorPlace::Here => true,
        EditorPlace::Keep => installed(App::Editor)?.is_present(),
        EditorPlace::Windows | EditorPlace::Skip => false,
    })
}

fn windows_temp() -> Result<(tempfile::TempDir, String), WindowsTempError> {
    let temp = std::process::Command::new("cmd.exe")
        .args(["/d", "/c", "echo %TEMP%"])
        .current_dir("/mnt/c")
        .output()
        .map_err(WindowsTempError::Cmd)?;
    let temp = String::from_utf8_lossy(&temp.stdout).trim().to_owned();
    let folder = PathBuf::from(
        sys::output("wslpath", &["-a", "-u", &temp])
            .map_err(WindowsTempError::Convert)?
            .trim(),
    );
    let staging = tempfile::Builder::new()
        .prefix("artisan-install-")
        .tempdir_in(&folder)
        .map_err(|source| WindowsTempError::Temp {
            path: folder.clone(),
            source,
        })?;
    let windows_folder = sys::output("wslpath", &["-a", "-w", &staging.path().to_string_lossy()])
        .map_err(WindowsTempError::Convert)?
        .trim()
        .to_owned();
    Ok((staging, windows_folder))
}

fn origin_file() -> Result<PathBuf, LocateError> {
    Ok(paths::dir(App::Ae)?.join(ORIGIN_FILE))
}

fn remembered_origin() -> Result<Origin, RememberedFeedError> {
    let path = origin_file()?;
    match std::fs::read_to_string(&path) {
        Ok(text) => match Origin::parse(&text) {
            Some(Origin::Feed(url)) if url.starts_with(release::RELEASES) => {
                Ok(Origin::Feed(release::DEFAULT_FEED.to_owned()))
            }
            Some(origin) => Ok(origin),
            None => Err(RememberedFeedError::Unparseable {
                path,
                text: text.trim().to_owned(),
            }),
        },
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            Ok(Origin::Feed(release::DEFAULT_FEED.to_owned()))
        }
        Err(source) => Err(RememberedFeedError::Read { path, source }),
    }
}

fn remembered_feed() -> Result<String, RememberedFeedError> {
    match remembered_origin()? {
        Origin::Feed(url) => Ok(url),
        Origin::Local => Err(RememberedFeedError::Local),
    }
}

pub(crate) fn install_editor() -> Result<(), InstallEditorError> {
    Ok(install(&InstallArgs {
        editor: Some(EditorPlace::Here),
        forge: Some(ForgePlace::Skip),
        from: Some(remembered_feed()?),
        yes: true,
        ..InstallArgs::default()
    })?)
}

fn summary_line(app: App, current: &Installed, version: &str, place: &str) -> String {
    let name = match app {
        App::Ae => "ae",
        App::Forge => "Forge",
        App::Editor => "Editor",
    };
    let change = match current {
        Installed::Present(InstalledVersion::Known(old)) if old == version => {
            format!("{version} (reinstall)")
        }
        Installed::Present(old) => format!("{old} → {version}"),
        Installed::Absent => version.to_owned(),
    };
    format!("{name:<8} {change} → {place}")
}

fn version_hint(app: App, version: &str) -> Result<String, InstalledError> {
    Ok(match installed(app)? {
        Installed::Present(InstalledVersion::Known(old)) if old == version => {
            format!("{old} installed")
        }
        Installed::Present(old) => format!("{old} installed, updates to {version}"),
        Installed::Absent => String::new(),
    })
}

fn choose_editor(release: &Release, version: &str) -> Result<EditorPlace, InstallError> {
    let wsl = platform::in_wsl();
    let mut options = Vec::new();
    if wsl && release.has(App::Editor, "windows") {
        options.push((EditorPlace::Windows, "On Windows".to_owned(), String::new()));
    }
    if platform::has_desktop() && release.has(App::Editor, os()) {
        let label = if wsl {
            match std::env::var_os("WSL_DISTRO_NAME") {
                Some(distro) => format!("In {} (WSL)", distro.to_string_lossy()),
                None => "In WSL".to_owned(),
            }
        } else {
            format!("On {}", this_machine())
        };
        options.push((
            EditorPlace::Here,
            label,
            version_hint(App::Editor, version)?,
        ));
    }
    options.push((EditorPlace::Skip, "Don't install".to_owned(), String::new()));
    let default = options[0].0.clone();
    if !ui::interactive() || options.len() == 1 {
        return Ok(default);
    }
    Ok(cliclack::select("Editor")
        .items(&options)
        .initial_value(default)
        .interact()
        .map_err(ui::prompt_error)?)
}

fn choose_forge(release: &Release, version: &str) -> Result<ForgePlace, InstallError> {
    let mut options = Vec::new();
    if release.has(App::Forge, os()) {
        options.push((
            ForgePlace::Here,
            format!("On {}", this_machine()),
            version_hint(App::Forge, version)?,
        ));
    }
    if cfg!(windows) && release.has(App::Forge, "linux") && ui::interactive() {
        match wsl::distros() {
            Ok(distros) => {
                for distro in distros {
                    options.push((
                        ForgePlace::Wsl(distro.clone()),
                        format!("In {distro} (WSL)"),
                        String::new(),
                    ));
                }
            }
            Err(error) => ui::warning(format!(
                "Couldn't list WSL distributions: {}",
                diagnostics::chain(&error)
            )),
        }
    }
    options.push((ForgePlace::Skip, "Don't install".to_owned(), String::new()));
    let default = options[0].0.clone();
    if !ui::interactive() || options.len() == 1 {
        return Ok(default);
    }
    Ok(cliclack::select("Forge")
        .items(&options)
        .initial_value(default)
        .interact()
        .map_err(ui::prompt_error)?)
}

fn incoming_schema(forge: &Path) -> Result<StorageVersion, IncomingSchemaError> {
    let output = sys::output_within(
        std::process::Command::new(forge).arg("--schema-version"),
        SCHEMA_PROBE_DEADLINE,
    )
    .map_err(|source| IncomingSchemaError::Probe {
        forge: forge.to_owned(),
        source,
    })?;
    if !output.status.success() {
        return Err(IncomingSchemaError::ProbeFailed {
            forge: forge.to_owned(),
            status: output.status,
        });
    }
    serde_json::from_slice(&output.stdout).map_err(|source| IncomingSchemaError::ProbeOutput {
        forge: forge.to_owned(),
        source,
    })
}

fn copy_database_ahead(
    stored: StoredBefore,
    incoming: &Path,
    progress: &ui::Progress,
) -> Result<Option<forge_store::HeldCopy>, InstallAppError> {
    let StoredBefore::Schema(stored) = stored else {
        return Ok(None);
    };
    if !service::is_running().map_err(InstallAppError::Running)? {
        return Ok(None);
    }
    match incoming_schema(&incoming.join(App::Forge.binary_name())) {
        Ok(version) if version.schema > stored => {}
        Ok(_same_or_older) => return Ok(None),
        Err(error) => {
            ui::warning(format!(
                "Couldn't tell whether this version changes Forge's database: {}",
                diagnostics::chain(&error)
            ));
            return Ok(None);
        }
    }
    progress.message("Copying Forge's database while Forge keeps running");
    let data = paths::data(App::Forge)?;
    match forge_store::admin::copy_ahead_of_upgrade(&data, stored) {
        Ok(forge_store::CopiedAhead::Held(copy)) => Ok(Some(copy)),
        Ok(forge_store::CopiedAhead::Unneeded) => Ok(None),
        Err(error) if error.is_bad_timing() => {
            ui::warning(format!(
                "Forge stays down longer during this upgrade, because its database couldn't be copied while it ran: {}",
                diagnostics::chain(&error)
            ));
            Ok(None)
        }
        Err(source) => Err(InstallAppError::CopyDatabase {
            data,
            source: Box::new(source),
        }),
    }
}

#[cfg(unix)]
fn upgrade_forge_online(
    incoming: &Path,
    database: Option<StorageVersion>,
    progress: &ui::Progress,
) -> Result<bool, UpgradeOnlineError> {
    let data = paths::data(App::Forge)?;
    let hands_over = forge_http::upgrade::gateway(&data)
        .map_err(UpgradeOnlineError::Gateway)?
        .is_some()
        && service::is_running().map_err(UpgradeOnlineError::Running)?;
    if !hands_over {
        return Ok(false);
    }
    let forge = incoming.join(App::Forge.binary_name());
    match forge_upgrade(hands_over, database, incoming_schema(&forge)?) {
        ForgeUpgrade::Online => {
            progress.message("Checking replacement Forge and handing over new work");
            tokio::runtime::Runtime::new()
                .map_err(UpgradeOnlineError::Runtime)?
                .block_on(forge_http::upgrade::replace(&data, &forge))
                .map_err(|source| UpgradeOnlineError::Replace { forge, source })?;
            Ok(true)
        }
        ForgeUpgrade::Restart => {
            progress.message("Forge's database changes in this version; restarting Forge");
            Ok(false)
        }
    }
}

#[derive(Clone, Copy)]
enum Mode<'a> {
    Manual(&'a platform::Replaceable),
    Automatic,
}

#[derive(Clone, Copy)]
enum Activation {
    Files,
    #[cfg(unix)]
    Online,
    Restart(StoredBefore),
}

fn install_here(
    release: &Release,
    origin: &Origin,
    apps: &[App],
    mode: Mode<'_>,
    editor: &mut RunningEditor,
) -> Result<(), InstallHereError> {
    let version = release.version(os())?;
    for app in apps {
        install_app(release, origin, *app, &version, mode, editor).map_err(|source| {
            InstallHereError::App {
                app: *app,
                version: version.clone(),
                source: Box::new(source),
            }
        })?;
    }
    Ok(())
}

fn install_app(
    release: &Release,
    origin: &Origin,
    app: App,
    version: &str,
    mode: Mode<'_>,
    editor: &mut RunningEditor,
) -> Result<(), InstallAppError> {
    let dir = match mode {
        Mode::Manual(_) => paths::install_dir(app)?,
        Mode::Automatic => paths::dir(app)?,
    };
    std::fs::create_dir_all(&dir).map_err(|source| InstallAppError::CreateDir {
        path: dir.clone(),
        source,
    })?;
    clear_leftovers(&dir)?;
    let incoming = staging_in(&dir, ".incoming-")?;
    release.unpack(app, os(), incoming.path())?;
    #[cfg(target_os = "macos")]
    if app == App::Editor && matches!(release, Release::Bundled(_)) {
        platform::sign_editor(&incoming.path().join(app.binary_name()))?;
    }

    let progress = ui::Progress::spinner(format!("Installing {} {version}", app.display_name()));
    if matches!(mode, Mode::Manual(_))
        && app == App::Editor
        && platform::close_processes(&[paths::binary(app)?, paths::launcher(app)?])
            .map_err(InstallAppError::Close)?
            > 0
    {
        *editor = RunningEditor::Closed;
        progress.message("Closed the running Editor");
    }
    match put_in_place(origin, app, version, &dir, incoming.path(), mode, &progress) {
        Ok(message) => {
            let legacy = paths::legacy_dir(app)?;
            if matches!(mode, Mode::Manual(_)) && legacy != dir {
                remove_legacy_files(app, &legacy).map_err(InstallAppError::Retire)?;
            }
            progress.done(message);
            Ok(())
        }
        Err(error) => {
            progress.fail(diagnostics::chain(&error));
            Err(error)
        }
    }
}

fn put_in_place(
    origin: &Origin,
    app: App,
    version: &str,
    dir: &Path,
    incoming: &Path,
    mode: Mode<'_>,
    progress: &ui::Progress,
) -> Result<String, InstallAppError> {
    let binary = paths::binary(app)?;
    let relocated = binary.parent() != Some(dir);
    let database = match app {
        App::Forge
            if matches!(mode, Mode::Automatic)
                && !service::is_running().map_err(InstallAppError::Running)? =>
        {
            None
        }
        App::Forge => {
            let data = paths::data(App::Forge)?;
            Some(
                forge_store::admin::storage_version(&data).map_err(|source| {
                    InstallAppError::DatabaseVersion {
                        data: data.clone(),
                        source,
                    }
                })?,
            )
        }
        App::Editor | App::Ae => None,
    };
    describe_incoming(origin, app, version, incoming)?;
    let previous = previous(&binary)?;
    let activation = match database {
        #[cfg(unix)]
        Some(database) if !relocated && upgrade_forge_online(incoming, database, progress)? => {
            Activation::Online
        }
        Some(database) => Activation::Restart(StoredBefore::of(database)),
        None => Activation::Files,
    };
    let waits_for_idle =
        matches!(mode, Mode::Automatic) && matches!(activation, Activation::Restart(_));
    if waits_for_idle {
        drop(paused()?);
    }
    let copied = match activation {
        Activation::Restart(stored) => copy_database_ahead(stored, incoming, progress)?,
        Activation::Files => None,
        #[cfg(unix)]
        Activation::Online => None,
    };
    let _pause = if waits_for_idle {
        Some(paused()?)
    } else {
        None
    };
    let before = match activation {
        Activation::Restart(database) if relocated && matches!(previous, Previous::Installed) => {
            Before::RelocatedForge { database }
        }
        Activation::Restart(database) => Before::Forge { database },
        Activation::Files => Before::Files,
        #[cfg(unix)]
        Activation::Online => Before::Files,
    };
    if matches!(activation, Activation::Restart(_)) {
        stop_replaced_forge(mode, progress)?;
    }
    let replaced = match replace(dir, incoming, retired(app), before) {
        Ok(replaced) => replaced,
        Err(Unreplaced::Undone { failed, undone }) => {
            drop(copied);
            return Err(put_back((*failed).into(), undone, progress));
        }
        Err(Unreplaced::Broken { failed, restore }) => {
            return Err(ReplaceError::Restore { failed, restore }.into());
        }
    };
    let finished = finish(app, version, activation, mode, progress);
    drop(copied);
    match finished {
        Ok(message) => {
            replaced.keep().map_err(InstallAppError::Settle)?;
            Ok(message)
        }
        #[cfg(unix)]
        Err(failed) if matches!(activation, Activation::Online) => Err(match replaced.keep() {
            Ok(()) => failed,
            Err(settle) => InstallAppError::Unsettled {
                failed: Box::new(failed),
                settle,
            },
        }),
        Err(failed) => {
            progress.message("Putting the previous version back");
            let failed = match replaced.undo() {
                Ok(undone) => put_back(failed, undone, progress),
                Err(failures) => InstallAppError::PutBack {
                    failed: Box::new(failed),
                    outcome: PutBack::NotRestored(Box::new(failures)),
                },
            };
            Err(withdrawn(previous, app, failed))
        }
    }
}

fn describe_incoming(
    origin: &Origin,
    app: App,
    version: &str,
    incoming: &Path,
) -> Result<(), InstallAppError> {
    write_beside(incoming, "LICENSE.md", LICENSE)?;
    if let Some(notices) = crate::bundle::notices(app) {
        let path = incoming.join("NOTICES.txt");
        notices
            .write(&path)
            .map_err(|source| InstallAppError::Notices { path, source })?;
    }
    write_beside(incoming, ORIGIN_FILE, &origin.record())?;
    write_beside(incoming, "version", &format!("{version}\n"))
}

fn stop_replaced_forge(mode: Mode<'_>, progress: &ui::Progress) -> Result<(), InstallAppError> {
    progress.message("Stopping Forge");
    match mode {
        Mode::Manual(_) => service::prepare_bootstrap_stop(),
        Mode::Automatic => service::prepare_automatic_stop(),
    }
    .map_err(InstallAppError::PrepareStop)?;
    service::stop()?;
    Ok(())
}

fn paused() -> Result<std::fs::File, InstallAppError> {
    forge_runs::maintenance::pause_if_idle(&paths::data(App::Forge)?)?.ok_or(InstallAppError::Busy)
}

fn previous(binary: &Path) -> Result<Previous, InstallAppError> {
    match binary.symlink_metadata() {
        Ok(_) => Ok(Previous::Installed),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Previous::Nothing),
        Err(source) => Err(InstallAppError::Existing {
            path: binary.to_owned(),
            source,
        }),
    }
}

fn withdrawn(previous: Previous, app: App, failed: InstallAppError) -> InstallAppError {
    match previous {
        Previous::Installed => failed,
        Previous::Nothing => match withdraw(app) {
            Ok(()) => failed,
            Err(withdraw) => InstallAppError::Withdraw {
                failed: Box::new(failed),
                withdraw,
            },
        },
    }
}

fn withdraw(app: App) -> Result<(), WithdrawError> {
    match app {
        App::Forge => service::disable_autostart().map_err(WithdrawError::Autostart)?,
        App::Ae | App::Editor => {}
    }
    platform::unregister_uninstall(app).map_err(|source| WithdrawError::Unregister { app, source })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum Before {
    Files,
    Forge { database: StoredBefore },
    RelocatedForge { database: StoredBefore },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum StoredBefore {
    Nothing,
    Schema(usize),
}

impl StoredBefore {
    const fn of(database: Option<StorageVersion>) -> Self {
        match database {
            Some(StorageVersion { schema, .. }) if schema > 0 => Self::Schema(schema),
            Some(_) | None => Self::Nothing,
        }
    }
}

fn put_back(
    failed: InstallAppError,
    undone: Undone<Before>,
    progress: &ui::Progress,
) -> InstallAppError {
    let failed = Box::new(failed);
    match settle(undone, progress) {
        Err(kept) => InstallAppError::PutBack {
            failed,
            outcome: PutBack::DatabaseNotRestored(kept),
        },
        Ok((settled, Ok(()))) => InstallAppError::PutBack {
            failed,
            outcome: PutBack::Settled(settled),
        },
        Ok((settled, Err(settle))) => InstallAppError::Unsettled {
            failed: Box::new(InstallAppError::PutBack {
                failed,
                outcome: PutBack::Settled(settled),
            }),
            settle,
        },
    }
}

fn settle(
    undone: Undone<Before>,
    progress: &ui::Progress,
) -> Result<(Settled, Result<(), JournalError>), Box<RestoreDatabaseError>> {
    let settled = match *undone.before() {
        Before::Files => Settled::Restored,
        Before::Forge { database } | Before::RelocatedForge { database } => {
            restore_database(database, progress).map_err(Box::new)?;
            let relocated = matches!(undone.before(), Before::RelocatedForge { .. });
            if relocated {
                service::enable_autostart()
                    .map_err(|source| Box::new(RestoreDatabaseError::Autostart(source)))?;
            }
            if relocated || undone.put_back_previous(&App::Forge.binary_name()) {
                progress.message("Starting the previous Forge again");
                match service::start(service::Readiness::Listening) {
                    Ok(_) => Settled::Restarted,
                    Err(error) => Settled::NotRestarted(Box::new(error)),
                }
            } else {
                Settled::Restored
            }
        }
    };
    Ok((settled, undone.forget()))
}

fn restore_database(
    database: StoredBefore,
    progress: &ui::Progress,
) -> Result<(), RestoreDatabaseError> {
    service::stop().map_err(RestoreDatabaseError::Stop)?;
    let data = paths::data(App::Forge)?;
    let lock = forge_store::DataLock::acquire_waiting(
        &data,
        &forge_store::Patience::system(DATA_RELEASE_DEADLINE),
        || progress.message("Waiting for the Forge that didn't start to let go of its data"),
    )
    .map_err(RestoreDatabaseError::Lock)?;
    match database {
        StoredBefore::Schema(schema) => {
            match forge_store::admin::roll_back_for(&lock, schema).map_err(|source| {
                RestoreDatabaseError::RollBack {
                    data: data.clone(),
                    schema,
                    source: Box::new(source),
                }
            })? {
                forge_store::admin::RolledBack::Current => {}
                forge_store::admin::RolledBack::Restored {
                    found,
                    restored,
                    aside,
                } => progress.message(format!(
                    "Put back the schema {restored} database for the previous Forge; the schema {found} data is kept in {}",
                    aside.display()
                )),
            }
        }
        StoredBefore::Nothing => {
            match forge_store::admin::clear_for_a_fresh_start(&lock).map_err(|source| {
                RestoreDatabaseError::Clear {
                    data: data.clone(),
                    source: Box::new(source),
                }
            })? {
                forge_store::admin::Cleared::Nothing => {}
                forge_store::admin::Cleared::SetAside { found, aside } => {
                    progress.message(format!(
                        "The previous Forge had no database yet, so it starts without one; the schema {found} data is kept in {}",
                        aside.display()
                    ));
                }
            }
        }
    }
    Ok(())
}

fn finish(
    app: App,
    version: &str,
    activation: Activation,
    mode: Mode<'_>,
    progress: &ui::Progress,
) -> Result<String, InstallAppError> {
    match mode {
        Mode::Manual(_) => platform::register_uninstall(app, version)?,
        Mode::Automatic => platform::refresh_uninstall_version(app, version)?,
    }
    Ok(match app {
        App::Ae => match mode {
            Mode::Automatic => format!("ae {version} updated"),
            Mode::Manual(replaceable) => platform::add_to_path(replaceable)?.map_or_else(
                || format!("ae {version} installed, on PATH"),
                |hint| format!("ae {version} installed. {hint}"),
            ),
        },
        App::Forge if matches!(mode, Mode::Automatic) => {
            service::finish_automatic_stop().map_err(InstallAppError::Autostart)?;
            if matches!(activation, Activation::Restart(_)) {
                service::start(service::Readiness::Recorded)?;
            }
            format!("Forge {version} updated")
        }
        App::Forge => {
            progress.message("Starting Forge");
            let autostart = service::enable_autostart().map_err(InstallAppError::Autostart)?;
            if matches!(activation, Activation::Restart(_)) {
                service::start(service::Readiness::Recorded)?;
            }
            format!(
                "Forge {version} is running on {}; {autostart}",
                service::address()?
            )
        }
        App::Editor => {
            match mode {
                Mode::Manual(_) => platform::integrate_editor()?,
                Mode::Automatic => {
                    #[cfg(target_os = "macos")]
                    platform::refresh_editor()?;
                }
            }
            format!("Editor {version} installed")
        }
    })
}

const fn retired(app: App) -> &'static [&'static str] {
    match app {
        App::Forge => &[
            crate::desktop::ARCHIVE,
            release::MANIFEST,
            release::MANIFEST_SIGNATURE,
        ],
        App::Ae | App::Editor => &[],
    }
}

fn write_beside(dir: &Path, name: &str, contents: &str) -> Result<(), InstallAppError> {
    let path = dir.join(name);
    std::fs::write(&path, contents).map_err(|source| InstallAppError::Write { path, source })
}

fn clear_leftovers(dir: &Path) -> Result<(), InstallAppError> {
    let read = |source| InstallAppError::Leftovers {
        path: dir.to_owned(),
        source,
    };
    for entry in std::fs::read_dir(dir).map_err(read)? {
        let entry = entry.map_err(read)?;
        let name = entry.file_name();
        if swap::leftover(&name) || name.to_string_lossy().starts_with(".incoming-") {
            swap::discard(&entry.path());
        }
    }
    Ok(())
}

const FOREIGN_AE_IN_WSL: &str = concat!(
    r#"link="$HOME/.local/bin/ae"; "#,
    r#"test -e "$link" || test -L "$link" || exit 1; "#,
    r#"test -L "$link" || exit 0; "#,
    r#"case "$XDG_DATA_HOME" in /*) data="$XDG_DATA_HOME";; *) data="$HOME/.local/share";; esac; "#,
    r#"case "$XDG_CONFIG_HOME" in /*) config="$XDG_CONFIG_HOME";; *) config="$HOME/.config";; esac; "#,
    r#"default="$data/artisan-street"; "#,
    r#"root="$default"; "#,
    r#"if test -e "$config/artisan-street/location"; then IFS= read -r root < "$config/artisan-street/location"; elif test -e "$default/location"; then IFS= read -r root < "$default/location"; fi; "#,
    r#"test "$(readlink "$link")" = "${root%/}/ae/ae" && exit 1; "#,
    r#"test "$(readlink "$link")" = "$HOME/.local/lib/artisan-street/ae/ae" && exit 1; "#,
    r#"exit 0"#,
);

fn replaces_foreign_ae_in(distro: &str, yes: bool) -> Result<bool, InstallInWslError> {
    let status = sys::quiet(std::process::Command::new("wsl.exe").args([
        "-d",
        distro,
        "--exec",
        "sh",
        "-c",
        FOREIGN_AE_IN_WSL,
    ]))
    .status()
    .map_err(|source| InstallInWslError::Check {
        distro: distro.to_owned(),
        source,
    })?;
    match status.code() {
        Some(1) => Ok(false),
        Some(0) if ui::interactive() => {
            let question = format!(
                "~/.local/bin/ae in {distro} (WSL) is a file that isn't Artisan's. Replace it with Artisan's `ae`?"
            );
            if cliclack::confirm(question)
                .initial_value(true)
                .interact()
                .map_err(ui::prompt_error)?
            {
                Ok(true)
            } else {
                Err(InstallInWslError::ForeignAeKept {
                    distro: distro.to_owned(),
                })
            }
        }
        Some(0) if yes => Ok(true),
        Some(0) => Err(InstallInWslError::Ask(ui::needs_flag(
            &format!("whether to replace ~/.local/bin/ae in {distro} (WSL)"),
            "--yes",
        ))),
        _ => Err(InstallInWslError::CheckFailed {
            distro: distro.to_owned(),
            status,
        }),
    }
}

fn install_in_wsl(
    release: &Release,
    source: &Source,
    origin: &Origin,
    distro: &str,
    yes: bool,
) -> Result<(), InstallInWslError> {
    let replaces_foreign_ae = replaces_foreign_ae_in(distro, yes)?;
    let stage = tempfile::Builder::new()
        .prefix("artisan-wsl-")
        .tempdir()
        .map_err(InstallInWslError::Staging)?;
    release.unpack(App::Ae, "linux", stage.path())?;
    let to_wsl = |path: &Path| -> Result<String, InstallInWslError> {
        let output = sys::quiet(
            std::process::Command::new("wsl.exe")
                .args(["-d", distro, "--exec", "wslpath", "-a", "-u"])
                .arg(path),
        )
        .output()
        .map_err(|source| InstallInWslError::Convert {
            distro: distro.to_owned(),
            path: path.to_owned(),
            source,
        })?;
        if !output.status.success() {
            return Err(InstallInWslError::ConvertFailed {
                distro: distro.to_owned(),
                path: path.to_owned(),
                status: output.status,
            });
        }
        let converted =
            String::from_utf8(output.stdout).map_err(|source| InstallInWslError::NotUtf8 {
                distro: distro.to_owned(),
                source,
            })?;
        Ok(converted.trim().to_owned())
    };
    let mut forwarded = Vec::new();
    if let Source::Dir(dir) = source {
        forwarded.extend(["--from".to_owned(), to_wsl(dir)?]);
    }
    if let Origin::Feed(feed) = origin {
        forwarded.extend(["--feed".to_owned(), feed.clone()]);
    }
    if replaces_foreign_ae {
        forwarded.push("--yes".to_owned());
    }
    ui::step(format!("Installing Forge in {distro} (WSL)"));
    let status = sys::quiet(
        std::process::Command::new("wsl.exe")
            .args(["-d", distro, "--exec"])
            .arg(to_wsl(&stage.path().join("ae"))?)
            .args(["install", "--apply", "--forge", "here", "--editor", "none"])
            .args(forwarded),
    )
    .status()
    .map_err(|source| InstallInWslError::Run {
        distro: distro.to_owned(),
        source,
    })?;
    if !status.success() {
        return Err(InstallInWslError::Failed {
            distro: distro.to_owned(),
            status,
        });
    }
    Ok(())
}

fn install_in_windows(release: &Release, source: &Source) -> Result<(), InstallInWindowsError> {
    let Source::Dir(dir) = source else {
        return Err(InstallInWindowsError::NotCarried);
    };
    let (stage, _) = windows_temp()?;
    release.unpack(App::Ae, "windows", stage.path())?;
    let from = sys::output("wslpath", &["-a", "-w", &dir.to_string_lossy()])
        .map_err(|source| InstallInWindowsError::Convert {
            dir: dir.clone(),
            source,
        })?
        .trim()
        .to_owned();
    ui::step("Installing the Editor on Windows");
    let status = std::process::Command::new(stage.path().join("ae.exe"))
        .args([
            "install", "--editor", "here", "--forge", "none", "--yes", "--from", &from,
        ])
        .current_dir("/mnt/c")
        .status()
        .map_err(InstallInWindowsError::Run)?;
    if !status.success() {
        return Err(InstallInWindowsError::Failed { status });
    }
    Ok(())
}

pub(crate) fn update(yes: bool) -> Result<(), UpdateError> {
    ui::intro("Artisan update");
    recover_interrupted()?;
    if !installed(App::Ae)?.is_present() {
        return Err(UpdateError::NothingInstalled);
    }
    let source = Source::new(Some(&remembered_feed()?), None, false)?;
    let runtime = tokio::runtime::Runtime::new().map_err(UpdateError::Runtime)?;
    let Release::Feed(feed) = resolve(&runtime, &source, Carried::default())? else {
        return Err(RememberedFeedError::Local.into());
    };
    let version = feed.version().to_owned();
    let mut components: Vec<(App, InstalledVersion)> = Vec::new();
    for app in App::ALL {
        match installed(app)? {
            Installed::Present(current) => components.push((app, current)),
            Installed::Absent => {}
        }
    }
    let behind = |current: &InstalledVersion| match current {
        InstalledVersion::Known(current) => release::newer(&version, current),
        InstalledVersion::Missing | InstalledVersion::Unreadable { .. } => true,
    };
    let outdated = components.iter().any(|(_, current)| behind(current));
    let lines: Vec<String> = components
        .iter()
        .map(|(app, current)| {
            if behind(current) {
                format!("{:<8} {current} → {version}", app.id())
            } else {
                format!("{:<8} {current} ✓ up to date", app.id())
            }
        })
        .collect();
    ui::note("Installed", lines.join("\n"));
    if !outdated {
        ui::outro("Everything is up to date.");
        return Ok(());
    }
    if !yes && ui::interactive() {
        let go = cliclack::confirm(format!("Update to {version}?"))
            .initial_value(true)
            .interact()
            .map_err(ui::prompt_error)?;
        if !go {
            ui::outro("Nothing was updated.");
            return Ok(());
        }
    }
    let Some(placement) = place_ae(yes, false, None)? else {
        ui::outro("Nothing was updated.");
        return Ok(());
    };
    hand_over(
        &runtime,
        &feed,
        &EditorPlace::Keep,
        &ForgePlace::Keep,
        &Forwarded::Manual {
            yes,
            replace_ae: placement.agreed,
        },
    )?;
    if installed(App::Forge)?.is_present() {
        crate::desktop::after_install(None, crate::desktop::Person::Absent);
    }
    ui::outro("Up to date.");
    Ok(())
}

fn removable(present: &[App], with_data: &[App], purge: bool) -> Vec<App> {
    App::ALL
        .into_iter()
        .filter(|app| present.contains(app) || (purge && with_data.contains(app)))
        .collect()
}

#[derive(Debug, PartialEq, Eq)]
enum KeptData {
    Nothing,
    PurgeLater,
    DeleteByHand(Vec<PathBuf>),
}

fn kept_data(chosen: &[App], with_data: &[(App, PathBuf)], purge: bool) -> KeptData {
    let kept: Vec<PathBuf> = with_data
        .iter()
        .filter(|(app, _)| !purge && chosen.contains(app))
        .map(|(_, path)| path.clone())
        .collect();
    if kept.is_empty() {
        KeptData::Nothing
    } else if chosen.contains(&App::Ae) {
        KeptData::DeleteByHand(kept)
    } else {
        KeptData::PurgeLater
    }
}

fn say_uninstalled(kept: KeptData) {
    match kept {
        KeptData::Nothing => ui::outro("Uninstalled."),
        KeptData::PurgeLater => {
            ui::outro("Uninstalled. Data was kept; `ae services uninstall --purge` removes it.");
        }
        KeptData::DeleteByHand(folders) => {
            let folders: Vec<String> = folders
                .iter()
                .map(|folder| folder.display().to_string())
                .collect();
            ui::note("Data was kept in", folders.join("\n"));
            ui::outro("Uninstalled. Delete those folders to remove the data too.");
        }
    }
}

fn leaves_orphans(chosen: &[App], present: &[App]) -> bool {
    chosen.contains(&App::Ae)
        && present
            .iter()
            .any(|app| *app != App::Ae && !chosen.contains(app))
}

pub(crate) fn recover_before(going_on: &str) {
    if let Err(error) = recover_interrupted() {
        ui::warning(format!("{}; {going_on}", diagnostics::chain(&error)));
    }
}

fn existing_data_dirs(app: App) -> Result<Vec<PathBuf>, UninstallError> {
    let paths = app
        .paths()
        .map_err(|source| UninstallError::DataFolder { app, source })?;
    let mut existing = Vec::new();
    for path in std::collections::BTreeSet::from([
        paths.data(),
        paths.config(),
        paths.state(),
        paths.cache(),
    ]) {
        if path.try_exists().map_err(|source| UninstallError::Data {
            app,
            path: path.to_owned(),
            source,
        })? {
            existing.push(path.to_owned());
        }
    }
    Ok(existing)
}

pub(crate) fn uninstall(apps: &[App], purge: bool, yes: bool) -> Result<(), UninstallError> {
    ui::intro("Artisan uninstall");
    recover_before("uninstalling anyway");
    let mut present = Vec::new();
    let mut with_data = Vec::new();
    let mut hints = Vec::new();
    for app in App::ALL {
        let current = installed(app)?;
        for path in existing_data_dirs(app)? {
            with_data.push((app, path));
        }
        hints.push((
            app,
            match &current {
                Installed::Present(version) => version.to_string(),
                Installed::Absent => String::new(),
            },
        ));
        if current.is_present() {
            present.push(app);
        }
    }
    let has_data: Vec<App> = with_data.iter().map(|(app, _)| *app).collect();
    let candidates = removable(&present, &has_data, purge);
    let mut chosen: Vec<App> = if apps.is_empty() {
        candidates.clone()
    } else {
        apps.iter()
            .copied()
            .filter(|app| candidates.contains(app))
            .collect()
    };
    if chosen.is_empty() {
        ui::outro("Nothing to uninstall.");
        return Ok(());
    }
    let mut purge = purge;
    if !yes {
        if !ui::interactive() {
            return Err(ui::needs_flag("whether to uninstall", "--yes").into());
        }
        if apps.is_empty() {
            let mut select = cliclack::multiselect("Uninstall").required(true);
            for app in &candidates {
                let hint = hints
                    .iter()
                    .find_map(|(listed, hint)| (listed == app).then_some(hint.as_str()))
                    .expect("invariant: every app was checked before choosing");
                select = select.item(*app, app.display_name(), hint);
            }
            chosen = select
                .initial_values(candidates)
                .interact()
                .map_err(ui::prompt_error)?;
        }
        let keeping: Vec<&str> = chosen
            .iter()
            .filter(|app| has_data.contains(app))
            .map(|app| app.display_name())
            .collect();
        if !purge && !keeping.is_empty() {
            purge = cliclack::confirm(format!(
                "Also delete the data of {}? (threads, settings, paired devices)",
                keeping.join(" and ")
            ))
            .initial_value(false)
            .interact()
            .map_err(ui::prompt_error)?;
        }
    }
    if leaves_orphans(&chosen, &present) {
        return Err(UninstallError::Orphans);
    }
    if !yes {
        let names: Vec<&str> = chosen.iter().map(|app| app.display_name()).collect();
        let go = cliclack::confirm(format!("Uninstall {}?", names.join(", ")))
            .initial_value(true)
            .interact()
            .map_err(ui::prompt_error)?;
        if !go {
            ui::outro("Nothing was uninstalled.");
            return Ok(());
        }
    }
    let kept = kept_data(&chosen, &with_data, purge);
    if chosen.contains(&App::Forge) {
        crate::desktop::remove_with_forge()
            .map_err(|error| UninstallError::Desktop(Box::new(error)))?;
    }
    remove_chosen(chosen, purge)?;
    say_uninstalled(kept);
    Ok(())
}

fn remove_dir_if_empty(dir: &Path) -> Result<bool, RemoveDirError> {
    match std::fs::remove_dir(dir) {
        Ok(()) => Ok(true),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::DirectoryNotEmpty
            ) =>
        {
            Ok(false)
        }
        Err(source) => Err(RemoveDirError {
            path: dir.to_owned(),
            source,
        }),
    }
}

fn forget_empty_root() -> Result<(), ForgetRootError> {
    let root = artisan_paths::root().map_err(ForgetRootError::Root)?;
    sys::remove(&root.join(LEGACY_INSTALL_LOCK)).map_err(ForgetRootError::LegacyLock)?;
    if remove_dir_if_empty(&root)? {
        artisan_paths::forget_root().map_err(ForgetRootError::Forget)?;
    }
    Ok(())
}

fn remove_chosen(mut chosen: Vec<App>, purge: bool) -> Result<(), RemoveChosenError> {
    let installing = install_lock()?;
    chosen.sort();
    chosen.reverse();
    let mut remaining = Vec::new();
    for app in App::ALL {
        if !chosen.contains(&app) && installed(app)?.is_present() {
            remaining.push(app);
        }
    }
    let removes_forge = chosen.contains(&App::Forge);
    let mut deferred = false;
    for app in chosen {
        deferred |= ui::task(
            format!("Removing {}", app.display_name()),
            format!("Removed {}", app.display_name()),
            || remove_app(app, purge),
        )
        .map_err(|source| RemoveChosenError::App { app, source })?;
    }
    drop(installing);
    if removes_forge {
        crate::firewall::run_after_uninstall();
    }
    if purges_claude_ai_browser(purge, &remaining) {
        ui::task(
            "Removing the claude.ai browser profile",
            "Removed the claude.ai browser profile",
            remove_claude_ai_browser,
        )
        .map_err(RemoveChosenError::BrowserProfile)?;
    }
    if !deferred {
        forget_empty_root()?;
    }
    Ok(())
}

fn purges_claude_ai_browser(purge: bool, remaining: &[App]) -> bool {
    purge
        && !remaining
            .iter()
            .any(|app| matches!(app, App::Ae | App::Editor))
}

fn remove_claude_ai_browser() -> Result<(), RemoveBrowserProfileError> {
    Ok(sys::remove(
        &artisan_paths::root()
            .map_err(RemoveBrowserProfileError::Locate)?
            .join("claude-ai-browser"),
    )?)
}

fn remove_app(app: App, purge: bool) -> Result<bool, RemoveAppError> {
    match app {
        App::Forge => {
            service::stop()?;
            service::disable_autostart().map_err(RemoveAppError::Autostart)?;
            #[cfg(target_os = "macos")]
            service::unload_launch_agent()?;
        }
        App::Editor => {
            platform::close_processes(&[paths::binary(app)?, paths::launcher(app)?])
                .map_err(RemoveAppError::Close)?;
            platform::remove_editor_integration()?;
            if purge {
                forget_editor_session()?;
            }
        }
        App::Ae => platform::remove_from_path()?,
    }
    platform::unregister_uninstall(app).map_err(RemoveAppError::Unregister)?;
    let dir = paths::dir(app)?;
    let binary = paths::binary(app)?;
    let self_removal = app == App::Ae && cfg!(windows);
    let read = |source| RemoveAppError::Read {
        path: dir.clone(),
        source,
    };
    let entries = match std::fs::read_dir(&dir) {
        Ok(entries) => Some(entries),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(source) => return Err(read(source)),
    };
    for entry in entries.into_iter().flatten() {
        let path = entry.map_err(read)?.path();
        if !purge && path.file_name().is_some_and(|name| name == "data") {
            continue;
        }
        if self_removal && path == binary {
            continue;
        }
        sys::remove(&path)?;
    }
    if self_removal {
        remove_self_later(&binary, &dir)?;
        return Ok(true);
    }
    let legacy = paths::legacy_dir(app)?;
    if legacy != dir {
        remove_legacy_files(app, &legacy)?;
        if purge {
            sys::remove(&legacy.join("data"))?;
        }
        remove_dir_if_empty(&legacy)?;
    }
    if purge {
        let layout = paths::layout(app)?;
        if layout.uses_xdg() {
            for path in [layout.config(), layout.state(), layout.cache()] {
                sys::remove(path)?;
            }
            if app == App::Forge {
                let runtime = layout
                    .runtime()
                    .map_err(|source| LocateError::new(app, source))?;
                sys::remove(&runtime.into_path())?;
                sys::remove(&layout.upgrade_binaries())?;
            }
        }
    }
    if purge || app == App::Ae {
        remove_dir_if_empty(&dir)?;
    }
    Ok(false)
}

fn forget_editor_session() -> Result<(), LocateError> {
    let data = paths::data(App::Editor)?;
    if let Err(error) = platform::keychain::forget_session(&data) {
        ui::warning(format!(
            "The Editor's saved sign-in may still be in {}: {}",
            platform::keychain::STORE,
            diagnostics::chain(&error)
        ));
    }
    Ok(())
}

fn remove_legacy_files(app: App, dir: &Path) -> Result<(), RemoveError> {
    let executable = app.binary_name();
    for name in [
        executable.as_str(),
        "version",
        ORIGIN_FILE,
        "LICENSE.md",
        "NOTICES.txt",
    ] {
        sys::remove(&dir.join(name))?;
    }
    Ok(())
}

struct SelfRemoval {
    ae: PathBuf,
    dir: PathBuf,
    legacy_lock: PathBuf,
    root: PathBuf,
    pointer: PathBuf,
    default: PathBuf,
}

fn self_removal_script(waiting_for: u32, removal: &SelfRemoval) -> String {
    format!(
        "$ErrorActionPreference = 'SilentlyContinue'; \
         Wait-Process -Id {waiting_for}; \
         function Remove-Empty($path) {{ \
           if ((Test-Path -LiteralPath $path -PathType Container) -and -not (Get-ChildItem -LiteralPath $path -Force)) {{ \
             Remove-Item -LiteralPath $path -Force; -not (Test-Path -LiteralPath $path) \
           }} else {{ $false }} \
         }}; \
         Remove-Item -LiteralPath {ae} -Force; \
         Remove-Empty {dir} | Out-Null; \
         Remove-Item -LiteralPath {legacy_lock} -Force; \
         if (Remove-Empty {root}) {{ Remove-Item -LiteralPath {pointer} -Force; Remove-Empty {default} | Out-Null }}",
        ae = sys::ps_quote(&removal.ae),
        dir = sys::ps_quote(&removal.dir),
        legacy_lock = sys::ps_quote(&removal.legacy_lock),
        root = sys::ps_quote(&removal.root),
        pointer = sys::ps_quote(&removal.pointer),
        default = sys::ps_quote(&removal.default),
    )
}

fn remove_self_later(ae: &Path, dir: &Path) -> Result<(), RemoveSelfLaterError> {
    let root = artisan_paths::root().map_err(RemoveSelfLaterError::Root)?;
    let removal = SelfRemoval {
        ae: ae.to_owned(),
        dir: dir.to_owned(),
        legacy_lock: root.join(LEGACY_INSTALL_LOCK),
        root,
        pointer: artisan_paths::root_pointer().map_err(RemoveSelfLaterError::Default)?,
        default: artisan_paths::default_root().map_err(RemoveSelfLaterError::Default)?,
    };
    sys::spawn_detached(&mut sys::powershell_command(&self_removal_script(
        std::process::id(),
        &removal,
    )))?;
    Ok(())
}

#[cfg(test)]
#[path = "../tests/install/plan.rs"]
mod tests;

#[cfg(all(test, unix))]
#[path = "../tests/install/foreign_ae_in_wsl.rs"]
mod foreign_ae_in_wsl_tests;
