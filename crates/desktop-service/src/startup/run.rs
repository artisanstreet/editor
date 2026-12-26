#[cfg(any(windows, target_os = "macos"))]
use super::ParseForgeError;
#[cfg(target_os = "macos")]
use super::macos::{SignedInError, signed_in};
#[cfg(unix)]
use super::unix::{SystemError, ask_to_stop, program, start};
#[cfg(windows)]
use super::windows::{SignedInError, SystemError, ask_to_stop, program, signed_in, start};
use super::{
    Forge,
    keeper::{Keeper, Owner, Process, Step},
};
#[cfg(any(windows, target_os = "macos"))]
use diagnostics::{Limit, OpenLogError, SubscribeError};
#[cfg(any(windows, target_os = "macos"))]
use std::{convert::Infallible, ffi::OsString, sync::Mutex};
use std::{
    io,
    ops::ControlFlow,
    path::{Path, PathBuf},
    process::Child,
    time::{Duration, Instant},
};

#[cfg(any(windows, target_os = "macos"))]
const LOG: &str = "forge-startup.log";
#[cfg(any(windows, target_os = "macos"))]
const LOG_LIMIT: Limit = Limit {
    bytes: 1024 * 1024,
    archives: 1,
};
#[cfg(any(windows, target_os = "macos"))]
const TICK: Duration = Duration::from_secs(2);

#[derive(Debug, thiserror::Error)]
pub(super) enum KeepForgeError {
    #[cfg(any(windows, target_os = "macos"))]
    #[error("find who is signed in")]
    SignedIn(#[source] Box<dyn std::error::Error + Send + Sync>),
    #[error("check whether Forge (process {process}) is running")]
    Alive {
        process: u32,
        #[source]
        source: SystemError,
    },
    #[error("read Forge's process record {path}")]
    Record {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("read the process in {path}")]
    Process {
        path: PathBuf,
        #[source]
        source: std::num::ParseIntError,
    },
    #[error("wait for Forge")]
    Wait(#[source] io::Error),
}

#[cfg(any(windows, target_os = "macos"))]
#[derive(Debug, thiserror::Error)]
pub enum HostForgeError {
    #[error(transparent)]
    Arguments(#[from] ParseForgeError),
    #[error("open the log of Forge's startup")]
    Log(#[from] OpenLogError),
    #[error("start the log of Forge's startup")]
    Subscribe(#[from] SubscribeError),
    #[error("keep Forge running before sign-in")]
    Keep(#[source] Box<dyn std::error::Error + Send + Sync>),
}

#[cfg(any(windows, target_os = "macos"))]
pub fn host(arguments: impl IntoIterator<Item = OsString>) -> Result<Infallible, HostForgeError> {
    let forge = Forge::parse(arguments)?;
    let log = diagnostics::log_file::open(&forge.log.with_file_name(LOG), LOG_LIMIT)?;
    diagnostics::subscribe("info", Mutex::new(log))?;
    keep(
        &forge,
        &mut ThisComputer {
            started: Instant::now(),
            forge: &forge,
        },
    )
    .map_err(|error| HostForgeError::Keep(Box::new(error)))
}

pub(super) trait Surroundings {
    type End;

    fn owner(&mut self) -> Result<Owner, KeepForgeError>;
    fn now(&self) -> Duration;
    fn pause(&mut self) -> ControlFlow<Self::End>;
    fn is_forge(&self, running: &Path) -> bool;
}

#[cfg(any(windows, target_os = "macos"))]
struct ThisComputer<'a> {
    started: Instant,
    forge: &'a Forge,
}

#[cfg(any(windows, target_os = "macos"))]
impl Surroundings for ThisComputer<'_> {
    type End = Infallible;

    fn owner(&mut self) -> Result<Owner, KeepForgeError> {
        signed_in().map_err(|error: SignedInError| KeepForgeError::SignedIn(Box::new(error)))
    }

    fn now(&self) -> Duration {
        self.started.elapsed()
    }

    fn pause(&mut self) -> ControlFlow<Infallible> {
        std::thread::sleep(TICK);
        ControlFlow::Continue(())
    }

    fn is_forge(&self, running: &Path) -> bool {
        same_program(&self.forge.program, running)
    }
}

pub(super) fn same_program(forge: &Path, running: &Path) -> bool {
    match (forge.file_name(), running.file_name()) {
        (Some(forge), Some(running)) => forge.eq_ignore_ascii_case(running),
        (Some(_) | None, None) | (None, Some(_)) => false,
    }
}

fn recorded(path: &Path) -> Result<Option<u32>, KeepForgeError> {
    match std::fs::read_to_string(path) {
        Ok(text) => text
            .trim()
            .parse()
            .map(Some)
            .map_err(|source| KeepForgeError::Process {
                path: path.to_owned(),
                source,
            }),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(KeepForgeError::Record {
            path: path.to_owned(),
            source,
        }),
    }
}

fn starting(child: &mut Option<Child>) -> Result<bool, KeepForgeError> {
    let Some(running) = child else {
        return Ok(false);
    };
    if let Some(status) = running.try_wait().map_err(KeepForgeError::Wait)? {
        tracing::info!(process = running.id(), %status, "Forge ended");
        *child = None;
        return Ok(false);
    }
    Ok(true)
}

fn process(
    forge: &Forge,
    child: &mut Option<Child>,
    surroundings: &impl Surroundings,
) -> Result<Process, KeepForgeError> {
    let ours = starting(child)?;
    Ok(match recorded(&forge.process_record)? {
        Some(process)
            if program(process)
                .map_err(|source| KeepForgeError::Alive { process, source })?
                .is_some_and(|running| surroundings.is_forge(&running)) =>
        {
            Process::Running(process)
        }
        _ if ours => Process::Starting,
        Some(_) => Process::Crashed,
        None => Process::Absent,
    })
}

pub(super) fn keep<S: Surroundings>(
    forge: &Forge,
    surroundings: &mut S,
) -> Result<S::End, KeepForgeError> {
    let mut keeper = Keeper::Fresh;
    let mut record_errors = diagnostics::RecurringError::new();
    let mut child = None;
    loop {
        let owner = surroundings.owner()?;
        match process(forge, &mut child, surroundings) {
            Ok(process) => {
                record_errors.clear();
                let (next, step) = keeper.next(surroundings.now(), owner, process);
                keeper = next;
                match step {
                    Step::Wait => {}
                    Step::Start => match start(forge) {
                        Ok(forge) => {
                            tracing::info!(
                                process = forge.id(),
                                "started Forge while its owner is signed out"
                            );
                            child = Some(forge);
                        }
                        Err(error) => {
                            tracing::error!(error = %diagnostics::chain(&error), "start Forge while its owner is signed out");
                        }
                    },
                    Step::Stop(process) => {
                        tracing::info!(process, "the owner signed in; hand Forge to their session");
                        if let Err(error) = ask_to_stop(forge, process) {
                            tracing::error!(process, error = %diagnostics::chain(&error), "hand Forge to its owner's session");
                        }
                    }
                }
            }
            Err(error @ (KeepForgeError::Process { .. } | KeepForgeError::Record { .. })) => {
                if tracing::enabled!(tracing::Level::WARN)
                    && let Some((error, skipped)) = record_errors.report(Instant::now(), &error)
                {
                    tracing::warn!(%error, skipped, "look at Forge again shortly");
                }
            }
            #[cfg(any(windows, target_os = "macos"))]
            Err(error @ KeepForgeError::SignedIn(_)) => return Err(error),
            Err(error @ (KeepForgeError::Alive { .. } | KeepForgeError::Wait(_))) => {
                return Err(error);
            }
        }
        if let ControlFlow::Break(end) = surroundings.pause() {
            return Ok(end);
        }
    }
}

#[cfg(test)]
#[path = "../../tests/startup/run.rs"]
mod tests;
