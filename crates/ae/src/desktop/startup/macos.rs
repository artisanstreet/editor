use super::daemon::{LABEL, plist};
use crate::desktop::task::{BeforeSignIn, Startup};
use crate::sys::{self, RemoveError, RunError, WriteError};
use desktop_service::platform::{Current, Platform as _, Service as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const PLACE: &str = "/Library/LaunchDaemons/com.artisanstreet.forge.startup.plist";
const LAUNCHCTL: &str = "/bin/launchctl";
const UNLOAD: Duration = Duration::from_secs(20);
const POLL: Duration = Duration::from_millis(100);

#[derive(Debug, thiserror::Error)]
pub(crate) enum DescribeError {
    #[error(transparent)]
    Locate(#[from] crate::paths::LocateError),
    #[error("find the name of the current user")]
    User(#[source] RunError),
    #[error("find the home folder")]
    Home(#[source] artisan_paths::EnvPathError),
}

#[derive(Debug, thiserror::Error)]
pub(in crate::desktop) enum StartupError {
    #[error("write Forge's startup entry")]
    Write(#[source] WriteError),
    #[error("protect Forge's startup entry")]
    Protect(#[source] std::io::Error),
    #[error("load Forge's startup entry")]
    Load(#[source] RunError),
    #[error("unload Forge's startup entry")]
    Unload(#[source] RunError),
    #[error("Forge's startup entry did not unload in time")]
    StillLoaded,
    #[error("remove Forge's startup entry")]
    Remove(#[source] RemoveError),
}

pub(in crate::desktop) struct Paused {
    was_loaded: bool,
}

impl Paused {
    pub(in crate::desktop) fn resume(self) -> Result<(), StartupError> {
        if self.was_loaded { load() } else { Ok(()) }
    }
}

fn target() -> String {
    format!("system/{LABEL}")
}

fn loaded() -> bool {
    sys::run(LAUNCHCTL, &["print", &target()]).is_ok()
}

fn load() -> Result<(), StartupError> {
    sys::run(LAUNCHCTL, &["bootstrap", "system", PLACE]).map_err(StartupError::Load)
}

fn unload() -> Result<bool, StartupError> {
    if !loaded() {
        return Ok(false);
    }
    sys::run(LAUNCHCTL, &["bootout", &target()]).map_err(StartupError::Unload)?;
    let started = Instant::now();
    while loaded() {
        if started.elapsed() >= UNLOAD {
            return Err(StartupError::StillLoaded);
        }
        std::thread::sleep(POLL);
    }
    Ok(true)
}

pub(in crate::desktop) fn closed_place() -> PathBuf {
    PathBuf::from("/Library/PrivilegedHelperTools")
}

pub(in crate::desktop) fn describe() -> Result<Startup, DescribeError> {
    let user = sys::output("id", &["-un"])
        .map_err(DescribeError::User)?
        .trim()
        .to_owned();
    let home = artisan_paths::home().map_err(DescribeError::Home)?;
    let search_path = crate::service::kept_search_path();
    Ok(Startup::Keep(super::keep(user, home, search_path)?))
}

#[expect(
    clippy::unnecessary_wraps,
    reason = "the other systems can't always tell, and every system answers alike"
)]
pub(in crate::desktop) fn registered() -> Option<bool> {
    Some(Path::new(PLACE).is_file())
}

pub(in crate::desktop) fn registered_alone() -> bool {
    Path::new(PLACE).is_file()
}

pub(in crate::desktop) fn pause() -> Result<Paused, StartupError> {
    Ok(Paused {
        was_loaded: unload()?,
    })
}

pub(in crate::desktop) fn register(startup: &Startup) -> Result<BeforeSignIn, StartupError> {
    use std::os::unix::fs::PermissionsExt as _;
    let Startup::Keep(keep) = startup;
    unload()?;
    let place = Path::new(PLACE);
    sys::write(place, &plist(&Current::service().program(), keep)).map_err(StartupError::Write)?;
    std::fs::set_permissions(place, std::fs::Permissions::from_mode(0o644))
        .map_err(StartupError::Protect)?;
    load()?;
    Ok(BeforeSignIn::Ready)
}

pub(in crate::desktop) fn unregister() -> Result<(), StartupError> {
    unload()?;
    sys::remove(Path::new(PLACE)).map_err(StartupError::Remove)
}
