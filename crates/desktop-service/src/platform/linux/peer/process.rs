#[expect(
    unsafe_code,
    reason = "the kernel hands out the process behind a socket through a raw socket option"
)]
mod pidfd;

use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    process::{Pid, PidfdFlags, pidfd_open},
};
use std::{
    ffi::OsStr,
    fs::File,
    os::{
        fd::{AsFd, OwnedFd},
        unix::ffi::OsStrExt as _,
    },
    path::{Path, PathBuf},
};

const REPLACED: &[u8] = b" (deleted)";

#[derive(Debug, thiserror::Error)]
pub(super) enum ProgramError {
    #[error("follow process {process}")]
    Follow {
        process: u32,
        #[source]
        source: rustix::io::Errno,
    },
    #[error("open the program of process {process}")]
    Open {
        process: u32,
        #[source]
        source: std::io::Error,
    },
    #[error("process {process} ended while its program was opened")]
    Ended { process: u32 },
}

#[derive(Debug)]
pub(super) struct Running {
    pub(super) executable: File,
    pub(super) program: PathBuf,
}

pub(super) fn original(link: &Path) -> PathBuf {
    let bytes = link.as_os_str().as_bytes();
    PathBuf::from(OsStr::from_bytes(
        bytes.strip_suffix(REPLACED).unwrap_or(bytes),
    ))
}

fn follow(socket: impl AsFd, process: u32) -> Result<OwnedFd, rustix::io::Errno> {
    match pidfd::behind(socket.as_fd()) {
        Err(rustix::io::Errno::NOPROTOOPT) => {
            let process = i32::try_from(process)
                .ok()
                .and_then(Pid::from_raw)
                .ok_or(rustix::io::Errno::SRCH)?;
            pidfd_open(process, PidfdFlags::empty())
        }
        result => result,
    }
}

fn alive(life: &OwnedFd) -> Result<bool, rustix::io::Errno> {
    let mut waiting = [PollFd::new(life, PollFlags::IN)];
    let now = Timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    rustix::io::retry_on_intr(|| poll(&mut waiting, Some(&now))).map(|ended| ended == 0)
}

impl Running {
    pub(super) fn behind(socket: impl AsFd, process: u32) -> Result<Self, ProgramError> {
        let lost = |source| ProgramError::Follow { process, source };
        let failed = |source| ProgramError::Open { process, source };
        let life = follow(socket, process).map_err(lost)?;
        let link = PathBuf::from(format!("/proc/{process}/exe"));
        let executable = File::open(&link).map_err(failed)?;
        let program = original(&std::fs::read_link(&link).map_err(failed)?);
        if alive(&life).map_err(lost)? {
            Ok(Self {
                executable,
                program,
            })
        } else {
            Err(ProgramError::Ended { process })
        }
    }
}

#[cfg(test)]
#[path = "../../../../tests/platform/linux/peer/process.rs"]
mod tests;
