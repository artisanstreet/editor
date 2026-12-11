use crate::routes::{App, Failure};
use axum::extract::State as AppState;
use axum::http::StatusCode;
use std::path::PathBuf;
use std::process::{Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex, PoisonError};

const UPDATE_ARGS: [&str; 2] = ["update", "--yes"];

const FORWARDED_ENVIRONMENT: [&str; 7] = [
    "PATH",
    "HOME",
    "XDG_DATA_HOME",
    "XDG_CONFIG_HOME",
    "XDG_STATE_HOME",
    "XDG_CACHE_HOME",
    "XDG_RUNTIME_DIR",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum UpdateId {
    Unit(String),
    Process(u32),
}

impl std::fmt::Display for UpdateId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unit(unit) => write!(f, "unit {unit}"),
            Self::Process(pid) => write!(f, "process {pid}"),
        }
    }
}

pub(crate) trait Launcher: Send + Sync {
    fn launch(&self, args: &[&str]) -> Result<Box<dyn Update>, LaunchError>;
}

pub(crate) trait Update: Send {
    fn id(&self) -> UpdateId;
    fn finished(&mut self) -> Result<bool, WatchError>;
}

enum Flight {
    Idle,
    Running(Box<dyn Update>),
}

pub(crate) struct Updates {
    launcher: Box<dyn Launcher>,
    flight: Mutex<Flight>,
}

impl Updates {
    pub(crate) fn new(launcher: impl Launcher + 'static) -> Self {
        Self {
            launcher: Box::new(launcher),
            flight: Mutex::new(Flight::Idle),
        }
    }

    fn start(&self) -> Result<UpdateId, StartUpdateError> {
        let mut flight = self.flight.lock().unwrap_or_else(PoisonError::into_inner);
        if let Flight::Running(update) = &mut *flight {
            let finished = update
                .finished()
                .map_err(|source| StartUpdateError::Watch {
                    update: update.id(),
                    source,
                })?;
            if !finished {
                return Err(StartUpdateError::AlreadyRunning {
                    update: update.id(),
                });
            }
        }
        let update = self.launcher.launch(&UPDATE_ARGS)?;
        let id = update.id();
        *flight = Flight::Running(update);
        Ok(id)
    }
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum StartUpdateError {
    #[error("an update is already running as {update}")]
    AlreadyRunning { update: UpdateId },
    #[error("check whether update {update} still runs")]
    Watch {
        update: UpdateId,
        #[source]
        source: WatchError,
    },
    #[error("start `ae update`")]
    Launch(#[from] LaunchError),
    #[error("start `ae update`: the launch task stopped")]
    Interrupted(#[source] tokio::task::JoinError),
}

impl StartUpdateError {
    pub(crate) const fn wire(&self) -> artisan_api::Failure {
        match self {
            Self::AlreadyRunning { .. } => artisan_api::Failure::Legacy {
                code: artisan_api::ErrorCode::Conflict,
            },
            Self::Watch { .. } | Self::Launch(_) | Self::Interrupted(_) => {
                artisan_api::Failure::Internal
            }
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum LaunchError {
    #[error("find where ae is installed")]
    Locate(#[source] artisan_paths::RootError),
    #[error("ae isn't installed at {}", path.display())]
    AeMissing { path: PathBuf },
    #[error("inspect {}", path.display())]
    Inspect {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("run {}", program.display())]
    Spawn {
        program: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("systemd-run refused to start unit {unit} ({status}): {stderr}")]
    Refused {
        unit: String,
        status: ExitStatus,
        stderr: String,
    },
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum WatchError {
    #[error("ask systemd about unit {unit}")]
    Systemctl {
        unit: String,
        #[source]
        source: std::io::Error,
    },
    #[error("systemctl couldn't report unit {unit} ({status}): {stderr}")]
    Refused {
        unit: String,
        status: ExitStatus,
        stderr: String,
    },
    #[error("wait on process {pid}")]
    Wait {
        pid: u32,
        #[source]
        source: std::io::Error,
    },
}

pub(crate) async fn start(AppState(app): AppState<App>) -> Result<StatusCode, Failure> {
    let updates = Arc::clone(&app.updates);
    let id = tokio::task::spawn_blocking(move || updates.start())
        .await
        .map_err(StartUpdateError::Interrupted)??;
    tracing::info!(update = %id, "started `ae update` for an Editor");
    Ok(StatusCode::ACCEPTED)
}

pub(crate) struct Detached;

impl Launcher for Detached {
    fn launch(&self, args: &[&str]) -> Result<Box<dyn Update>, LaunchError> {
        let ae = artisan_paths::App::Ae
            .binary()
            .map_err(LaunchError::Locate)?;
        match ae.try_exists() {
            Ok(true) => {}
            Ok(false) => return Err(LaunchError::AeMissing { path: ae }),
            Err(source) => return Err(LaunchError::Inspect { path: ae, source }),
        }
        if cfg!(target_os = "linux") && std::env::var_os("INVOCATION_ID").is_some() {
            transient_unit(&ae, args)
        } else {
            own_process_group(&ae, args)
        }
    }
}

fn transient_unit(ae: &std::path::Path, args: &[&str]) -> Result<Box<dyn Update>, LaunchError> {
    let unit = format!(
        "artisan-forge-update-{}-{}",
        std::process::id(),
        artisan_api::now()
    );
    let mut command = Command::new("systemd-run");
    command
        .args([
            "--user",
            "--collect",
            "--quiet",
            "--property=KillMode=process",
        ])
        .arg(format!("--unit={unit}"));
    for name in FORWARDED_ENVIRONMENT {
        if let Some(value) = std::env::var_os(name) {
            let mut assignment = std::ffi::OsString::from(format!("--setenv={name}="));
            assignment.push(value);
            command.arg(assignment);
        }
    }
    let output = command
        .arg("--")
        .arg(ae)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .map_err(|source| LaunchError::Spawn {
            program: PathBuf::from("systemd-run"),
            source,
        })?;
    if !output.status.success() {
        return Err(LaunchError::Refused {
            unit,
            status: output.status,
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        });
    }
    Ok(Box::new(TransientUnit { unit }))
}

struct TransientUnit {
    unit: String,
}

impl Update for TransientUnit {
    fn id(&self) -> UpdateId {
        UpdateId::Unit(self.unit.clone())
    }

    fn finished(&mut self) -> Result<bool, WatchError> {
        let output = Command::new("systemctl")
            .args(["--user", "show", "--property=ActiveState", "--value"])
            .arg(&self.unit)
            .stdin(Stdio::null())
            .output()
            .map_err(|source| WatchError::Systemctl {
                unit: self.unit.clone(),
                source,
            })?;
        if !output.status.success() {
            return Err(WatchError::Refused {
                unit: self.unit.clone(),
                status: output.status,
                stderr: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
            });
        }
        Ok(matches!(
            String::from_utf8_lossy(&output.stdout).trim(),
            "inactive" | "failed"
        ))
    }
}

fn own_process_group(ae: &std::path::Path, args: &[&str]) -> Result<Box<dyn Update>, LaunchError> {
    let mut command = Command::new(ae);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        command.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
    }
    let child = command.spawn().map_err(|source| LaunchError::Spawn {
        program: ae.to_owned(),
        source,
    })?;
    Ok(Box::new(OwnProcess { child }))
}

struct OwnProcess {
    child: std::process::Child,
}

impl Update for OwnProcess {
    fn id(&self) -> UpdateId {
        UpdateId::Process(self.child.id())
    }

    fn finished(&mut self) -> Result<bool, WatchError> {
        self.child
            .try_wait()
            .map(|status| status.is_some())
            .map_err(|source| WatchError::Wait {
                pid: self.child.id(),
                source,
            })
    }
}

#[cfg(test)]
#[path = "../tests/update.rs"]
mod tests;
