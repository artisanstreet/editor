pub(crate) mod elevation;
#[cfg(target_os = "macos")]
mod permissions;
mod startup;
pub(crate) mod task;
#[cfg(target_os = "linux")]
mod traces;

use crate::paths::{self, LocateError};
use crate::ui;
use artisan_api::desktop::computer::{Admission, Allowed, EXTENSION, Report, State};
use artisan_paths::App;
use desktop_service::{
    broker::{LoadSettingsError, Settings},
    ipc::Access,
    platform::{Current, Platform as _, Service as _, ServiceStatus},
};
use elevation::ElevateError;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::process::Command;
use task::{BeforeSignIn, Finished, Firewall, Install, Program, Task};

pub(crate) const ARCHIVE: &str = "desktop.tar";
const INSTALL_REASON: &str = "Remote Desktops for Artisan Editor needs administrator rights once: it installs the service that shows the lock, sign-in and administrator screens, and lets Forge start before you sign in.";
const REMOVE_REASON: &str =
    "Artisan needs administrator rights once to remove the remote desktop service.";
const ACCESS_REASON: &str = "Artisan needs administrator rights to change who may connect to this computer when nobody is there to approve.";

type ServiceError = <<Current as desktop_service::platform::Platform>::Service as desktop_service::platform::Service>::Error;
type PlatformError = <Current as desktop_service::platform::Platform>::Error;

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum AccessArg {
    Ask,
    Unattended,
}

impl From<AccessArg> for Access {
    fn from(access: AccessArg) -> Self {
        match access {
            AccessArg::Ask => Self::AskSomeone,
            AccessArg::Unattended => Self::Unattended,
        }
    }
}

impl From<AccessArg> for Admission {
    fn from(access: AccessArg) -> Self {
        match access {
            AccessArg::Ask => Self::Ask,
            AccessArg::Unattended => Self::Unattended,
        }
    }
}

impl From<Access> for AccessArg {
    fn from(access: Access) -> Self {
        match access {
            Access::AskSomeone => Self::Ask,
            Access::Unattended => Self::Unattended,
        }
    }
}

#[derive(clap::Subcommand)]
pub(crate) enum DesktopCommand {
    #[command(about = "Whether remote desktop is set up here, and who may connect")]
    Status,
    #[command(
        visible_aliases = ["repair", "update"],
        about = "Set up, update or repair remote desktop (asks for administrator rights once)"
    )]
    Install {
        #[arg(
            long,
            value_name = "WHO",
            help = "Ask someone at this computer to approve each viewer, or allow unattended access"
        )]
        access: Option<AccessArg>,
    },
    #[command(about = "Choose whether someone at this computer must approve each viewer")]
    Access {
        #[arg(value_enum)]
        access: AccessArg,
    },
    #[command(about = "Ask macOS for every permission remote desktop still needs")]
    Permissions,
    #[command(about = "Remove remote desktop's service and everything it installed")]
    Remove,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum DesktopError {
    #[error(
        "Forge runs inside WSL here, which has no desktop of its own. Install Artisan on Windows and set up remote desktop there"
    )]
    InsideWsl,
    #[error("Forge isn't installed here; run `ae services install`")]
    NoForge,
    #[error(
        "this build of Artisan doesn't carry the remote desktop programs; install a release with `ae services install`"
    )]
    NotCarried,
    #[error("remote desktop isn't set up here; run `ae desktop install`")]
    NotInstalled,
    #[error(transparent)]
    Locate(#[from] LocateError),
    #[error("read which Forge is installed")]
    Installed(#[from] crate::install::InstalledError),
    #[error("check the remote desktop service")]
    Status(#[source] ServiceError),
    #[cfg(target_os = "macos")]
    #[error("ask macOS for the missing permissions")]
    Permissions(#[from] permissions::AskError),
    #[error("find the account that runs Forge")]
    Account(#[source] PlatformError),
    #[error("read {}", path.display())]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("find where Forge records its process")]
    Startup(#[source] startup::DescribeError),
    #[error(transparent)]
    Elevate(#[from] ElevateError),
    #[error("remember that this installation set up remote desktop")]
    Remember(#[source] crate::sys::WriteError),
    #[error("look for the record that this installation set up remote desktop")]
    Recorded(#[source] std::io::Error),
    #[error("forget that this installation set up remote desktop")]
    Forget(#[source] crate::sys::RemoveError),
    #[error("remember that Artisan keeps this account's services running")]
    Linger(#[source] Box<crate::service::LingerError>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Presence {
    Absent,
    Ours,
    AnotherInstallation,
}

fn record() -> Result<PathBuf, LocateError> {
    Ok(paths::layout(App::Forge)?.state().join("desktop-service"))
}

const fn presence(present: bool, recorded: bool) -> Presence {
    match (present, recorded) {
        (false, _) => Presence::Absent,
        (true, true) => Presence::Ours,
        (true, false) => Presence::AnotherInstallation,
    }
}

fn found() -> Result<Presence, DesktopError> {
    let recorded = record()?.try_exists().map_err(DesktopError::Recorded)?;
    Ok(presence(removable()?, recorded))
}

fn status() -> Result<ServiceStatus, DesktopError> {
    Current::service().status().map_err(DesktopError::Status)
}

fn forge_version() -> Result<Option<String>, DesktopError> {
    use crate::install::{Installed, InstalledVersion};
    Ok(match crate::install::installed(App::Forge)? {
        Installed::Present(InstalledVersion::Known(version)) => Some(version),
        Installed::Present(InstalledVersion::Missing | InstalledVersion::Unreadable { .. })
        | Installed::Absent => None,
    })
}

fn archive() -> Result<PathBuf, LocateError> {
    Ok(paths::dir(App::Forge)?.join(ARCHIVE))
}

#[cfg(target_os = "macos")]
fn allowed() -> Allowed {
    permissions::allowed()
}

#[cfg(not(target_os = "macos"))]
const fn allowed() -> Allowed {
    Allowed::Fully
}

fn needs_update(service: Option<&str>, forge: Option<&str>) -> bool {
    matches!((service, forge), (Some(service), Some(forge)) if service != forge)
}

fn access() -> Option<AccessArg> {
    match Settings::load(&Current::settings()) {
        Ok(settings) => Some(settings.access.into()),
        Err(error @ (LoadSettingsError::Read { .. } | LoadSettingsError::Decode { .. })) => {
            tracing::debug!(error = %diagnostics::chain(&error), "read who may connect");
            None
        }
    }
}

fn report(
    service: ServiceStatus,
    forge_version: Option<String>,
    carried: bool,
    access: Option<AccessArg>,
    starts_before_sign_in: Option<bool>,
) -> Report {
    let (state, version) = match service {
        ServiceStatus::Missing => (State::NotInstalled, None),
        ServiceStatus::Stopped { version } => (State::Stopped, Some(version)),
        ServiceStatus::Running { version } => (State::Running, Some(version)),
    };
    let needs_update = needs_update(version.as_deref(), forge_version.as_deref());
    let can_install = carried && forge_version.is_some();
    let access = access
        .filter(|_| state != State::NotInstalled)
        .map(Admission::from);
    Report {
        state,
        version,
        forge_version,
        needs_update,
        can_install,
        access,
        starts_before_sign_in,
        allowed: Allowed::Fully,
    }
}

pub(crate) fn current() -> Result<Report, DesktopError> {
    if crate::platform::in_wsl() {
        return Ok(Report {
            state: State::OnWindows,
            version: None,
            forge_version: forge_version()?,
            needs_update: false,
            can_install: false,
            access: None,
            starts_before_sign_in: None,
            allowed: Allowed::Fully,
        });
    }
    let report = report(
        status()?,
        forge_version()?,
        archive()?.is_file(),
        access(),
        startup::registered(),
    );
    Ok(Report {
        allowed: if report.state == State::Running {
            allowed()
        } else {
            Allowed::Fully
        },
        ..report
    })
}

pub(crate) fn lines(report: &Report) -> Vec<String> {
    let version = report.version.as_deref().unwrap_or("unknown version");
    let mut lines = vec![match report.state {
            State::OnWindows => {
                "Forge runs inside WSL here, which has no desktop of its own. Install Artisan on Windows and set up remote desktop there.".to_owned()
            }
            State::NotInstalled if report.can_install => {
                "Remote desktop isn't set up here. Set it up with `ae desktop install`.".to_owned()
            }
            State::NotInstalled => "Remote desktop isn't set up here.".to_owned(),
            State::Stopped => format!(
                "Remote desktop {version} is installed but its service is stopped. Repair it with `ae desktop repair`."
            ),
            State::Running => match report.allowed {
                Allowed::Fully => format!("Remote desktop {version} is ready."),
                Allowed::OnlyToShow => format!(
                    "Remote desktop {version} can show this Mac but not control it yet. Run `ae desktop permissions` at this Mac and follow the steps it opens."
                ),
                Allowed::NotToShow => format!(
                    "Remote desktop {version} may not show this Mac's screen yet. Run `ae desktop permissions` at this Mac and follow the steps it opens."
                ),
            },
        }];
    if report.needs_update {
        lines.push(
            "It doesn't match the installed Forge. Update it with `ae desktop update`.".to_owned(),
        );
    }
    lines.extend(report.access.map(|access| {
        match access {
            Admission::Ask => "Someone at this computer must approve each viewer.",
            Admission::Unattended => "Your own computers may connect when nobody is here.",
        }
        .to_owned()
    }));
    lines.extend(report.starts_before_sign_in.map(|starts| {
        if starts {
            "Forge starts before you sign in."
        } else {
            "Forge starts when you sign in."
        }
        .to_owned()
    }));
    lines
}

fn show(json: bool) -> Result<(), DesktopError> {
    let report = current()?;
    if json {
        crate::report::write(&report);
    } else {
        for line in lines(&report) {
            ui::print(line);
        }
    }
    Ok(())
}

pub(crate) fn install(access: Option<AccessArg>) -> Result<(), DesktopError> {
    if crate::platform::in_wsl() {
        return Err(DesktopError::InsideWsl);
    }
    let version = forge_version()?.ok_or(DesktopError::NoForge)?;
    let archive = archive()?;
    if !archive.is_file() {
        return Err(DesktopError::NotCarried);
    }
    let program = |path: PathBuf| {
        Program::read(&path).map_err(|source| DesktopError::Read {
            path: path.clone(),
            source,
        })
    };
    let task = Task::Install(Box::new(Install {
        archive: program(archive)?,
        forge: program(paths::binary(App::Forge)?)?,
        owner: Current::account()
            .map_err(DesktopError::Account)?
            .as_str()
            .to_owned(),
        version: version.clone(),
        access: access.map(Access::from),
        startup: startup::describe().map_err(DesktopError::Startup)?,
        firewall: if cfg!(windows) {
            Firewall::Open
        } else {
            Firewall::Leave
        },
    }));
    ui::step(INSTALL_REASON);
    let Finished { before_sign_in } = elevation::run(&task, INSTALL_REASON)?;
    match before_sign_in {
        BeforeSignIn::Ready => {}
        BeforeSignIn::NewlyLingering { user } => {
            crate::service::remember_linger(&user)
                .map_err(|error| DesktopError::Linger(Box::new(error)))?;
        }
        BeforeSignIn::Unavailable { reason } => ui::warning(format!(
            "Forge still waits for you to sign in after a restart: {reason}"
        )),
    }
    crate::sys::write(&record()?, &format!("{version}\n")).map_err(DesktopError::Remember)?;
    match allowed() {
        Allowed::Fully => ui::success(format!("{EXTENSION} {version} is ready.")),
        Allowed::OnlyToShow | Allowed::NotToShow => ui::warning(format!(
            "Remote desktop {version} is installed, but macOS doesn't fully allow it yet. Follow the steps in the window that opened on this Mac before you leave it."
        )),
    }
    Ok(())
}

fn change_access(access: AccessArg) -> Result<(), DesktopError> {
    if crate::platform::in_wsl() {
        return Err(DesktopError::InsideWsl);
    }
    if status()? == ServiceStatus::Missing {
        return Err(DesktopError::NotInstalled);
    }
    ui::step(ACCESS_REASON);
    elevation::run(&Task::Access(access.into()), ACCESS_REASON)?;
    ui::success(match access {
        AccessArg::Ask => "Someone at this computer must now approve each viewer.",
        AccessArg::Unattended => "Your own computers may now connect when nobody is here.",
    });
    Ok(())
}

#[cfg(target_os = "macos")]
fn ask_for_permissions() -> Result<(), DesktopError> {
    if status()? == ServiceStatus::Missing {
        return Err(DesktopError::NotInstalled);
    }
    permissions::guide()?;
    ui::success("macOS asks for the missing permissions on this Mac now.");
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn ask_for_permissions() -> Result<(), DesktopError> {
    if status()? == ServiceStatus::Missing {
        return Err(DesktopError::NotInstalled);
    }
    ui::info("Remote desktop needs no further permissions on this computer.");
    Ok(())
}

fn removable() -> Result<bool, DesktopError> {
    Ok(!crate::platform::in_wsl()
        && (status()? != ServiceStatus::Missing || startup::registered_alone()))
}

pub(crate) fn remove() -> Result<bool, DesktopError> {
    if !removable()? {
        return Ok(false);
    }
    ui::step(REMOVE_REASON);
    elevation::run(&Task::Remove, REMOVE_REASON)?;
    crate::sys::remove(&record()?).map_err(DesktopError::Forget)?;
    #[cfg(target_os = "linux")]
    if let Err(error) = traces::clear() {
        ui::warning(format!(
            "Some desktop settings for agents stay behind: {}",
            diagnostics::chain(&error)
        ));
    }
    ui::success("Removed remote desktop from this computer.");
    Ok(true)
}

pub(crate) fn remove_with_forge() -> Result<(), DesktopError> {
    match found()? {
        Presence::Absent => Ok(()),
        Presence::Ours => remove().map(drop),
        Presence::AnotherInstallation => {
            ui::info(
                "Another installation of Artisan set up remote desktop on this computer, so it stays. `ae desktop remove` removes it.",
            );
            Ok(())
        }
    }
}

pub(crate) fn run(
    command: &DesktopCommand,
    json: bool,
) -> Result<crate::report::Reply, DesktopError> {
    use crate::report::Reply;
    match command {
        DesktopCommand::Status => {
            show(json)?;
            return Ok(Reply::Reported);
        }
        DesktopCommand::Install { access } => install(*access)?,
        DesktopCommand::Access { access } => change_access(*access)?,
        DesktopCommand::Permissions => ask_for_permissions()?,
        DesktopCommand::Remove => {
            if !remove()? {
                ui::info("Remote desktop isn't set up here.");
            }
        }
    }
    Ok(Reply::Complete)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum DesktopChoice {
    Setup,
    Skip,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Person {
    Asked,
    Absent,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Next {
    SetUp,
    Ask,
    Leave,
}

const fn next(
    choice: Option<DesktopChoice>,
    presence: Presence,
    outdated: bool,
    person: Person,
) -> Next {
    match (choice, presence, outdated, person) {
        (Some(DesktopChoice::Setup), _, _, _) | (None, Presence::Ours, true, _) => Next::SetUp,
        (None, Presence::Absent, _, Person::Asked) => Next::Ask,
        (Some(DesktopChoice::Skip), _, _, _)
        | (None, Presence::AnotherInstallation, _, _)
        | (None, Presence::Ours, false, _)
        | (None, Presence::Absent, _, Person::Absent) => Next::Leave,
    }
}

fn through_the_installed_ae() -> Result<(), DesktopError> {
    let ae = paths::binary(App::Ae)?;
    let status = Command::new(&ae)
        .args(["desktop", "install"])
        .status()
        .map_err(|source| ElevateError::Start {
            program: ae.display().to_string(),
            source,
        })?;
    if status.success() {
        Ok(())
    } else {
        Err(ElevateError::Unfinished {
            status,
            detail: String::new(),
        }
        .into())
    }
}

fn settle_after_install(choice: Option<DesktopChoice>, person: Person) -> Result<(), DesktopError> {
    let report = current()?;
    if !report.can_install {
        return Ok(());
    }
    match next(choice, found()?, report.needs_update, person) {
        Next::Leave => Ok(()),
        Next::SetUp => through_the_installed_ae(),
        Next::Ask => {
            let agreed = cliclack::confirm(
                "Set up remote desktop, so your other computers can use this one, also at the lock and sign-in screens? An administrator must approve it once.",
            )
            .initial_value(true)
            .interact()
            .map_err(ui::prompt_error)
            .map_err(ElevateError::from)?;
            if agreed {
                through_the_installed_ae()
            } else {
                Ok(())
            }
        }
    }
}

pub(crate) fn after_install(choice: Option<DesktopChoice>, person: Person) {
    if let Err(error) = settle_after_install(choice, person) {
        ui::warning(format!(
            "Remote desktop isn't ready: {}. Try again with `ae desktop install`.",
            diagnostics::chain(&error)
        ));
    }
}

#[cfg(test)]
#[path = "../tests/desktop/unit.rs"]
mod tests;
