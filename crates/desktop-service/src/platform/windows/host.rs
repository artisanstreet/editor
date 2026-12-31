use super::{
    attention::{self, SendAttentionError},
    places, service,
};
use crate::broker::RunError;
use diagnostics::log_file::{Limit, OpenLogError};
use std::{
    os::windows::io::RawHandle,
    sync::{Mutex, OnceLock, PoisonError, mpsc},
    time::Duration,
};
use tokio::sync::watch;
use windows::{
    Win32::{
        Foundation::{ERROR_CALL_NOT_IMPLEMENTED, ERROR_SERVICE_SPECIFIC_ERROR, NO_ERROR},
        System::Services::{
            RegisterServiceCtrlHandlerExW, SERVICE_ACCEPT_SESSIONCHANGE, SERVICE_ACCEPT_SHUTDOWN,
            SERVICE_ACCEPT_STOP, SERVICE_CONTROL_INTERROGATE, SERVICE_CONTROL_SESSIONCHANGE,
            SERVICE_CONTROL_SHUTDOWN, SERVICE_CONTROL_STOP, SERVICE_RUNNING, SERVICE_START_PENDING,
            SERVICE_STATUS, SERVICE_STATUS_CURRENT_STATE, SERVICE_STATUS_HANDLE,
            SERVICE_STOP_PENDING, SERVICE_STOPPED, SERVICE_TABLE_ENTRYW, SERVICE_WIN32_OWN_PROCESS,
            SetServiceStatus, StartServiceCtrlDispatcherW,
        },
    },
    core::{Error as OsError, PCWSTR, PWSTR},
};

const START: Duration = Duration::from_secs(30);
const PENDING_HINT: u32 = 15_000;
const LOG: Limit = Limit {
    bytes: 2 * 1024 * 1024,
    archives: 1,
};

#[derive(Debug, thiserror::Error)]
pub enum HostError {
    #[error("open the desktop service log")]
    Log(#[from] OpenLogError),
    #[error("start the desktop service log")]
    Subscribe(#[from] diagnostics::SubscribeError),
    #[error("start the thread that listens to Windows")]
    Thread(#[source] std::io::Error),
    #[error("Windows runs this program only as a service")]
    Dispatch(#[source] OsError),
    #[error("Windows did not start the service")]
    Late(#[source] mpsc::RecvTimeoutError),
    #[error("listen for Windows service controls")]
    Handler(#[source] OsError),
    #[error("tell Windows how the service is doing")]
    Status(#[source] OsError),
    #[error("restore the secure attention policy")]
    Attention(#[from] SendAttentionError),
    #[error("serve remote desktop")]
    Serve(#[from] RunError),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Signal {
    pub(super) stopping: bool,
}

#[derive(Clone, Copy, Debug)]
struct StatusHandle(RawHandle);

unsafe impl Send for StatusHandle {}

static SIGNALS: OnceLock<watch::Sender<Signal>> = OnceLock::new();
static STATUS: Mutex<Option<StatusHandle>> = Mutex::new(None);
static STARTED: Mutex<Option<mpsc::Sender<Result<(), HostError>>>> = Mutex::new(None);

fn signal() -> &'static watch::Sender<Signal> {
    SIGNALS.get_or_init(|| watch::Sender::new(Signal::default()))
}

pub(super) fn signals() -> watch::Receiver<Signal> {
    signal().subscribe()
}

fn report(state: SERVICE_STATUS_CURRENT_STATE, exit: u32) -> Result<(), HostError> {
    let handle = *STATUS.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(handle) = handle else {
        return Ok(());
    };
    let accepted = if state == SERVICE_RUNNING {
        SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN | SERVICE_ACCEPT_SESSIONCHANGE
    } else {
        0
    };
    let pending = state == SERVICE_START_PENDING || state == SERVICE_STOP_PENDING;
    let status = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: state,
        dwControlsAccepted: accepted,
        dwWin32ExitCode: if exit == 0 {
            NO_ERROR.0
        } else {
            ERROR_SERVICE_SPECIFIC_ERROR.0
        },
        dwServiceSpecificExitCode: exit,
        dwCheckPoint: 0,
        dwWaitHint: if pending { PENDING_HINT } else { 0 },
    };
    unsafe { SetServiceStatus(SERVICE_STATUS_HANDLE(handle.0), &raw const status) }
        .map_err(HostError::Status)
}

pub(super) fn ready() -> Result<(), HostError> {
    report(SERVICE_RUNNING, 0)
}

unsafe extern "system" fn control(
    control: u32,
    _event: u32,
    _data: *mut std::ffi::c_void,
    _context: *mut std::ffi::c_void,
) -> u32 {
    match control {
        SERVICE_CONTROL_STOP | SERVICE_CONTROL_SHUTDOWN => {
            if let Err(error) = report(SERVICE_STOP_PENDING, 0) {
                tracing::warn!(error = %diagnostics::chain(&error), "report that the service is stopping");
            }
            signal().send_modify(|signal| signal.stopping = true);
        }
        SERVICE_CONTROL_SESSIONCHANGE => {
            signal().send_modify(|_| {});
        }
        SERVICE_CONTROL_INTERROGATE => {}
        _ => return ERROR_CALL_NOT_IMPLEMENTED.0,
    }
    NO_ERROR.0
}

unsafe extern "system" fn service_main(_count: u32, _arguments: *mut PWSTR) {
    let name = service::name();
    let started =
        unsafe { RegisterServiceCtrlHandlerExW(PCWSTR(name.as_ptr()), Some(control), None) }
            .map_err(HostError::Handler)
            .and_then(|handle| {
                *STATUS.lock().unwrap_or_else(PoisonError::into_inner) =
                    Some(StatusHandle(handle.0));
                report(SERVICE_START_PENDING, 0)
            });
    tell(started);
}

fn tell(started: Result<(), HostError>) {
    let sender = STARTED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take();
    match sender {
        Some(sender) => sender
            .send(started)
            .expect("invariant: the service waits until Windows starts it"),
        None => {
            if let Err(error) = started {
                tracing::error!(error = %diagnostics::chain(&error), "listen to Windows");
            }
        }
    }
}

fn dispatch() {
    let mut name = service::name();
    let table = [
        SERVICE_TABLE_ENTRYW {
            lpServiceName: PWSTR(name.as_mut_ptr()),
            lpServiceProc: Some(service_main),
        },
        SERVICE_TABLE_ENTRYW::default(),
    ];
    if let Err(error) = unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) } {
        tell(Err(HostError::Dispatch(error)));
    }
}

pub(super) fn run(serve: impl FnOnce() -> Result<(), RunError>) -> Result<(), HostError> {
    let (sender, started) = mpsc::channel();
    *STARTED.lock().unwrap_or_else(PoisonError::into_inner) = Some(sender);
    let dispatcher = std::thread::Builder::new()
        .name("windows-service".to_owned())
        .spawn(dispatch)
        .map_err(HostError::Thread)?;
    started.recv_timeout(START).map_err(HostError::Late)??;
    let served = log().and_then(|()| {
        attention::restore()?;
        tracing::info!(
            version = env!("CARGO_PKG_VERSION"),
            "the desktop service started"
        );
        serve()?;
        Ok(())
    });
    let outcome = if signal().borrow().stopping {
        Ok(())
    } else {
        served
    };
    if let Err(error) = &outcome {
        tracing::error!(error = %diagnostics::chain(error), "the desktop service failed");
    }
    report(SERVICE_STOPPED, u32::from(outcome.is_err()))?;
    dispatcher
        .join()
        .expect("invariant: listening to Windows does not panic");
    outcome
}

fn log() -> Result<(), HostError> {
    let writer = diagnostics::log_file::open(&places::log(), LOG)?;
    diagnostics::subscribe("info", Mutex::new(writer))?;
    Ok(())
}

#[cfg(test)]
#[path = "../../../tests/platform/windows/host.rs"]
mod tests;
