use crate::sys::{self, RunError};
use std::collections::BTreeSet;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const CONTROL_GROUPS: &str = "/sys/fs/cgroup";
const FORGE_SUBGROUP: &str = "forge";
const UPDATE_WAITER: &str = "systemd-run";
const SETTLE_DEADLINE: Duration = Duration::from_secs(30);

#[derive(Debug, thiserror::Error)]
pub(crate) enum LeftoversError {
    #[error("ask systemd for the control group of {unit}")]
    Group {
        unit: String,
        #[source]
        source: RunError,
    },
    #[error("read {}", path.display())]
    Read {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("end the process {pid} that waits for an update")]
    End {
        pid: u32,
        #[source]
        source: RunError,
    },
}

struct Leftover {
    pid: u32,
    name: String,
}

pub(super) fn clear(unit: &str) -> Result<(), LeftoversError> {
    let group = sys::output(
        "systemctl",
        &["--user", "show", "--property=ControlGroup", "--value", unit],
    )
    .map_err(|source| LeftoversError::Group {
        unit: unit.to_owned(),
        source,
    })?;
    match group.trim().strip_prefix('/') {
        Some(group) if !group.is_empty() => settle(
            &Path::new(CONTROL_GROUPS).join(group).join(FORGE_SUBGROUP),
            SETTLE_DEADLINE,
        ),
        _ => Ok(()),
    }
}

fn settle(group: &Path, deadline: Duration) -> Result<(), LeftoversError> {
    let started = Instant::now();
    let mut ended = BTreeSet::new();
    loop {
        let left = leftovers(group)?;
        for waiter in left.iter().filter(|left| left.name == UPDATE_WAITER) {
            if ended.insert(waiter.pid) {
                end(waiter.pid)?;
            }
        }
        let only_we_remain = left.iter().all(|left| left.pid == std::process::id());
        if only_we_remain || started.elapsed() >= deadline {
            return Ok(());
        }
        std::thread::sleep(super::POLL);
    }
}

fn end(pid: u32) -> Result<(), LeftoversError> {
    match sys::run("kill", &["-TERM", &pid.to_string()]) {
        Err(RunError::Failed { .. }) if name(pid)?.is_none() => Ok(()),
        ended => ended.map_err(|source| LeftoversError::End { pid, source }),
    }
}

fn leftovers(group: &Path) -> Result<Vec<Leftover>, LeftoversError> {
    let mut found = Vec::new();
    let mut groups = vec![group.to_owned()];
    while let Some(group) = groups.pop() {
        let path = group.join("cgroup.procs");
        for pid in read(&path)?.iter().flat_map(|text| text.lines()) {
            let pid = pid
                .parse()
                .expect("invariant: the kernel lists a control group's processes by id");
            if let Some(name) = name(pid)? {
                found.push(Leftover { pid, name });
            }
        }
        let unreadable = |source| LeftoversError::Read {
            path: group.clone(),
            source,
        };
        let entries = match std::fs::read_dir(&group) {
            Ok(entries) => entries,
            Err(error) if gone(&error) => continue,
            Err(source) => return Err(unreadable(source)),
        };
        for entry in entries {
            let entry = entry.map_err(unreadable)?;
            if entry.file_type().map_err(unreadable)?.is_dir() {
                groups.push(entry.path());
            }
        }
    }
    Ok(found)
}

fn name(pid: u32) -> Result<Option<String>, LeftoversError> {
    Ok(
        read(&Path::new("/proc").join(pid.to_string()).join("comm"))?
            .map(|name| name.trim_end().to_owned()),
    )
}

fn read(path: &Path) -> Result<Option<String>, LeftoversError> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if gone(&error) => Ok(None),
        Err(source) => Err(LeftoversError::Read {
            path: path.to_owned(),
            source,
        }),
    }
}

fn gone(error: &io::Error) -> bool {
    const NO_SUCH_PROCESS: i32 = 3;
    const NO_SUCH_DEVICE: i32 = 19;
    error.kind() == io::ErrorKind::NotFound
        || matches!(error.raw_os_error(), Some(NO_SUCH_PROCESS | NO_SUCH_DEVICE))
}

#[cfg(all(test, target_os = "linux"))]
#[path = "../../tests/service/leftovers.rs"]
mod tests;
