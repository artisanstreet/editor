use artisan_paths::App;
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::time::{Duration, SystemTime};

const INTERVAL: Duration = Duration::from_hours(1);
const RETRY: Duration = Duration::from_mins(1);

#[derive(Debug, thiserror::Error)]
pub enum ScheduleError {
    #[error("find the installed programs")]
    Locate(#[from] artisan_paths::RootError),
    #[error("read the update schedule {}", path.display())]
    Read {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("claim the update check at {}", path.display())]
    Lock {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("record the release check at {}", path.display())]
    Write {
        path: PathBuf,
        #[source]
        source: artisan_paths::private::PrivateFileError,
    },
}

fn schedule() -> Result<PathBuf, ScheduleError> {
    Ok(App::Ae.paths()?.state().join("release-check"))
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
pub enum Step {
    Recovery,
    Selection,
    Manifest,
    Installer,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
enum Outcome {
    Checked,
    Failed { attempts: u32, step: Step },
}

impl Outcome {
    const fn attempts(self) -> u32 {
        match self {
            Self::Checked => 0,
            Self::Failed { attempts, .. } => attempts,
        }
    }

    fn interval(self) -> Duration {
        match self {
            Self::Checked => INTERVAL,
            Self::Failed { attempts, .. } => {
                let exponent = attempts.saturating_sub(1).min(6);
                (RETRY * (1 << exponent)).min(INTERVAL)
            }
        }
    }
}

enum Due {
    Now { failures: u32 },
    Later(Duration),
}

fn due(path: &Path, now: SystemTime) -> Result<Due, ScheduleError> {
    let read = |source| ScheduleError::Read {
        path: path.to_owned(),
        source,
    };
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(Due::Now { failures: 0 });
        }
        Err(source) => return Err(read(source)),
    };
    let modified = file
        .metadata()
        .and_then(|info| info.modified())
        .map_err(read)?;
    let mut contents = Vec::new();
    io::Read::read_to_end(&mut file, &mut contents).map_err(read)?;
    let outcome = match serde_json::from_slice::<Outcome>(&contents) {
        Ok(outcome) => outcome,
        Err(error) => {
            tracing::warn!(path = %path.display(), %error, "checking again after an unreadable release schedule");
            return Ok(Due::Now { failures: 0 });
        }
    };
    if let Ok(age) = now.duration_since(modified)
        && let Some(delay) = outcome.interval().checked_sub(age)
        && !delay.is_zero()
    {
        return Ok(Due::Later(delay));
    }
    Ok(Due::Now {
        failures: outcome.attempts(),
    })
}

#[derive(Debug)]
pub struct Check {
    _guard: File,
    path: PathBuf,
    failures: u32,
}

impl Check {
    pub fn begin() -> Result<Option<Self>, ScheduleError> {
        Self::claim(schedule()?, SystemTime::now())
    }

    fn claim(path: PathBuf, now: SystemTime) -> Result<Option<Self>, ScheduleError> {
        let guard = path.with_extension("lock");
        let lock = |source| ScheduleError::Lock {
            path: guard.clone(),
            source,
        };
        let dir = path
            .parent()
            .expect("invariant: release checks live in the ae state folder");
        artisan_paths::private::create_directories(dir).map_err(lock)?;
        let file = File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&guard)
            .map_err(lock)?;
        match file.try_lock() {
            Ok(()) => {}
            Err(fs::TryLockError::WouldBlock) => return Ok(None),
            Err(fs::TryLockError::Error(error)) => return Err(lock(error)),
        }
        match due(&path, now)? {
            Due::Now { failures } => Ok(Some(Self {
                _guard: file,
                path,
                failures,
            })),
            Due::Later(_) => Ok(None),
        }
    }

    pub fn complete(self) -> Result<(), ScheduleError> {
        self.record(Outcome::Checked)
    }

    pub fn failed(self, step: Step) -> Result<(), ScheduleError> {
        let attempts = self.failures.saturating_add(1);
        self.record(Outcome::Failed { attempts, step })
    }

    fn record(self, outcome: Outcome) -> Result<(), ScheduleError> {
        let contents = serde_json::to_vec(&outcome)
            .expect("invariant: release outcomes consist only of variants and counters");
        artisan_paths::private::write_file(&self.path, &contents).map_err(|source| {
            ScheduleError::Write {
                path: self.path,
                source,
            }
        })
    }
}

#[derive(Debug, thiserror::Error)]
enum LaunchError {
    #[error(transparent)]
    Schedule(#[from] ScheduleError),
    #[error("find the running program")]
    Current(#[source] io::Error),
    #[error("identify the installed program at {}", path.display())]
    Identify {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("find the installed programs")]
    Locate(#[from] artisan_paths::RootError),
    #[error("read the release source at {}", path.display())]
    Source {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("run the update check with {}", path.display())]
    Run {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("the update check with {} failed ({status})", path.display())]
    Failed { path: PathBuf, status: ExitStatus },
    #[error("wait for the release schedule")]
    Task(#[source] tokio::task::JoinError),
}

enum Next {
    Unmanaged,
    Later(Duration),
    Run(PathBuf),
}

fn running() -> Result<PathBuf, LaunchError> {
    std::env::current_exe()
        .and_then(fs::canonicalize)
        .map_err(LaunchError::Current)
}

fn installed(owner: App, current: &Path) -> Result<bool, LaunchError> {
    let path = owner.binary()?;
    let expected = match path.canonicalize() {
        Ok(expected) => expected,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(source) => return Err(LaunchError::Identify { path, source }),
    };
    if current == expected {
        return Ok(true);
    }
    let launcher = owner.launcher()?;
    if launcher != path {
        let launcher = launcher
            .canonicalize()
            .map_err(|source| LaunchError::Identify {
                path: launcher,
                source,
            })?;
        return Ok(current == launcher);
    }
    if owner == App::Forge {
        let paths = owner.paths()?;
        return Ok(current.starts_with(paths.upgrade_binaries())
            || current.starts_with(paths.data().join("runtime/binaries")));
    }
    Ok(false)
}

fn next(directory: &Path, schedule: &Path, now: SystemTime) -> Result<Next, LaunchError> {
    let path = directory.join("release-feed");
    match fs::read_to_string(&path) {
        Ok(text) if text.starts_with("https://") || text.starts_with("http://") => {}
        Ok(_) => return Ok(Next::Unmanaged),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Next::Unmanaged),
        Err(source) => return Err(LaunchError::Source { path, source }),
    }
    match due(schedule, now)? {
        Due::Now { .. } => Ok(Next::Run(directory.join(App::Ae.binary_name()))),
        Due::Later(delay) => Ok(Next::Later(delay)),
    }
}

fn next_for(owner: App, current: &Path) -> Result<Next, LaunchError> {
    if !installed(owner, current)? {
        return Ok(Next::Unmanaged);
    }
    next(&App::Ae.dir()?, &schedule()?, SystemTime::now())
}

fn transient_unit(systemd_run: &Path, ae: &Path) -> Command {
    let mut unit = Command::new(systemd_run);
    unit.args([
        "--user",
        "--quiet",
        "--collect",
        "--property=KillMode=process",
    ]);
    for name in [
        "HOME",
        "PATH",
        "XDG_DATA_HOME",
        "XDG_CONFIG_HOME",
        "XDG_STATE_HOME",
        "XDG_CACHE_HOME",
        "XDG_RUNTIME_DIR",
    ] {
        if let Some(value) = std::env::var_os(name) {
            let mut entry = std::ffi::OsString::from(format!("--setenv={name}="));
            entry.push(value);
            unit.arg(entry);
        }
    }
    unit.arg("--").arg(ae);
    unit
}

fn command(ae: &Path, owner: App) -> Command {
    let in_service = owner == App::Forge
        && cfg!(target_os = "linux")
        && std::env::var_os("INVOCATION_ID").is_some();
    maintain(if in_service {
        transient_unit(Path::new("systemd-run"), ae)
    } else {
        Command::new(ae)
    })
}

fn maintain(mut command: Command) -> Command {
    command
        .arg("maintain")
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
        command.creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP);
    }
    command
}

async fn plan(owner: App, current: PathBuf) -> Result<Next, LaunchError> {
    tokio::task::spawn_blocking(move || next_for(owner, &current))
        .await
        .map_err(LaunchError::Task)?
}

async fn run(path: PathBuf, command: Command) -> Result<(), LaunchError> {
    let status = tokio::process::Command::from(command)
        .status()
        .await
        .map_err(|source| LaunchError::Run {
            path: path.clone(),
            source,
        })?;
    if !status.success() {
        return Err(LaunchError::Failed { path, status });
    }
    Ok(())
}

pub async fn watch(owner: App) {
    match running() {
        Ok(current) => {
            follow(
                owner,
                || plan(owner, current.clone()),
                |path| {
                    let command = command(&path, owner);
                    run(path, command)
                },
            )
            .await;
        }
        Err(error) => {
            tracing::warn!(app = owner.id(), error = %diagnostics::chain(&error), "could not identify the running program");
        }
    }
}

async fn follow<Planned, Ran>(
    owner: App,
    plan: impl Fn() -> Planned,
    run: impl Fn(PathBuf) -> Ran,
) -> !
where
    Planned: Future<Output = Result<Next, LaunchError>>,
    Ran: Future<Output = Result<(), LaunchError>>,
{
    let mut retry = RETRY;
    let mut managed = true;
    loop {
        let step = async {
            match plan().await? {
                Next::Unmanaged => {
                    if std::mem::replace(&mut managed, false) {
                        tracing::info!(
                            app = owner.id(),
                            "waiting for an installed release before checking for updates"
                        );
                    }
                    Ok::<_, LaunchError>(RETRY)
                }
                Next::Later(delay) => {
                    managed = true;
                    Ok(delay)
                }
                Next::Run(path) => {
                    managed = true;
                    run(path).await.map(|()| RETRY)
                }
            }
        };
        let delay = match step.await {
            Ok(delay) => {
                retry = RETRY;
                delay
            }
            Err(error) => {
                tracing::warn!(app = owner.id(), error = %diagnostics::chain(&error), ?retry, "automatic release check failed");
                let delay = retry;
                retry = (retry * 2).min(INTERVAL);
                delay
            }
        };
        tokio::time::sleep(delay).await;
    }
}

pub fn on_cli_exit() {
    let launch = || -> Result<(), LaunchError> {
        if let Next::Run(path) = next_for(App::Ae, &running()?)? {
            command(&path, App::Ae)
                .spawn()
                .map_err(|source| LaunchError::Run { path, source })?;
        }
        Ok(())
    };
    if let Err(error) = launch() {
        tracing::warn!(error = %diagnostics::chain(&error),"could not start a release check");
    }
}

#[cfg(test)]
#[path = "../tests/schedule.rs"]
mod tests;
