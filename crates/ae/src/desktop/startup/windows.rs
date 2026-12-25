use super::scheduled::{NAME, registration};
use crate::desktop::task::{BeforeSignIn, Startup};
use crate::sys::{self, RunError, ps_string};
use desktop_service::platform::{Current, Platform as _, Service as _};
use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub(crate) enum DescribeError {
    #[error(transparent)]
    Locate(#[from] crate::paths::LocateError),
    #[error("find the account that runs Forge")]
    Account(#[source] crate::desktop::PlatformError),
    #[error("find the home folder")]
    Home(#[source] artisan_paths::EnvPathError),
}

#[derive(Debug, thiserror::Error)]
pub(in crate::desktop) enum StartupError {
    #[error("look for the task that starts Forge before sign-in")]
    Find(#[source] RunError),
    #[error("Windows answered {answer:?} when asked about the task that starts Forge")]
    Unreadable { answer: String },
    #[error("stop the task that starts Forge before sign-in")]
    Stop(#[source] RunError),
    #[error("start the task that starts Forge before sign-in")]
    Start(#[source] RunError),
    #[error("let Windows start Forge before sign-in")]
    Register(#[source] RunError),
    #[error("remove the task that starts Forge before sign-in")]
    Remove(#[source] RunError),
}

pub(in crate::desktop) struct Paused {
    was_registered: bool,
}

impl Paused {
    pub(in crate::desktop) fn resume(self) -> Result<(), StartupError> {
        if self.was_registered {
            sys::powershell(&format!(
                "$ErrorActionPreference = 'Stop'; Start-ScheduledTask -TaskName {}",
                ps_string(NAME)
            ))
            .map(drop)
            .map_err(StartupError::Start)
        } else {
            Ok(())
        }
    }
}

fn exists() -> Result<bool, StartupError> {
    let answer = sys::powershell(&format!(
        "[bool](Get-ScheduledTask -TaskName {} -ErrorAction SilentlyContinue)",
        ps_string(NAME)
    ))
    .map_err(StartupError::Find)?;
    match answer.trim() {
        "True" => Ok(true),
        "False" => Ok(false),
        answer => Err(StartupError::Unreadable {
            answer: answer.to_owned(),
        }),
    }
}

pub(in crate::desktop) fn closed_place() -> PathBuf {
    Current::service()
        .program()
        .ancestors()
        .nth(3)
        .expect("invariant: the desktop service is installed two folders below Program Files")
        .to_owned()
}

pub(in crate::desktop) fn describe() -> Result<Startup, DescribeError> {
    let user = Current::account()
        .map_err(DescribeError::Account)?
        .as_str()
        .to_owned();
    let home = artisan_paths::home().map_err(DescribeError::Home)?;
    Ok(Startup::Keep(super::keep(user, home, None)?))
}

pub(in crate::desktop) fn registered() -> Option<bool> {
    match exists() {
        Ok(true) => Some(true),
        Ok(false) => None,
        Err(error) => {
            tracing::debug!(error = %diagnostics::chain(&error), "check whether Forge starts before sign-in");
            None
        }
    }
}

pub(in crate::desktop) fn registered_alone() -> bool {
    registered() == Some(true)
}

pub(in crate::desktop) fn pause() -> Result<Paused, StartupError> {
    let was_registered = exists()?;
    if was_registered {
        sys::powershell(&format!(
            "$ErrorActionPreference = 'Stop'; Stop-ScheduledTask -TaskName {}",
            ps_string(NAME)
        ))
        .map_err(StartupError::Stop)?;
    }
    Ok(Paused { was_registered })
}

pub(in crate::desktop) fn register(startup: &Startup) -> Result<BeforeSignIn, StartupError> {
    let Startup::Keep(keep) = startup;
    sys::powershell(&registration(&Current::service().program(), keep))
        .map_err(StartupError::Register)?;
    Ok(BeforeSignIn::Ready)
}

pub(in crate::desktop) fn unregister() -> Result<(), StartupError> {
    if !exists()? {
        return Ok(());
    }
    pause()?;
    sys::powershell(&format!(
        "$ErrorActionPreference = 'Stop'; Unregister-ScheduledTask -TaskName {} -Confirm:$false",
        ps_string(NAME)
    ))
    .map(drop)
    .map_err(StartupError::Remove)
}
