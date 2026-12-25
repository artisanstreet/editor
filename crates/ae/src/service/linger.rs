use crate::sys::{self, RemoveError, RunError, WriteError};
use std::path::{Path, PathBuf};

#[derive(Debug, thiserror::Error)]
pub(crate) enum LingerError {
    #[error("find the name of the current user")]
    User(#[source] RunError),
    #[error("let {user} keep services running without a login")]
    Enable {
        user: String,
        #[source]
        source: RunError,
    },
    #[error("create {}", path.display())]
    Folder {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("read whether ae turned lingering on from {}", path.display())]
    ReadRecord {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("record that ae turned lingering on for {user}")]
    Record {
        user: String,
        #[source]
        source: WriteError,
    },
    #[error("stop {user} keeping services running without a login")]
    Disable {
        user: String,
        #[source]
        source: RunError,
    },
    #[error(transparent)]
    Locate(Box<crate::paths::LocateError>),
    #[error("forget that ae turned lingering on")]
    Forget(#[source] RemoveError),
}

#[derive(Debug)]
pub(crate) enum Linger {
    AlreadyOn,
    TurnedOn,
    Off { user: String, error: LingerError },
}

pub(crate) fn user() -> Result<String, LingerError> {
    Ok(sys::output("id", &["-un"])
        .map_err(LingerError::User)?
        .trim()
        .to_owned())
}

pub(crate) fn lingers(user: &str) -> bool {
    match sys::output(
        "loginctl",
        &["show-user", user, "--property=Linger", "--value"],
    ) {
        Ok(answer) => answer.trim() == "yes",
        Err(RunError::Start { .. } | RunError::Failed { .. } | RunError::PowerShell { .. }) => {
            false
        }
    }
}

pub(crate) fn enable(user: &str) -> Result<(), LingerError> {
    sys::run("loginctl", &["--no-ask-password", "enable-linger", user]).map_err(|source| {
        LingerError::Enable {
            user: user.to_owned(),
            source,
        }
    })
}

fn turn_on(user: &str, record: &Path) -> Result<(), LingerError> {
    enable(user)?;
    remember(user, record)
}

pub(super) fn remember(user: &str, record: &Path) -> Result<(), LingerError> {
    if let Some(folder) = record.parent() {
        artisan_paths::private::create_directories(folder).map_err(|source| {
            LingerError::Folder {
                path: folder.to_owned(),
                source,
            }
        })?;
    }
    sys::write(record, user).map_err(|source| LingerError::Record {
        user: user.to_owned(),
        source,
    })
}

pub(super) fn keep_running(record: &Path) -> Linger {
    let user = match user() {
        Ok(user) => user,
        Err(error) => {
            return Linger::Off {
                user: "$USER".to_owned(),
                error,
            };
        }
    };
    if lingers(&user) {
        return Linger::AlreadyOn;
    }
    match turn_on(&user, record) {
        Ok(()) => Linger::TurnedOn,
        Err(error) => Linger::Off { user, error },
    }
}

pub(super) fn undo(record: &Path) -> Result<(), LingerError> {
    let user = match std::fs::read_to_string(record) {
        Ok(user) => user.trim().to_owned(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(source) => {
            return Err(LingerError::ReadRecord {
                path: record.to_owned(),
                source,
            });
        }
    };
    sys::run("loginctl", &["--no-ask-password", "disable-linger", &user]).map_err(|source| {
        LingerError::Disable {
            user: user.clone(),
            source,
        }
    })?;
    sys::remove(record).map_err(LingerError::Forget)
}
