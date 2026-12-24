use std::ffi::OsString;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::time::Duration;

pub(crate) const DELAY: Duration = Duration::from_secs(5);

#[derive(Debug, thiserror::Error)]
pub(crate) enum WatchError {
    #[error("find this Forge executable")]
    Executable(#[source] std::io::Error),
    #[error("start the process that restarts Forge (pid {forge}) after a crash")]
    Spawn {
        forge: u32,
        #[source]
        source: std::io::Error,
    },
    #[error("wait for Forge (pid {forge}) to end")]
    Wait {
        forge: u32,
        #[source]
        source: std::io::Error,
    },
    #[error("read {}", path.display())]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("read the Forge process ID in {}", path.display())]
    ProcessId {
        path: PathBuf,
        #[source]
        source: std::num::ParseIntError,
    },
    #[error("start Forge again after Forge (pid {forge}) stopped unexpectedly")]
    Restart {
        forge: u32,
        #[source]
        source: std::io::Error,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Verdict {
    Restart,
    Leave,
}

pub(crate) fn verdict(watched: u32, serving: Option<u32>, asked_to_stop: Option<u32>) -> Verdict {
    if serving == Some(watched) && asked_to_stop != Some(watched) {
        Verdict::Restart
    } else {
        Verdict::Leave
    }
}

pub(crate) struct Options {
    pub data: Option<PathBuf>,
    pub listen: Option<std::net::SocketAddr>,
    pub log: Option<PathBuf>,
}

impl Options {
    fn arguments(&self) -> Vec<OsString> {
        let mut arguments = Vec::new();
        if let Some(data) = &self.data {
            arguments.extend(["--data".into(), data.clone().into_os_string()]);
        }
        if let Some(listen) = self.listen {
            arguments.extend(["--listen".into(), listen.to_string().into()]);
        }
        if let Some(log) = &self.log {
            arguments.extend(["--log".into(), log.clone().into_os_string()]);
        }
        arguments
    }
}

pub(crate) struct Watcher {
    _alive: ChildStdin,
    _process: Child,
}

pub(crate) fn watch(forge: u32, options: &Options) -> Result<Watcher, WatchError> {
    let mut process = Command::new(std::env::current_exe().map_err(WatchError::Executable)?)
        .arg("--restart-after")
        .arg(forge.to_string())
        .args(options.arguments())
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|source| WatchError::Spawn { forge, source })?;
    let alive = process
        .stdin
        .take()
        .expect("invariant: the watching process's stdin is piped");
    Ok(Watcher {
        _alive: alive,
        _process: process,
    })
}

fn recorded(path: &Path) -> Result<Option<u32>, WatchError> {
    match std::fs::read_to_string(path) {
        Ok(text) => text
            .trim()
            .parse()
            .map(Some)
            .map_err(|source| WatchError::ProcessId {
                path: path.to_owned(),
                source,
            }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(WatchError::Read {
            path: path.to_owned(),
            source,
        }),
    }
}

fn judged(forge: u32, data: &Path) -> Result<Verdict, WatchError> {
    Ok(verdict(
        forge,
        recorded(&data.join("forge.pid"))?,
        recorded(&data.join("forge.stop"))?,
    ))
}

pub(crate) fn ended(forge: u32, data: &Path) -> Result<Verdict, WatchError> {
    std::io::stdin()
        .read_to_end(&mut Vec::new())
        .map_err(|source| WatchError::Wait { forge, source })?;
    judged(forge, data)
}

pub(crate) fn restart(forge: u32, data: &Path, options: &Options) -> Result<Verdict, WatchError> {
    std::thread::sleep(DELAY);
    if judged(forge, data)? == Verdict::Leave {
        return Ok(Verdict::Leave);
    }
    Command::new(std::env::current_exe().map_err(WatchError::Executable)?)
        .args(options.arguments())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_started| Verdict::Restart)
        .map_err(|source| WatchError::Restart { forge, source })
}
