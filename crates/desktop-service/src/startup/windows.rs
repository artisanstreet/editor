use super::{Forge, keeper::Owner};
use std::{
    ffi::OsString,
    io,
    os::windows::{ffi::OsStringExt as _, process::CommandExt as _},
    path::PathBuf,
    process::{Child, Command, Stdio},
};
use windows::{
    Win32::{
        Foundation::{
            CloseHandle, ERROR_ACCESS_DENIED, ERROR_INVALID_PARAMETER, HANDLE, WAIT_OBJECT_0,
            WAIT_TIMEOUT,
        },
        System::{
            RemoteDesktop::{
                WTS_INFO_CLASS, WTS_SESSION_INFOW, WTSDomainName, WTSEnumerateSessionsW,
                WTSFreeMemory, WTSQuerySessionInformationW, WTSUserName,
            },
            Threading::{
                OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
                PROCESS_SYNCHRONIZE, QueryFullProcessImageNameW, WaitForSingleObject,
            },
        },
    },
    core::{Error as OsError, PWSTR},
};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const LONGEST_PATH: usize = 32_768;
const STOP_FILE: &str = "forge.stop";

pub(super) type SignedInError = SystemError;

#[derive(Debug, thiserror::Error)]
pub(super) enum SystemError {
    #[error("read the name of this account")]
    Name(#[source] std::env::VarError),
    #[error("list the sessions on this computer")]
    Sessions(#[source] OsError),
    #[error("find who uses session {session}")]
    Session {
        session: u32,
        #[source]
        source: OsError,
    },
    #[error("look at process {process}")]
    Process {
        process: u32,
        #[source]
        source: OsError,
    },
    #[error("ask Forge to stop")]
    Stop(#[source] io::Error),
    #[error("start Forge")]
    Start(#[source] io::Error),
}

fn text(session: u32, kind: WTS_INFO_CLASS) -> Result<String, SystemError> {
    let mut found = PWSTR::null();
    let mut bytes = 0;
    unsafe { WTSQuerySessionInformationW(None, session, kind, &raw mut found, &raw mut bytes) }
        .map_err(|source| SystemError::Session { session, source })?;
    let text = String::from_utf16_lossy(unsafe { found.as_wide() });
    unsafe { WTSFreeMemory(found.0.cast()) };
    Ok(text)
}

fn sessions() -> Result<Vec<u32>, SystemError> {
    let mut found: *mut WTS_SESSION_INFOW = std::ptr::null_mut();
    let mut count = 0;
    unsafe { WTSEnumerateSessionsW(None, 0, 1, &raw mut found, &raw mut count) }
        .map_err(SystemError::Sessions)?;
    let count = usize::try_from(count).expect("invariant: a session count fits usize");
    let sessions = unsafe { std::slice::from_raw_parts(found, count) }
        .iter()
        .map(|session| session.SessionId)
        .collect();
    unsafe { WTSFreeMemory(found.cast()) };
    Ok(sessions)
}

pub(super) fn signed_in() -> Result<Owner, SystemError> {
    let name = std::env::var("USERNAME").map_err(SystemError::Name)?;
    let domain = std::env::var("USERDOMAIN").map_err(SystemError::Name)?;
    for session in sessions()? {
        if session == 0 {
            continue;
        }
        let here = text(session, WTSUserName).and_then(|user| {
            Ok(user.eq_ignore_ascii_case(&name)
                && text(session, WTSDomainName)?.eq_ignore_ascii_case(&domain))
        });
        match here {
            Ok(true) => return Ok(Owner::SignedIn),
            Ok(false) => {}
            Err(error) => {
                tracing::debug!(session, error = %diagnostics::chain(&error), "skip a session that just ended");
            }
        }
    }
    Ok(Owner::SignedOut)
}

fn image(handle: HANDLE) -> Result<PathBuf, OsError> {
    let mut path = vec![0_u16; LONGEST_PATH];
    let mut length = u32::try_from(path.len()).expect("invariant: a path length fits in u32");
    unsafe {
        QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(path.as_mut_ptr()),
            &raw mut length,
        )
    }?;
    Ok(PathBuf::from(OsString::from_wide(&path[..length as usize])))
}

pub(super) fn program(process: u32) -> Result<Option<PathBuf>, SystemError> {
    let failed = |source| SystemError::Process { process, source };
    let rights = PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION;
    let handle = match unsafe { OpenProcess(rights, false, process) } {
        Ok(handle) => handle,
        Err(error) if error.code() == ERROR_INVALID_PARAMETER.to_hresult() => return Ok(None),
        Err(error) if error.code() == ERROR_ACCESS_DENIED.to_hresult() => return Ok(None),
        Err(error) => return Err(failed(error)),
    };
    let waited = unsafe { WaitForSingleObject(handle, 0) };
    let waiting = OsError::from_thread();
    let image = if waited == WAIT_TIMEOUT {
        image(handle).map(Some)
    } else if waited == WAIT_OBJECT_0 {
        Ok(None)
    } else {
        Err(waiting)
    };
    unsafe { CloseHandle(handle) }.map_err(failed)?;
    image.map_err(failed)
}

pub(super) fn ask_to_stop(forge: &Forge, process: u32) -> Result<(), SystemError> {
    std::fs::write(forge.data.join(STOP_FILE), process.to_string()).map_err(SystemError::Stop)
}

pub(super) fn start(forge: &Forge) -> Result<Child, SystemError> {
    Command::new(&forge.program)
        .arg("--log")
        .arg(&forge.log)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(SystemError::Start)
}
