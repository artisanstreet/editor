use crate::paths::{self, LocateError};
use crate::sys::{self, RemoveError, RunError, SpawnError, WriteError};
use artisan_paths::{App, EnvPathError, ForgeListen};
use std::fmt::Write as _;
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

mod cron;
#[cfg(any(target_os = "macos", test))]
#[cfg_attr(
    all(test, not(target_os = "macos")),
    expect(
        dead_code,
        reason = "off macOS only the tests use the launch agent's text"
    )
)]
mod launchd;
mod leftovers;
mod linger;
mod session;
mod windows_sign_in;

#[cfg(any(target_os = "macos", test))]
pub(crate) use launchd::escaped;
pub(crate) use linger::{Linger, LingerError};
#[cfg(target_os = "linux")]
pub(crate) use linger::{enable as enable_linger, lingers, user as linger_user};

pub(crate) const UNIT: &str = "artisan-forge.service";
const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE: &str = "Artisan Forge";
const STOP_FILE: &str = "forge.stop";
const STALL_DEADLINE: Duration = Duration::from_secs(60);
const STOP_DEADLINE: Duration = forge_http::STOP_TIME;
const FORCE_DEADLINE: Duration = Duration::from_secs(10);
const POLL: Duration = Duration::from_millis(100);

#[derive(Debug, thiserror::Error)]
pub(crate) enum AddressError {
    #[error(transparent)]
    Locate(#[from] LocateError),
    #[error("read where Forge listens from {}", data.display())]
    Read {
        data: PathBuf,
        #[source]
        source: artisan_paths::ForgeListenError,
    },
    #[cfg(unix)]
    #[error("read which port the running Forge's gateway bound")]
    Gateway(#[source] forge_http::upgrade::GatewayRecordError),
    #[error(transparent)]
    Running(#[from] Box<RunningError>),
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum UnitError {
    #[error("find the systemd user folder")]
    Config(#[source] EnvPathError),
    #[error(transparent)]
    Locate(#[from] LocateError),
    #[error("read {}", path.display())]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum AutostartError {
    #[error(transparent)]
    Unit(#[from] UnitError),
    #[error(transparent)]
    Locate(#[from] LocateError),
    #[error("write Forge's systemd unit")]
    Write(#[source] WriteError),
    #[error(transparent)]
    Run(#[from] RunError),
    #[error("remove Forge's systemd unit")]
    Remove(#[source] RemoveError),
    #[error("find where desktop sessions keep their startup entries")]
    SessionFolder(#[source] EnvPathError),
    #[error("read Forge's desktop startup entry {}", path.display())]
    ReadSessionEntry {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("write Forge's desktop startup entry")]
    WriteSessionEntry(#[source] WriteError),
    #[error("remove Forge's desktop startup entry")]
    RemoveSessionEntry(#[source] RemoveError),
    #[error("remove Forge from the crontab")]
    Cron(#[source] Box<cron::CronError>),
    #[error(transparent)]
    Linger(Box<LingerError>),
    #[error(transparent)]
    WindowsSignIn(Box<windows_sign_in::SignInError>),
    #[cfg(target_os = "macos")]
    #[error("find the home folder for Forge's launch agent")]
    Home(#[source] EnvPathError),
    #[cfg(target_os = "macos")]
    #[error("read Forge's launch agent {}", path.display())]
    ReadAgent {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[cfg(target_os = "macos")]
    #[error("write Forge's launch agent")]
    WriteAgent(#[source] WriteError),
    #[cfg(target_os = "macos")]
    #[error("remove Forge's launch agent")]
    RemoveAgent(#[source] RemoveError),
}

#[cfg(target_os = "macos")]
#[derive(Debug, thiserror::Error)]
pub(crate) enum UnloadAgentError {
    #[error(transparent)]
    Locate(#[from] LocateError),
    #[error("find the id of the current user")]
    User(#[source] RunError),
    #[error("ask launchd about {target}")]
    Inspect {
        target: String,
        #[source]
        source: RunError,
    },
    #[error("unload {target} from launchd")]
    Unload {
        target: String,
        #[source]
        source: RunError,
    },
    #[error("{target} is still loaded in launchd {} after it was unloaded", crate::ui::count(FORCE_DEADLINE.as_secs(), "second", "seconds"))]
    StillLoaded { target: String },
}

#[cfg(target_os = "macos")]
#[derive(Debug, thiserror::Error)]
pub(crate) enum SuperviseError {
    #[error(transparent)]
    Agent(#[from] AutostartError),
    #[error(transparent)]
    Unload(#[from] UnloadAgentError),
    #[error("launchd loaded {target} but didn't start Forge within {}", crate::ui::count(FORCE_DEADLINE.as_secs(), "second", "seconds"))]
    NotStarted { target: String },
}

#[cfg(target_os = "macos")]
impl From<SuperviseError> for StartError {
    fn from(error: SuperviseError) -> Self {
        Self::Supervise(Box::new(error))
    }
}

#[cfg(target_os = "macos")]
impl From<SuperviseError> for StopError {
    fn from(error: SuperviseError) -> Self {
        Self::Supervised(Box::new(error))
    }
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum OperationLockError {
    #[error(transparent)]
    Locate(#[from] LocateError),
    #[error("lock Forge service operations with {}", path.display())]
    Lock {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum NotReadyError {
    #[error("Forge (pid {pid}) exited while starting{log}")]
    Exited { pid: u32, log: String },
    #[error("check whether Forge (pid {pid}) recorded itself as ready")]
    Recorded {
        pid: u32,
        #[source]
        source: PidError,
    },
    #[error("measure how far Forge's log {} has grown", path.display())]
    Log {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("Forge (pid {pid}) made no progress starting for {}{log}", crate::ui::count(STALL_DEADLINE.as_secs(), "second", "seconds"))]
    Stalled { pid: u32, log: String },
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum PidError {
    #[error(transparent)]
    Locate(#[from] LocateError),
    #[error("read Forge's pid file {}", path.display())]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("Forge's pid file {} holds {text:?}, not a process id", path.display())]
    Parse {
        path: PathBuf,
        text: String,
        #[source]
        source: std::num::ParseIntError,
    },
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum RunningError {
    #[error(transparent)]
    Locate(#[from] LocateError),
    #[error(transparent)]
    Unit(#[from] UnitError),
    #[error(transparent)]
    Pid(#[from] PidError),
    #[error("ask systemd whether Forge's service is active")]
    Systemd(#[source] RunError),
    #[error("find Forge's program")]
    Program(#[source] artisan_paths::RootError),
    #[cfg(unix)]
    #[error("read which Forge serves the upgrade gateway")]
    Gateway(#[source] forge_http::upgrade::GatewayRecordError),
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum StartError {
    #[error(transparent)]
    Lock(#[from] OperationLockError),
    #[error(transparent)]
    Locate(#[from] LocateError),
    #[error(transparent)]
    Unit(#[from] UnitError),
    #[error("clear the processes the stopped Forge left in its service")]
    Leftovers(#[from] leftovers::LeftoversError),
    #[error("repair Forge's service before starting it")]
    Repair(#[source] AutostartError),
    #[error("start Forge's service")]
    Systemctl(#[source] RunError),
    #[error("Forge's service isn't active after starting{log}")]
    Inactive { log: String },
    #[error("Forge is already running (pid {pid})")]
    AlreadyRunning { pid: u32 },
    #[error("check whether Forge is already running")]
    Running(#[source] RunningError),
    #[error("Forge isn't installed here; run `ae services install`")]
    NotInstalled,
    #[error(transparent)]
    Address(#[from] AddressError),
    #[error("{address} is already occupied by another service")]
    Occupied { address: SocketAddr },
    #[error("create {}", path.display())]
    CreateData {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("create Forge's log directory {}", path.display())]
    CreateLogDirectory {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("clear what the last Forge left")]
    Clear(#[source] RemoveError),
    #[error(transparent)]
    Spawn(#[from] SpawnError),
    #[error(transparent)]
    NotReady(#[from] NotReadyError),
    #[error("record the pid of the Forge serving at {}", path.display())]
    RecordPid {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[cfg(target_os = "macos")]
    #[error("start Forge under launchd")]
    Supervise(#[source] Box<SuperviseError>),
    #[error("stopping the Forge that didn't start failed too: {stopping}")]
    NotReadyNorStopped {
        #[source]
        source: NotReadyError,
        stopping: String,
    },
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum StopError {
    #[error(transparent)]
    Lock(#[from] OperationLockError),
    #[error(transparent)]
    Unit(#[from] UnitError),
    #[error("check whether Forge is running")]
    Running(#[source] RunningError),
    #[error(transparent)]
    Locate(#[from] LocateError),
    #[error("stop Forge's service")]
    Systemctl(#[source] RunError),
    #[error("ask Forge (pid {pid}) to stop")]
    Ask {
        pid: u32,
        #[source]
        source: std::io::Error,
    },
    #[error("signal Forge (pid {pid}) to stop")]
    Signal {
        pid: u32,
        #[source]
        source: RunError,
    },
    #[error("force Forge (pid {pid}) to stop")]
    Force {
        pid: u32,
        #[source]
        source: RunError,
    },
    #[error("Forge (pid {pid}) didn't stop even when forced")]
    Survived { pid: u32 },
    #[error("clear what the stopped Forge left")]
    Clear(#[source] RemoveError),
    #[cfg(target_os = "macos")]
    #[error("stop the Forge that launchd runs")]
    Supervised(#[source] Box<SuperviseError>),
    #[cfg(target_os = "macos")]
    #[error("Forge (pid {pid}) didn't stop within {} of launchd asking it to", crate::ui::count((STOP_DEADLINE + FORCE_DEADLINE).as_secs(), "second", "seconds"))]
    Unloaded { pid: u32 },
    #[error("check whether Forge (pid {pid}) let go of its data folder")]
    Release {
        pid: u32,
        #[source]
        source: forge_http::LockDataError,
    },
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum RestartError {
    #[error(transparent)]
    Lock(#[from] OperationLockError),
    #[error(transparent)]
    Unit(#[from] UnitError),
    #[error("restart Forge's service")]
    Systemctl(#[source] RunError),
    #[error("Forge's service isn't active after restarting{log}")]
    Inactive { log: String },
    #[error(transparent)]
    Stop(#[from] StopError),
    #[error(transparent)]
    Start(#[from] StartError),
}

fn data() -> Result<PathBuf, LocateError> {
    paths::data(App::Forge)
}

#[cfg(unix)]
#[derive(Debug, thiserror::Error)]
pub(crate) enum CheckHealthError {
    #[error(transparent)]
    Locate(#[from] LocateError),
    #[error("start the health check runtime for Forge in {}", data.display())]
    Runtime {
        data: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error(transparent)]
    Probe(#[from] forge_http::upgrade::HealthError),
}

#[cfg(unix)]
pub(crate) fn check_health() -> Result<forge_http::upgrade::Health, CheckHealthError> {
    let data = data()?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|source| CheckHealthError::Runtime {
            data: data.clone(),
            source,
        })?;
    Ok(runtime.block_on(forge_http::upgrade::health(&data))?)
}

fn configured() -> Result<ForgeListen, AddressError> {
    let data = data()?;
    artisan_paths::forge_listen(&data).map_err(|source| AddressError::Read { data, source })
}

pub(crate) fn address() -> Result<SocketAddr, AddressError> {
    let listen = configured()?;
    let Some(pid) = running_pid().map_err(Box::new)? else {
        return Ok(listen.expected());
    };
    Ok(bound_address(pid)?.unwrap_or_else(|| listen.unrecorded()))
}

#[cfg(unix)]
fn bound_address(pid: u32) -> Result<Option<SocketAddr>, AddressError> {
    Ok(forge_http::upgrade::gateway(&data()?)
        .map_err(AddressError::Gateway)?
        .filter(|gateway| gateway.pid == pid)
        .map(|gateway| gateway.address))
}

#[cfg(not(unix))]
fn bound_address(pid: u32) -> Result<Option<SocketAddr>, AddressError> {
    Ok(artisan_paths::Listening::recorded(&data()?)
        .filter(|listening| listening.pid == pid)
        .map(|listening| listening.address))
}

pub(crate) fn log_file() -> Result<PathBuf, LocateError> {
    Ok(paths::layout(App::Forge)?.state().join("forge.log"))
}

pub(crate) fn log_hint() -> Result<String, UnitError> {
    if uses_systemd()? {
        Ok(format!("journalctl --user -u {UNIT}"))
    } else {
        Ok(log_file()?.display().to_string())
    }
}

pub(crate) fn unit_path() -> Result<PathBuf, EnvPathError> {
    Ok(artisan_paths::xdg_config()?.join("systemd/user").join(UNIT))
}

fn wants_link() -> Result<PathBuf, EnvPathError> {
    Ok(artisan_paths::xdg_config()?
        .join("systemd/user/default.target.wants")
        .join(UNIT))
}

fn systemd_available() -> bool {
    cfg!(target_os = "linux") && sys::output("systemctl", &["--user", "show-environment"]).is_ok()
}

fn unit_is_ours() -> Result<bool, UnitError> {
    if !cfg!(target_os = "linux") {
        return Ok(false);
    }
    let unit = unit_path().map_err(UnitError::Config)?;
    match std::fs::read_to_string(&unit) {
        Ok(text) => {
            let name = App::Forge.binary_name();
            let installed = paths::install_dir(App::Forge)?.join(&name);
            let legacy = paths::legacy_dir(App::Forge)?.join(name);
            Ok(unit_runs(&text, &installed) || unit_runs(&text, &legacy))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(source) => Err(UnitError::Read { path: unit, source }),
    }
}

fn uses_systemd() -> Result<bool, UnitError> {
    Ok(unit_is_ours()? && systemd_available())
}

fn unit_runs(text: &str, forge: &Path) -> bool {
    text.lines()
        .find_map(|line| line.strip_prefix("ExecStart="))
        .is_some_and(|exec| exec == unit_quote(&forge.to_string_lossy()))
}

fn unit_quote(value: &str) -> String {
    serde_json::to_string(&value.replace('%', "%%"))
        .expect("invariant: a string always serializes as JSON")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StopMode {
    Gateway,
    ProcessGroup,
}

impl StopMode {
    const fn kill_mode(self) -> &'static str {
        match self {
            Self::Gateway => "mixed",
            Self::ProcessGroup => "control-group",
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
struct ServicePath {
    kept: Option<String>,
    unrepresentable: Vec<PathBuf>,
}

fn service_path(installer: &std::ffi::OsStr, temporary: &Path) -> ServicePath {
    let mut kept: Vec<String> = Vec::new();
    let mut unrepresentable = Vec::new();
    for entry in std::env::split_paths(installer) {
        match entry.to_str() {
            Some(text) => {
                let transient = text.is_empty()
                    || text.starts_with("/nix/store/")
                    || entry.starts_with(temporary);
                if !transient && !kept.iter().any(|known| known == text) {
                    kept.push(text.to_owned());
                }
            }
            None => unrepresentable.push(entry),
        }
    }
    ServicePath {
        kept: (!kept.is_empty()).then(|| kept.join(":")),
        unrepresentable,
    }
}

fn unit_text(forge: &Path, mode: StopMode, path: Option<&str>) -> String {
    let kill_mode = mode.kill_mode();
    let path = path.map_or_else(String::new, |path| {
        format!("Environment={}\n", unit_quote(&format!("PATH={path}")))
    });
    format!(
        "[Unit]\nDescription=Artisan Forge\nAfter=network-online.target\n\n\
         [Service]\nType=notify\nNotifyAccess=all\nDelegate=yes\nDelegateSubgroup=forge\nExecStart={}\n{path}\
         Environment=GLIBC_TUNABLES=glibc.malloc.arena_max=2\n\
         Restart=on-failure\nRestartSec=5\nTimeoutStartSec=180\nTimeoutStopSec={stop}\nKillMode={kill_mode}\n\n[Install]\nWantedBy=default.target\n",
        unit_quote(&forge.to_string_lossy()),
        stop = STOP_DEADLINE.as_secs(),
    )
}

fn chosen_directories(names: &[&'static str]) -> Vec<(&'static str, PathBuf)> {
    names
        .iter()
        .filter_map(|name| Some((*name, PathBuf::from(std::env::var_os(name)?))))
        .filter(|(_, directory)| directory.is_absolute())
        .collect()
}

fn this_unit(mode: StopMode) -> Result<String, LocateError> {
    let path =
        std::env::var_os("PATH").map(|installer| service_path(&installer, &std::env::temp_dir()));
    for left_out in path.iter().flat_map(|path| &path.unrepresentable) {
        crate::ui::warning(format!(
            "Forge's service leaves {} off its PATH because systemd can't hold a folder name that isn't Unicode",
            left_out.to_string_lossy()
        ));
    }
    let mut unit = unit_text(
        &paths::binary(App::Forge)?,
        mode,
        path.as_ref().and_then(|path| path.kept.as_deref()),
    );
    let key = "Environment=GLIBC_TUNABLES";
    let position = unit
        .find(key)
        .expect("invariant: the Forge unit has a fixed environment entry");
    let mut variables = String::new();
    for (name, directory) in chosen_directories(&[
        "XDG_DATA_HOME",
        "XDG_CONFIG_HOME",
        "XDG_STATE_HOME",
        "XDG_CACHE_HOME",
        "XDG_RUNTIME_DIR",
    ]) {
        writeln!(
            variables,
            "Environment={}",
            unit_quote(&format!("{name}={}", directory.display()))
        )
        .expect("invariant: writing to a String never fails");
    }
    unit.insert_str(position, &variables);
    Ok(unit)
}

fn write_unit(mode: StopMode) -> Result<(), AutostartError> {
    let unit = unit_path().map_err(UnitError::Config)?;
    sys::write(&unit, &this_unit(mode)?).map_err(AutostartError::Write)
}

const KILL_REFUSAL: &str = "SendSIGKILL=no";

fn without_kill_refusal(unit: &str) -> Option<String> {
    unit.lines().any(|line| line == KILL_REFUSAL).then(|| {
        unit.split_inclusive('\n')
            .filter(|line| line.trim_end() != KILL_REFUSAL)
            .collect()
    })
}

fn stopping_by(unit: &str, mode: StopMode) -> String {
    unit.split_inclusive('\n')
        .filter(|line| line.trim_end() != KILL_REFUSAL)
        .map(|line| {
            if line.starts_with("KillMode=") {
                format!("KillMode={}\n", mode.kill_mode())
            } else {
                line.to_owned()
            }
        })
        .collect()
}

fn stop_installed_unit_by(mode: StopMode) -> Result<(), AutostartError> {
    let path = unit_path().map_err(UnitError::Config)?;
    let unit = std::fs::read_to_string(&path).map_err(|source| UnitError::Read {
        path: path.clone(),
        source,
    })?;
    let changed = stopping_by(&unit, mode);
    if changed != unit {
        sys::write(&path, &changed).map_err(AutostartError::Write)?;
        sys::run("systemctl", &["--user", "daemon-reload"])?;
    }
    Ok(())
}

fn repaired_unit() -> Result<Option<String>, UnitError> {
    if !uses_systemd()? {
        return Ok(None);
    }
    let path = unit_path().map_err(UnitError::Config)?;
    std::fs::read_to_string(&path)
        .map(|unit| without_kill_refusal(&unit))
        .map_err(|source| UnitError::Read { path, source })
}

pub(crate) fn repair_unit() -> Result<(), AutostartError> {
    if let Some(unit) = repaired_unit()? {
        let path = unit_path().map_err(UnitError::Config)?;
        sys::write(&path, &unit).map_err(AutostartError::Write)?;
        sys::run("systemctl", &["--user", "daemon-reload"])?;
    }
    Ok(())
}

#[cfg(unix)]
fn running_gateway() -> Result<Option<forge_http::upgrade::Gateway>, RunningError> {
    Ok(forge_http::upgrade::gateway(&data()?)
        .map_err(RunningError::Gateway)?
        .filter(|gateway| {
            crate::platform::running(gateway.pid)
                .is_some_and(|process| same_path(&process.executable, &gateway.binary))
        }))
}

#[cfg(unix)]
const fn stop_mode_of(running: Option<&forge_http::upgrade::Gateway>) -> StopMode {
    use forge_http::upgrade::{AtStop, Gateway};
    match running {
        Some(Gateway {
            at_stop: AtStop::EndsProcesses,
            ..
        }) => StopMode::Gateway,
        Some(Gateway {
            at_stop: AtStop::LeavesProcesses,
            ..
        })
        | None => StopMode::ProcessGroup,
    }
}

#[cfg(unix)]
fn bootstrap_stop_mode() -> StopMode {
    match running_gateway() {
        Ok(running) => stop_mode_of(running.as_ref()),
        Err(error) => {
            crate::ui::warning(format!(
                "Couldn't find out which Forge is running, so systemd ends all of its processes: {}",
                diagnostics::chain(&error)
            ));
            StopMode::ProcessGroup
        }
    }
}

#[cfg(not(unix))]
const fn bootstrap_stop_mode() -> StopMode {
    StopMode::ProcessGroup
}

pub(crate) fn prepare_bootstrap_stop() -> Result<(), AutostartError> {
    if uses_systemd()? {
        write_unit(bootstrap_stop_mode())?;
        sys::run("systemctl", &["--user", "daemon-reload"])?;
    }
    Ok(())
}

pub(crate) fn prepare_automatic_stop() -> Result<(), AutostartError> {
    if uses_systemd()? {
        stop_installed_unit_by(bootstrap_stop_mode())?;
    }
    Ok(())
}

pub(crate) fn finish_automatic_stop() -> Result<(), AutostartError> {
    if uses_systemd()? {
        stop_installed_unit_by(StopMode::Gateway)?;
    }
    Ok(())
}

fn run_command(forge: &Path) -> String {
    format!("\"{}\"", forge.display())
}

#[derive(Debug)]
pub(crate) enum Autostart {
    Systemd(Linger),
    SignIn,
    #[cfg(target_os = "macos")]
    Launchd,
    DesktopSession,
    Cron,
    WindowsSignIn,
    Manual,
}

impl std::fmt::Display for Autostart {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Systemd(Linger::AlreadyOn | Linger::TurnedOn) => {
                "starts when this computer starts (systemd)"
            }
            Self::Systemd(Linger::Off { .. }) => "starts at login (systemd)",
            Self::SignIn => "starts at sign-in",
            #[cfg(target_os = "macos")]
            Self::Launchd => "starts at login (launchd)",
            Self::DesktopSession => "starts when you log in to the desktop",
            Self::Cron => "starts when this computer starts (cron)",
            Self::WindowsSignIn => "starts when you sign in to Windows",
            Self::Manual => {
                "start it with `ae forge start` after a restart (there is no systemd user session, desktop session or crontab here to start it)"
            }
        })
    }
}

fn linger_record() -> Result<PathBuf, LocateError> {
    Ok(paths::layout(App::Forge)?.state().join("linger"))
}

pub(crate) fn remember_linger(user: &str) -> Result<(), LingerError> {
    linger::remember(
        user,
        &linger_record().map_err(|source| LingerError::Locate(Box::new(source)))?,
    )
}

#[cfg(target_os = "macos")]
pub(crate) fn kept_search_path() -> Option<String> {
    std::env::var_os("PATH").and_then(|path| service_path(&path, &std::env::temp_dir()).kept)
}

fn cron_record() -> Result<PathBuf, LocateError> {
    Ok(paths::layout(App::Forge)?.state().join("cron"))
}

fn remove_cron_entry() -> Result<(), AutostartError> {
    cron::remove(&cron_record()?).map_err(|source| AutostartError::Cron(Box::new(source)))
}

fn session_entry() -> Result<PathBuf, AutostartError> {
    Ok(session::entry_path(
        &artisan_paths::xdg_config().map_err(AutostartError::SessionFolder)?,
    ))
}

fn remove_session_entry() -> Result<(), AutostartError> {
    let entry = session_entry()?;
    let text = match std::fs::read_to_string(&entry) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(source) => {
            return Err(AutostartError::ReadSessionEntry {
                path: entry,
                source,
            });
        }
    };
    if our_forges()?
        .iter()
        .any(|forge| session::entry_runs(&text, forge))
    {
        sys::remove(&entry).map_err(AutostartError::RemoveSessionEntry)?;
    }
    Ok(())
}

fn start_without_systemd(forge: &Path) -> Result<Autostart, AutostartError> {
    let log = log_file()?;
    if session::exists() {
        remove_cron_entry()?;
        sys::write(&session_entry()?, &session::entry_text(forge, &log))
            .map_err(AutostartError::WriteSessionEntry)?;
        return Ok(Autostart::DesktopSession);
    }
    remove_session_entry()?;
    let mut environment = chosen_directories(&[
        "XDG_DATA_HOME",
        "XDG_CONFIG_HOME",
        "XDG_STATE_HOME",
        "XDG_CACHE_HOME",
    ]);
    if let Some(path) = std::env::var_os("PATH")
        .and_then(|installer| service_path(&installer, &std::env::temp_dir()).kept)
    {
        environment.push(("PATH", PathBuf::from(path)));
    }
    let record = cron_record()?;
    let scheduled =
        cron::entry(forge, &log, &environment).and_then(|entry| cron::install(&entry, &record));
    match scheduled {
        Ok(cron::Installed::Yes) => Ok(Autostart::Cron),
        Ok(cron::Installed::NoCrontab) => Ok(Autostart::Manual),
        Err(error) => {
            crate::ui::warning(format!(
                "Couldn't add Forge to the crontab: {}",
                diagnostics::chain(&error)
            ));
            Ok(Autostart::Manual)
        }
    }
}

fn start_with_systemd() -> Result<Autostart, AutostartError> {
    remove_session_entry()?;
    remove_cron_entry()?;
    write_unit(StopMode::Gateway)?;
    sys::run("systemctl", &["--user", "daemon-reload"])?;
    sys::run("systemctl", &["--user", "enable", UNIT])?;
    let linger = linger::keep_running(&linger_record()?);
    if let Linger::Off { user, error } = &linger {
        crate::ui::warning(format!(
            "Forge stops when you log out and waits for your next login after a restart: {}. To keep it running, run `sudo loginctl enable-linger {user}`",
            diagnostics::chain(error)
        ));
    }
    Ok(Autostart::Systemd(linger))
}

fn wsl_distro() -> Option<String> {
    std::env::var_os("WSL_DISTRO_NAME")
        .filter(|_| crate::platform::in_wsl())
        .map(|distro| distro.to_string_lossy().into_owned())
}

fn start_from_windows(distro: &str, inside: Autostart) -> Autostart {
    match windows_sign_in::register(distro) {
        Ok(()) => Autostart::WindowsSignIn,
        Err(error) => {
            crate::ui::warning(format!(
                "Windows won't start Forge in {distro} when you sign in: {}",
                diagnostics::chain(&error)
            ));
            inside
        }
    }
}

pub(crate) fn enable_autostart() -> Result<Autostart, AutostartError> {
    let forge = paths::binary(App::Forge)?;
    if let Some(distro) = wsl_distro() {
        let inside = if systemd_available() {
            start_with_systemd()?
        } else {
            start_without_systemd(&forge)?
        };
        Ok(start_from_windows(&distro, inside))
    } else if systemd_available() {
        start_with_systemd()
    } else if cfg!(windows) {
        sys::run(
            "reg.exe",
            &[
                "add",
                RUN_KEY,
                "/v",
                RUN_VALUE,
                "/d",
                &run_command(&forge),
                "/f",
            ],
        )?;
        Ok(Autostart::SignIn)
    } else if cfg!(target_os = "linux") {
        start_without_systemd(&forge)
    } else {
        #[cfg(target_os = "macos")]
        return enable_launch_agent(&forge).map(|()| Autostart::Launchd);
        #[cfg(not(target_os = "macos"))]
        Ok(Autostart::Manual)
    }
}

#[cfg(target_os = "macos")]
fn enable_launch_agent(forge: &Path) -> Result<(), AutostartError> {
    let agent = launchd::agent_path(&artisan_paths::home().map_err(AutostartError::Home)?);
    let path =
        std::env::var_os("PATH").map(|installer| service_path(&installer, &std::env::temp_dir()));
    for left_out in path.iter().flat_map(|path| &path.unrepresentable) {
        crate::ui::warning(format!(
            "Forge's launch agent leaves {} off its PATH because a property list can't hold a folder name that isn't Unicode",
            left_out.to_string_lossy()
        ));
    }
    let text = launchd::agent_text(
        forge,
        &log_file()?,
        path.as_ref().and_then(|path| path.kept.as_deref()),
    );
    sys::write(&agent, &text).map_err(AutostartError::WriteAgent)
}

#[cfg(target_os = "macos")]
fn disable_launch_agent() -> Result<(), AutostartError> {
    match our_agent()? {
        Some((agent, _)) => sys::remove(&agent).map_err(AutostartError::RemoveAgent),
        None => Ok(()),
    }
}

fn our_forges() -> Result<[PathBuf; 2], LocateError> {
    let name = App::Forge.binary_name();
    Ok([
        paths::install_dir(App::Forge)?.join(&name),
        paths::legacy_dir(App::Forge)?.join(name),
    ])
}

#[cfg(target_os = "macos")]
struct Job {
    target: String,
    pid: Option<u32>,
}

#[cfg(target_os = "macos")]
fn launchd_user() -> Result<String, UnloadAgentError> {
    Ok(sys::output("id", &["-u"])
        .map_err(UnloadAgentError::User)?
        .trim()
        .to_owned())
}

#[cfg(target_os = "macos")]
fn loaded_job(target: &str) -> Result<Option<String>, UnloadAgentError> {
    match sys::output("launchctl", &["print", target]) {
        Ok(job) => Ok(Some(job)),
        Err(RunError::Failed { status, .. })
            if status.code().is_some_and(launchd::means_not_loaded) =>
        {
            Ok(None)
        }
        Err(source) => Err(UnloadAgentError::Inspect {
            target: target.to_owned(),
            source,
        }),
    }
}

#[cfg(target_os = "macos")]
fn our_job() -> Result<Option<Job>, UnloadAgentError> {
    let target = launchd::target(&launchd_user()?);
    let Some(job) = loaded_job(&target)? else {
        return Ok(None);
    };
    Ok(our_forges()?
        .iter()
        .any(|forge| launchd::job_runs(&job, forge))
        .then(|| Job {
            target,
            pid: launchd::job_pid(&job),
        }))
}

#[cfg(target_os = "macos")]
pub(crate) fn unload_launch_agent() -> Result<(), UnloadAgentError> {
    our_job()?.map_or(Ok(()), |job| unload(&job))
}

#[cfg(target_os = "macos")]
fn unload(job: &Job) -> Result<(), UnloadAgentError> {
    sys::run("launchctl", &["bootout", &job.target]).map_err(|source| {
        UnloadAgentError::Unload {
            target: job.target.clone(),
            source,
        }
    })?;
    let started = Instant::now();
    loop {
        if loaded_job(&job.target)?.is_none() {
            return Ok(());
        }
        if started.elapsed() >= FORCE_DEADLINE {
            return Err(UnloadAgentError::StillLoaded {
                target: job.target.clone(),
            });
        }
        std::thread::sleep(POLL);
    }
}

#[cfg(target_os = "macos")]
enum Launched {
    Supervised(u32),
    Unsupervised(RunError),
}

#[cfg(target_os = "macos")]
fn our_agent() -> Result<Option<(PathBuf, String)>, AutostartError> {
    let agent = launchd::agent_path(&artisan_paths::home().map_err(AutostartError::Home)?);
    let text = match std::fs::read_to_string(&agent) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(source) => {
            return Err(AutostartError::ReadAgent {
                path: agent,
                source,
            });
        }
    };
    Ok(our_forges()?
        .iter()
        .any(|forge| launchd::agent_runs(&text, forge))
        .then_some((agent, text)))
}

#[cfg(target_os = "macos")]
fn launch_supervised(forge: &Path, log: &Path) -> Result<Option<Launched>, SuperviseError> {
    let Some((agent, written)) = our_agent()? else {
        return Ok(None);
    };
    let current = launchd::agent_text(forge, log, launchd::agent_search_path(&written).as_deref());
    if current != written {
        sys::write(&agent, &current).map_err(AutostartError::WriteAgent)?;
    }
    if let Some(job) = our_job()? {
        unload(&job)?;
    }
    let user = launchd_user()?;
    let target = launchd::target(&user);
    if let Err(error) = sys::run(
        "launchctl",
        &[
            "bootstrap",
            &launchd::domain(&user),
            &agent.to_string_lossy(),
        ],
    ) {
        return Ok(Some(Launched::Unsupervised(error)));
    }
    let started = Instant::now();
    loop {
        if let Some(pid) = loaded_job(&target)?.as_deref().and_then(launchd::job_pid) {
            return Ok(Some(Launched::Supervised(pid)));
        }
        if started.elapsed() >= FORCE_DEADLINE {
            return Err(SuperviseError::NotStarted { target });
        }
        std::thread::sleep(POLL);
    }
}

#[cfg(target_os = "macos")]
fn launch(forge: &Path, log: &Path) -> Result<u32, StartError> {
    match launch_supervised(forge, log)? {
        Some(Launched::Supervised(pid)) => return Ok(pid),
        Some(Launched::Unsupervised(error)) => crate::ui::warning(format!(
            "launchd couldn't start Forge, so Forge isn't restarted if it stops unexpectedly until you next log in: {}",
            diagnostics::chain(&error)
        )),
        None => {}
    }
    Ok(launch_detached(forge, log)?)
}

#[cfg(not(target_os = "macos"))]
fn launch(forge: &Path, log: &Path) -> Result<u32, StartError> {
    Ok(launch_detached(forge, log)?)
}

fn launch_detached(forge: &Path, log: &Path) -> Result<u32, SpawnError> {
    sys::spawn_detached(
        Command::new(forge)
            .env_remove("LD_LIBRARY_PATH")
            .arg("--log")
            .arg(log)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null()),
    )
}

#[cfg(target_os = "macos")]
fn stop_supervised(pid: u32, data: &Path) -> Result<bool, StopError> {
    let Some(job) = our_job().map_err(SuperviseError::from)? else {
        return Ok(false);
    };
    unload(&job).map_err(SuperviseError::from)?;
    let Some(supervised) = job.pid else {
        return Ok(false);
    };
    if !wait_stopped(supervised, data, STOP_DEADLINE + FORCE_DEADLINE)? {
        return Err(StopError::Unloaded { pid: supervised });
    }
    if supervised != pid {
        return Ok(false);
    }
    sys::remove(&pid_file()?).map_err(StopError::Clear)?;
    sys::remove(&data.join("forge.pid")).map_err(StopError::Clear)?;
    Ok(true)
}

fn stop_started(pid: u32, data: &Path) -> Result<(), StopError> {
    #[cfg(target_os = "macos")]
    if stop_supervised(pid, data)? {
        return Ok(());
    }
    if process_exists(pid) {
        stop_process(pid, data)
    } else {
        Ok(())
    }
}

pub(crate) fn disable_autostart() -> Result<(), AutostartError> {
    if unit_is_ours()? {
        let manager = systemd_available();
        if manager {
            sys::run("systemctl", &["--user", "disable", UNIT])?;
        }
        sys::remove(&wants_link().map_err(UnitError::Config)?).map_err(AutostartError::Remove)?;
        sys::remove(&unit_path().map_err(UnitError::Config)?).map_err(AutostartError::Remove)?;
        if manager {
            sys::run("systemctl", &["--user", "daemon-reload"])?;
        }
    }
    if let Some(distro) = wsl_distro() {
        windows_sign_in::unregister(&distro)
            .map_err(|error| AutostartError::WindowsSignIn(Box::new(error)))?;
    }
    if cfg!(target_os = "linux") {
        linger::undo(&linger_record()?).map_err(|error| AutostartError::Linger(Box::new(error)))?;
        remove_session_entry()?;
        remove_cron_entry()?;
    }
    if cfg!(windows) && run_entry()?.is_some_and(|command| command == run_command_of_forge()) {
        sys::run("reg.exe", &["delete", RUN_KEY, "/v", RUN_VALUE, "/f"])?;
    }
    #[cfg(target_os = "macos")]
    disable_launch_agent()?;
    Ok(())
}

fn run_command_of_forge() -> String {
    App::Forge
        .binary()
        .map_or_else(|_| String::new(), |forge| run_command(&forge))
}

fn run_entry() -> Result<Option<String>, RunError> {
    let value = sys::powershell(&format!(
        "$v = (Get-ItemProperty -Path {key} -Name {name} -ErrorAction SilentlyContinue).{name}; if ($v) {{ $v }}",
        key = sys::ps_string(r"HKCU:\Software\Microsoft\Windows\CurrentVersion\Run"),
        name = sys::ps_string(RUN_VALUE),
    ))?;
    let value = value.trim();
    Ok((!value.is_empty()).then(|| value.to_owned()))
}

fn operation_lock() -> Result<std::fs::File, OperationLockError> {
    let directory = data()?;
    let path = directory.join("service.lock");
    let lock = |source| OperationLockError::Lock {
        path: path.clone(),
        source,
    };
    std::fs::create_dir_all(&directory).map_err(lock)?;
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
            crate::ui::info("Waiting for another ae to finish starting or stopping Forge");
            file.lock().map_err(lock)?;
        }
        Err(std::fs::TryLockError::Error(source)) => return Err(lock(source)),
    }
    Ok(file)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Readiness {
    Recorded,
    Listening,
}

pub(crate) fn start(readiness: Readiness) -> Result<Option<u32>, StartError> {
    let _operation = operation_lock()?;
    start_unlocked(readiness)
}

fn start_unlocked(readiness: Readiness) -> Result<Option<u32>, StartError> {
    if uses_systemd()? {
        repair_unit().map_err(StartError::Repair)?;
        if !systemd_active().map_err(StartError::Systemctl)? {
            leftovers::clear(UNIT)?;
        }
        sys::run("systemctl", &["--user", "start", UNIT]).map_err(StartError::Systemctl)?;
        if !systemd_active().map_err(StartError::Systemctl)? {
            return Err(StartError::Inactive { log: recent_log() });
        }
        return Ok(None);
    }
    if let Some(pid) = running_pid().map_err(StartError::Running)? {
        return Err(StartError::AlreadyRunning { pid });
    }
    let forge = paths::binary(App::Forge)?;
    if !forge.is_file() {
        return Err(StartError::NotInstalled);
    }
    let listen = configured()?;
    let address = listen.unrecorded();
    let readiness = match listen {
        ForgeListen::At(address) if address.port() != 0 && listening(address) => {
            return Err(StartError::Occupied { address });
        }
        ForgeListen::FirstFree { .. } if listening(address) => Readiness::Recorded,
        ForgeListen::At(_) | ForgeListen::FirstFree { .. } => readiness,
    };
    let data = data()?;
    std::fs::create_dir_all(&data).map_err(|source| StartError::CreateData {
        path: data.clone(),
        source,
    })?;
    sys::remove(&pid_file()?).map_err(StartError::Clear)?;
    sys::remove(&data.join("forge.pid")).map_err(StartError::Clear)?;
    sys::remove(&data.join(STOP_FILE)).map_err(StartError::Clear)?;
    let paths = paths::layout(App::Forge)?;
    if let Err(error) = paths.migrate_diagnostics() {
        tracing::warn!(error = %diagnostics::chain(&error), "migrate Forge's diagnostic files");
    }
    artisan_paths::private::create_directories(paths.state()).map_err(|source| {
        StartError::CreateLogDirectory {
            path: paths.state().to_owned(),
            source,
        }
    })?;
    let log = paths.state().join("forge.log");
    let pid = launch(&forge, &log)?;
    match wait_ready(pid, address, readiness, &log) {
        Ok(Ready::Recorded) => {}
        Ok(Ready::Serving) => {
            let recorded = pid_file()?;
            std::fs::write(&recorded, pid.to_string()).map_err(|source| StartError::RecordPid {
                path: recorded,
                source,
            })?;
        }
        Err(error) => {
            if let Err(stopping) = stop_started(pid, &data) {
                return Err(StartError::NotReadyNorStopped {
                    source: error,
                    stopping: diagnostics::chain(&stopping),
                });
            }
            return Err(error.into());
        }
    }
    Ok(Some(pid))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Startup {
    Ready,
    Serving,
    Starting,
    Exited,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ready {
    Recorded,
    Serving,
}

#[derive(Debug, PartialEq, Eq)]
enum Verdict {
    Ready,
    Waiting,
    Exited,
    Stalled,
}

struct StartWatch {
    logged: u64,
    since: Instant,
}

impl StartWatch {
    const fn new(logged: u64, now: Instant) -> Self {
        Self { logged, since: now }
    }

    fn observe(&mut self, startup: Startup, logged: u64, now: Instant) -> Verdict {
        match startup {
            Startup::Ready | Startup::Serving => return Verdict::Ready,
            Startup::Exited => return Verdict::Exited,
            Startup::Starting => {}
        }
        if logged != self.logged {
            self.logged = logged;
            self.since = now;
            Verdict::Waiting
        } else if now.duration_since(self.since) >= STALL_DEADLINE {
            Verdict::Stalled
        } else {
            Verdict::Waiting
        }
    }
}

fn judge(
    readiness: Readiness,
    recorded: bool,
    alive: bool,
    listening: impl FnOnce() -> bool,
) -> Startup {
    if recorded {
        Startup::Ready
    } else if !alive {
        Startup::Exited
    } else if readiness == Readiness::Listening && listening() {
        Startup::Serving
    } else {
        Startup::Starting
    }
}

fn startup(pid: u32, address: SocketAddr, readiness: Readiness) -> Result<Startup, PidError> {
    Ok(judge(
        readiness,
        recorded_pid()? == Some(pid),
        process_exists(pid),
        || listening(address),
    ))
}

fn log_length(log: &Path) -> Result<u64, NotReadyError> {
    match std::fs::metadata(log) {
        Ok(metadata) => Ok(metadata.len()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(0),
        Err(source) => Err(NotReadyError::Log {
            path: log.to_owned(),
            source,
        }),
    }
}

fn wait_ready(
    pid: u32,
    address: SocketAddr,
    readiness: Readiness,
    log: &Path,
) -> Result<Ready, NotReadyError> {
    let mut watch = StartWatch::new(log_length(log)?, Instant::now());
    loop {
        let now = startup(pid, address, readiness)
            .map_err(|source| NotReadyError::Recorded { pid, source })?;
        match watch.observe(now, log_length(log)?, Instant::now()) {
            Verdict::Ready if now == Startup::Serving => return Ok(Ready::Serving),
            Verdict::Ready => return Ok(Ready::Recorded),
            Verdict::Exited => {
                return Err(NotReadyError::Exited {
                    pid,
                    log: recent_log(),
                });
            }
            Verdict::Stalled => {
                return Err(NotReadyError::Stalled {
                    pid,
                    log: recent_log(),
                });
            }
            Verdict::Waiting => std::thread::sleep(POLL),
        }
    }
}

fn systemd_active() -> Result<bool, RunError> {
    match sys::output("systemctl", &["--user", "is-active", "--quiet", UNIT]) {
        Ok(_active) => Ok(true),
        Err(RunError::Failed { .. }) => Ok(false),
        Err(error) => Err(error),
    }
}

fn recent_log() -> String {
    let text = match uses_systemd() {
        Err(error) => format!(
            "(finding out whether systemd runs Forge failed: {})",
            diagnostics::chain(&error)
        ),
        Ok(true) => sys::output(
            "journalctl",
            &["--user", "-u", UNIT, "-n", "15", "--no-pager", "-o", "cat"],
        )
        .unwrap_or_else(|error| format!("(journalctl failed: {})", diagnostics::chain(&error))),
        Ok(false) => match log_file().map(std::fs::read_to_string) {
            Ok(Ok(text)) => {
                let lines: Vec<&str> = text.lines().collect();
                lines[lines.len().saturating_sub(15)..].join("\n")
            }
            Ok(Err(error)) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
            Ok(Err(error)) => format!("(reading the log failed: {error})"),
            Err(error) => format!("(finding the log failed: {})", diagnostics::chain(&error)),
        },
    };
    if text.trim().is_empty() {
        String::new()
    } else {
        format!("; its log ends with:\n{}", text.trim_end())
    }
}

pub(crate) fn stop() -> Result<bool, StopError> {
    let _operation = operation_lock()?;
    stop_unlocked()
}

fn stop_unlocked() -> Result<bool, StopError> {
    if uses_systemd()? {
        let was = is_running().map_err(StopError::Running)?;
        sys::run("systemctl", &["--user", "stop", UNIT]).map_err(StopError::Systemctl)?;
        return Ok(was);
    }
    let Some(pid) = running_pid().map_err(StopError::Running)? else {
        #[cfg(target_os = "macos")]
        unload_launch_agent().map_err(SuperviseError::from)?;
        return Ok(false);
    };
    stop_started(pid, &data()?)?;
    Ok(true)
}

fn stop_process(pid: u32, data: &Path) -> Result<(), StopError> {
    let ended = end_process(
        pid,
        data,
        Patience {
            asked: STOP_DEADLINE,
            forced: FORCE_DEADLINE,
        },
    )?;
    if ended == Ended::Forced {
        crate::ui::warning(format!(
            "Forge (pid {pid}) didn't stop within {}, so it was forced to stop",
            crate::ui::count(STOP_DEADLINE.as_secs(), "second", "seconds")
        ));
    }
    sys::remove(&pid_file()?).map_err(StopError::Clear)?;
    sys::remove(&data.join("forge.pid")).map_err(StopError::Clear)?;
    sys::remove(&data.join(STOP_FILE)).map_err(StopError::Clear)
}

#[derive(Clone, Copy)]
struct Patience {
    asked: Duration,
    forced: Duration,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ended {
    WhenAsked,
    Forced,
}

fn end_process(pid: u32, data: &Path, patience: Patience) -> Result<Ended, StopError> {
    if cfg!(windows) {
        std::fs::write(data.join(STOP_FILE), pid.to_string())
            .map_err(|source| StopError::Ask { pid, source })?;
    } else {
        sys::run("kill", &["-TERM", &pid.to_string()])
            .map_err(|source| StopError::Signal { pid, source })?;
    }
    if wait_stopped(pid, data, patience.asked)? {
        return Ok(Ended::WhenAsked);
    }
    force(pid)?;
    if wait_stopped(pid, data, patience.forced)? {
        Ok(Ended::Forced)
    } else {
        Err(StopError::Survived { pid })
    }
}

fn force(pid: u32) -> Result<(), StopError> {
    let id = pid.to_string();
    let forced = if cfg!(windows) {
        sys::run("taskkill.exe", &["/PID", &id, "/T", "/F"])
    } else {
        match sys::run("kill", &["-KILL", "--", &format!("-{id}")]) {
            Err(RunError::Failed { .. }) => sys::run("kill", &["-KILL", &id]),
            whole_group => whole_group,
        }
    };
    match forced {
        Err(RunError::Failed { .. }) if !process_exists(pid) => Ok(()),
        forced => forced.map_err(|source| StopError::Force { pid, source }),
    }
}

fn data_released(pid: u32, data: &Path) -> Result<bool, StopError> {
    match forge_http::lock_data_dir(data) {
        Ok(_released) => Ok(true),
        Err(forge_http::LockDataError::Held { .. }) => Ok(false),
        Err(
            source @ (forge_http::LockDataError::Open { .. }
            | forge_http::LockDataError::Lock { .. }),
        ) => Err(StopError::Release { pid, source }),
    }
}

fn wait_stopped(pid: u32, data: &Path, deadline: Duration) -> Result<bool, StopError> {
    let started = Instant::now();
    loop {
        if !process_exists(pid) && data_released(pid, data)? {
            return Ok(true);
        }
        if started.elapsed() >= deadline {
            return Ok(false);
        }
        std::thread::sleep(POLL);
    }
}

pub(crate) fn restart() -> Result<Option<u32>, RestartError> {
    let _operation = operation_lock()?;
    if uses_systemd()? && repaired_unit()?.is_none() {
        sys::run("systemctl", &["--user", "restart", UNIT]).map_err(RestartError::Systemctl)?;
        if !systemd_active().map_err(RestartError::Systemctl)? {
            return Err(RestartError::Inactive { log: recent_log() });
        }
        return Ok(None);
    }
    stop_unlocked()?;
    Ok(start_unlocked(Readiness::Recorded)?)
}

pub(crate) fn is_running() -> Result<bool, RunningError> {
    if uses_systemd()? {
        systemd_active().map_err(RunningError::Systemd)
    } else {
        Ok(running_pid()?.is_some())
    }
}

pub(crate) fn pid_file() -> Result<PathBuf, LocateError> {
    let paths = paths::layout(App::Forge)?;
    let directory = if paths.uses_xdg() {
        paths
            .runtime()
            .map_err(|source| LocateError::new(App::Forge, source))?
            .into_path()
    } else {
        paths.data().to_owned()
    };
    Ok(directory.join("forge.pid"))
}

fn recorded_pid() -> Result<Option<u32>, PidError> {
    let path = pid_file()?;
    let current = read_pid(&path)?;
    let legacy = data()?.join("forge.pid");
    if current.is_none() && path != legacy {
        return read_pid(&legacy);
    }
    Ok(current)
}

fn read_pid(path: &Path) -> Result<Option<u32>, PidError> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(source) => {
            return Err(PidError::Read {
                path: path.to_owned(),
                source,
            });
        }
    };
    let recorded = text.trim();
    if recorded.is_empty() {
        return Ok(None);
    }
    recorded
        .parse()
        .map(Some)
        .map_err(|source| PidError::Parse {
            path: path.to_owned(),
            text: recorded.to_owned(),
            source,
        })
}

pub(crate) fn running_pid() -> Result<Option<u32>, RunningError> {
    let Some(pid) = recorded_pid()? else {
        return Ok(None);
    };
    let Some(process) = crate::platform::running(pid) else {
        return Ok(None);
    };
    #[cfg(unix)]
    if running_gateway()?.is_some_and(|gateway| gateway.pid == pid) {
        return Ok(Some(pid));
    }
    let forge = App::Forge.binary().map_err(RunningError::Program)?;
    Ok(same_path(&process.executable, &forge).then_some(pid))
}

fn same_path(left: &Path, right: &Path) -> bool {
    match (left.canonicalize(), right.canonicalize()) {
        (Ok(left), Ok(right)) => left == right,
        _ => crate::platform::same_executable(left, right),
    }
}

fn process_exists(pid: u32) -> bool {
    crate::platform::running(pid).is_some()
}

pub(crate) fn listening(address: SocketAddr) -> bool {
    let address = if address.ip().is_unspecified() {
        SocketAddr::from(([127, 0, 0, 1], address.port()))
    } else {
        address
    };
    TcpStream::connect_timeout(&address, Duration::from_secs(1)).is_ok()
}

#[cfg(test)]
#[path = "../tests/service/unit.rs"]
mod tests;
