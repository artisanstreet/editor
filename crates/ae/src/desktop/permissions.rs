use artisan_api::desktop::computer::Allowed;
use desktop_service::platform::{Current, Platform as _, Service as _};
use serde::Deserialize;
use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const PATIENCE: Duration = Duration::from_secs(5);
const PAUSE: Duration = Duration::from_millis(50);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
enum Grant {
    Given,
    Missing,
}

#[derive(Clone, Copy, Debug, Deserialize)]
struct Grants {
    screen_recording: Grant,
    control: Grant,
}

impl Grants {
    const fn allowed(self) -> Allowed {
        match (self.screen_recording, self.control) {
            (Grant::Missing, _) => Allowed::NotToShow,
            (Grant::Given, Grant::Missing) => Allowed::OnlyToShow,
            (Grant::Given, Grant::Given) => Allowed::Fully,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum AskError {
    #[error("find the remote desktop app")]
    NoApp,
    #[error("ask the remote desktop app at {} for its permissions", app.display())]
    Ask {
        app: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("make a folder for the answer")]
    Folder(#[source] std::io::Error),
    #[error("open the remote desktop app at {} ({status})", app.display())]
    Refused {
        app: PathBuf,
        status: std::process::ExitStatus,
    },
    #[error("the remote desktop app did not report its permissions in time")]
    Late,
    #[error("read the permissions of the remote desktop app")]
    Read(#[source] serde_json::Error),
}

fn ask(app: &Path, answer: &Path) -> Result<Grants, AskError> {
    let failed = |source| AskError::Ask {
        app: app.to_owned(),
        source,
    };
    let mut asking = Command::new("/usr/bin/open")
        .args(["-W", "-n", "-g", "--stdout"])
        .arg(answer)
        .arg(app)
        .args(["--args", "permissions"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(failed)?;
    let until = Instant::now() + PATIENCE;
    while asking.try_wait().map_err(failed)?.is_none() {
        if Instant::now() >= until {
            asking.kill().map_err(failed)?;
            asking.wait().map_err(failed)?;
            return Err(AskError::Late);
        }
        std::thread::sleep(PAUSE);
    }
    serde_json::from_slice(&std::fs::read(answer).map_err(failed)?).map_err(AskError::Read)
}

fn app() -> Result<PathBuf, AskError> {
    Current::service()
        .program()
        .ancestors()
        .nth(3)
        .map(Path::to_owned)
        .ok_or(AskError::NoApp)
}

fn asked() -> Result<Grants, AskError> {
    let folder = tempfile::tempdir().map_err(AskError::Folder)?;
    ask(&app()?, &folder.path().join("permissions"))
}

pub(super) fn allowed() -> Allowed {
    match asked() {
        Ok(grants) => grants.allowed(),
        Err(error) => {
            tracing::warn!(error = %diagnostics::chain(&error), "check the remote desktop permissions");
            Allowed::Fully
        }
    }
}

pub(super) fn guide() -> Result<(), AskError> {
    let app = app()?;
    let status = Command::new("/usr/bin/open")
        .arg("-n")
        .arg(&app)
        .args(["--args", "setup"])
        .status()
        .map_err(|source| AskError::Ask {
            app: app.clone(),
            source,
        })?;
    if status.success() {
        Ok(())
    } else {
        Err(AskError::Refused { app, status })
    }
}
