use super::Forge;
use rustix::process::{Pid, Signal, kill_process};
use std::{
    io,
    os::unix::process::CommandExt as _,
    path::PathBuf,
    process::{Child, Command, Stdio},
};

#[derive(Debug, thiserror::Error)]
pub(super) enum SystemError {
    #[error("{0} is not a process")]
    NotAProcess(u32),
    #[error("find the program of process {process}")]
    Program {
        process: u32,
        #[source]
        source: io::Error,
    },
    #[error("signal Forge")]
    Signal(#[source] io::Error),
    #[error("start Forge")]
    Start(#[source] io::Error),
}

fn pid(process: u32) -> Result<Pid, SystemError> {
    i32::try_from(process)
        .into_iter()
        .find_map(Pid::from_raw)
        .ok_or(SystemError::NotAProcess(process))
}

#[cfg(target_os = "macos")]
fn running(process: Pid) -> io::Result<PathBuf> {
    use std::{ffi::OsString, os::unix::ffi::OsStringExt as _};
    const LONGEST: u32 = 4096;
    let mut path = vec![0_u8; LONGEST as usize];
    let length = unsafe {
        libc::proc_pidpath(
            process.as_raw_nonzero().get(),
            path.as_mut_ptr().cast(),
            LONGEST,
        )
    };
    match usize::try_from(length) {
        Ok(length) if length > 0 => {
            path.truncate(length);
            Ok(PathBuf::from(OsString::from_vec(path)))
        }
        Ok(_) | Err(_) => Err(io::Error::last_os_error()),
    }
}

#[cfg(not(target_os = "macos"))]
fn running(process: Pid) -> io::Result<PathBuf> {
    std::fs::read_link(format!("/proc/{}/exe", process.as_raw_nonzero()))
}

pub(super) fn program(process: u32) -> Result<Option<PathBuf>, SystemError> {
    match running(pid(process)?) {
        Ok(path) => Ok(Some(path)),
        Err(error)
            if error.kind() == io::ErrorKind::NotFound
                || error.raw_os_error() == Some(rustix::io::Errno::SRCH.raw_os_error()) =>
        {
            Ok(None)
        }
        Err(source) => Err(SystemError::Program { process, source }),
    }
}

pub(super) fn ask_to_stop(_forge: &Forge, process: u32) -> Result<(), SystemError> {
    kill_process(pid(process)?, Signal::TERM).map_err(|error| SystemError::Signal(error.into()))
}

pub(super) fn start(forge: &Forge) -> Result<Child, SystemError> {
    Command::new(&forge.program)
        .arg("--log")
        .arg(&forge.log)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .map_err(SystemError::Start)
}
