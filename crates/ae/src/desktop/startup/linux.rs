use crate::desktop::task::{BeforeSignIn, Startup};
use crate::service::LingerError;
use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub(crate) enum DescribeError {
    #[error(transparent)]
    Linger(#[from] LingerError),
}

#[derive(Debug, thiserror::Error)]
pub(in crate::desktop) enum StartupError {
    #[error(transparent)]
    Linger(#[from] LingerError),
}

pub(in crate::desktop) struct Paused;

impl Paused {
    #[expect(
        clippy::unnecessary_wraps,
        clippy::unused_self,
        reason = "Windows and macOS put their startup entry back here"
    )]
    pub(in crate::desktop) const fn resume(self) -> Result<(), StartupError> {
        Ok(())
    }
}

pub(in crate::desktop) fn closed_place() -> PathBuf {
    PathBuf::from("/var/lib")
}

pub(in crate::desktop) fn describe() -> Result<Startup, DescribeError> {
    Ok(Startup::Linger {
        user: crate::service::linger_user()?,
    })
}

pub(in crate::desktop) fn registered() -> Option<bool> {
    match crate::service::linger_user() {
        Ok(user) => Some(crate::service::lingers(&user)),
        Err(error) => {
            tracing::debug!(error = %diagnostics::chain(&error), "check whether Forge starts before sign-in");
            None
        }
    }
}

pub(in crate::desktop) const fn registered_alone() -> bool {
    false
}

#[expect(
    clippy::unnecessary_wraps,
    reason = "Windows and macOS stop their startup entry here"
)]
pub(in crate::desktop) const fn pause() -> Result<Paused, StartupError> {
    Ok(Paused)
}

pub(in crate::desktop) fn register(startup: &Startup) -> Result<BeforeSignIn, StartupError> {
    let Startup::Linger { user } = startup;
    if crate::service::lingers(user) {
        return Ok(BeforeSignIn::Ready);
    }
    crate::service::enable_linger(user)?;
    Ok(BeforeSignIn::NewlyLingering { user: user.clone() })
}

#[expect(
    clippy::unnecessary_wraps,
    reason = "Windows and macOS remove their startup entry here"
)]
pub(in crate::desktop) const fn unregister() -> Result<(), StartupError> {
    Ok(())
}
