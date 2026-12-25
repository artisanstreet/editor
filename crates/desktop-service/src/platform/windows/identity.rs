use super::{
    places,
    token::{Token, TokenError},
};
use crate::{
    broker::admission::{AdmissionError, Admissions, Application, digest},
    ipc::{Program, SessionId},
    local_file::{self, LocalFileError},
    platform::Peer,
};
use std::{
    ffi::OsString,
    os::windows::{
        ffi::OsStringExt as _,
        io::{AsRawHandle as _, FromRawHandle as _, OwnedHandle},
    },
    path::Path,
    time::SystemTime,
};
use windows::{
    Win32::{
        Foundation::{FILETIME, HANDLE},
        System::Threading::{
            GetProcessTimes, OpenProcess, PROCESS_NAME_NATIVE, PROCESS_QUERY_LIMITED_INFORMATION,
            QueryFullProcessImageNameW,
        },
    },
    core::{Error as OsError, PWSTR},
};

const LONGEST_PATH: usize = 32_768;
const TICKS_TO_1970: u64 = 116_444_736_000_000_000;

#[derive(Debug, thiserror::Error)]
pub(super) enum IdentifyError {
    #[error("open process {process}")]
    Open {
        process: u32,
        #[source]
        source: OsError,
    },
    #[error("read when process {process} started")]
    Started {
        process: u32,
        #[source]
        source: OsError,
    },
    #[error("process {process} started after the connection it would own")]
    Reused { process: u32 },
    #[error("find the program of process {process}")]
    Program {
        process: u32,
        #[source]
        source: OsError,
    },
    #[error("find the account of process {process}")]
    Account {
        process: u32,
        #[source]
        source: TokenError,
    },
}

#[derive(Debug, thiserror::Error)]
enum Unrecognized {
    #[error("reach the running program")]
    Reach(#[from] LocalFileError),
    #[error("read the running program")]
    Read(#[source] std::io::Error),
    #[error("admit the running program")]
    Admission(#[from] AdmissionError),
}

fn program(process: u32, handle: &OwnedHandle) -> Result<OsString, IdentifyError> {
    let mut buffer = vec![0_u16; LONGEST_PATH];
    let mut length = u32::try_from(buffer.len()).expect("invariant: a path length fits in u32");
    unsafe {
        QueryFullProcessImageNameW(
            HANDLE(handle.as_raw_handle()),
            PROCESS_NAME_NATIVE,
            PWSTR(buffer.as_mut_ptr()),
            &raw mut length,
        )
    }
    .map_err(|source| IdentifyError::Program { process, source })?;
    Ok(OsString::from_wide(&buffer[..length as usize]))
}

fn ticks(moment: SystemTime) -> u64 {
    let since = moment
        .duration_since(SystemTime::UNIX_EPOCH)
        .expect("invariant: this computer's clock is after 1970");
    TICKS_TO_1970 + u64::try_from(since.as_nanos() / 100).expect("invariant: the time fits in u64")
}

fn started_before(
    process: u32,
    handle: &OwnedHandle,
    connected: SystemTime,
) -> Result<(), IdentifyError> {
    let mut started = FILETIME::default();
    let (mut ended, mut kernel, mut user) = (started, started, started);
    unsafe {
        GetProcessTimes(
            HANDLE(handle.as_raw_handle()),
            &raw mut started,
            &raw mut ended,
            &raw mut kernel,
            &raw mut user,
        )
    }
    .map_err(|source| IdentifyError::Started { process, source })?;
    let started = u64::from(started.dwHighDateTime) << 32 | u64::from(started.dwLowDateTime);
    if started <= ticks(connected) {
        Ok(())
    } else {
        Err(IdentifyError::Reused { process })
    }
}

fn is_helper(program: &Path) -> bool {
    match local_file::device_path(&places::helper()) {
        Ok(helper) => helper.as_os_str().eq_ignore_ascii_case(program.as_os_str()),
        Err(error) => {
            tracing::debug!(error = %diagnostics::chain(&error), "find the desktop helper");
            false
        }
    }
}

fn recognize(device: &OsString, admissions: &Admissions) -> Result<Program, Unrecognized> {
    let program = local_file::from_device(device)?;
    if is_helper(&program) {
        return Ok(Program::Helper);
    }
    let file = local_file::open(&program)?;
    let digest = digest(&file).map_err(Unrecognized::Read)?;
    let folder = program
        .parent()
        .expect("invariant: a program on a drive is in a folder");
    admissions.admit(Application::Forge, &digest, folder)?;
    Ok(Program::Forge)
}

pub(super) fn identify(
    process: u32,
    connected: SystemTime,
    admissions: &Admissions,
) -> Result<Peer, IdentifyError> {
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process) }
        .map(|handle| unsafe { OwnedHandle::from_raw_handle(handle.0) })
        .map_err(|source| IdentifyError::Open { process, source })?;
    started_before(process, &handle, connected)?;
    let account_failed = |source| IdentifyError::Account { process, source };
    let token = Token::of_process(&handle).map_err(account_failed)?;
    let elevated = token.elevated().map_err(account_failed)?;
    let program = match recognize(&program(process, &handle)?, admissions) {
        Ok(program) => program,
        Err(error) if elevated => {
            tracing::info!(process, error = %diagnostics::chain(&error), "met an administrator's program");
            Program::Administrator
        }
        Err(error) => {
            tracing::warn!(process, error = %diagnostics::chain(&error), "met a program nobody vouches for");
            Program::UnrecognizedForge
        }
    };
    tracing::info!(process, ?program, "identified a desktop connection");
    Ok(Peer {
        process,
        account: token.account().map_err(account_failed)?,
        session: Some(SessionId::new(
            token.session().map_err(account_failed)?.to_string(),
        )),
        program,
    })
}
