use super::{
    access::{Descriptor, first_open_ancestor},
    attention::{self, SendAttentionError},
    delivery::{self, DeliveryError, clear},
    places,
    text::wide,
};
use crate::{
    broker::{
        LoadSettingsError, SaveSettingsError, Settings,
        admission::{Installed, RecordError},
    },
    ipc::Access,
    platform::{Installation, Service, ServiceStatus},
};
use std::{
    os::windows::io::{AsRawHandle as _, FromRawHandle as _, OwnedHandle},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{
            ERROR_SERVICE_ALREADY_RUNNING, ERROR_SERVICE_DOES_NOT_EXIST, ERROR_SERVICE_NOT_ACTIVE,
            HANDLE, WAIT_OBJECT_0,
        },
        Security::DACL_SECURITY_INFORMATION,
        System::{
            Services::{
                ChangeServiceConfig2W, ChangeServiceConfigW, CloseServiceHandle, ControlService,
                CreateServiceW, DeleteService, OpenSCManagerW, OpenServiceW, QueryServiceStatusEx,
                SC_ACTION, SC_ACTION_RESTART, SC_HANDLE, SC_MANAGER_CONNECT,
                SC_MANAGER_CREATE_SERVICE, SC_STATUS_PROCESS_INFO, SERVICE_ALL_ACCESS,
                SERVICE_AUTO_START, SERVICE_CONFIG, SERVICE_CONFIG_DESCRIPTION,
                SERVICE_CONFIG_FAILURE_ACTIONS, SERVICE_CONFIG_FAILURE_ACTIONS_FLAG,
                SERVICE_CONTROL_STOP, SERVICE_DESCRIPTIONW, SERVICE_ERROR_NORMAL,
                SERVICE_FAILURE_ACTIONS_FLAG, SERVICE_FAILURE_ACTIONSW, SERVICE_QUERY_STATUS,
                SERVICE_RUNNING, SERVICE_START, SERVICE_STATUS, SERVICE_STATUS_PROCESS,
                SERVICE_STOP, SERVICE_STOPPED, SERVICE_WIN32_OWN_PROCESS, SetServiceObjectSecurity,
                StartServiceW,
            },
            Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject},
        },
    },
    core::{Error as OsError, PCWSTR, PWSTR, w},
};

const NAME: &str = "ArtisanDesktopService";
const TITLE: PCWSTR = w!("Remote Desktops for Artisan Editor");
const DESCRIPTION: &str = "Lets remote desktop in Artisan follow the sign-in, lock and administrator screens of this computer.";
const FOLDER_ACCESS: &str = "O:BAG:SYD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;0x1200a9;;;BU)";
const SERVICE_ACCESS: &str = "D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;0x2008d;;;AU)";
const WAIT: Duration = Duration::from_secs(25);
const STEP: Duration = Duration::from_millis(50);
const FORGET_FAILURES: u32 = 24 * 60 * 60;

#[derive(Debug, thiserror::Error)]
pub enum ServiceError {
    #[error("reach the Windows service manager")]
    Manager(#[source] OsError),
    #[error("open the Artisan remote desktop service")]
    Open(#[source] OsError),
    #[error("read the state of the Artisan remote desktop service")]
    Query(#[source] OsError),
    #[error("register the Artisan remote desktop service")]
    Register(#[source] OsError),
    #[error("configure the Artisan remote desktop service")]
    Configure(#[source] OsError),
    #[error("start the Artisan remote desktop service")]
    Start(#[source] OsError),
    #[error("the Artisan remote desktop service stopped while starting")]
    Ended,
    #[error("stop the Artisan remote desktop service")]
    Stop(#[source] OsError),
    #[error("wait for the Artisan remote desktop service to end")]
    Process(#[source] OsError),
    #[error("remove the Artisan remote desktop service")]
    Remove(#[source] OsError),
    #[error("the Artisan remote desktop service did not finish in time")]
    Late,
    #[error("copy the remote desktop programs")]
    Delivery(#[from] DeliveryError),
    #[error("record which programs were installed")]
    Record(#[from] RecordError),
    #[error(
        "{folder} holds the remote desktop programs, but people other than administrators can change {open}"
    )]
    OpenSource { folder: PathBuf, open: PathBuf },
    #[error("read who may change {path}")]
    Access {
        path: PathBuf,
        #[source]
        source: OsError,
    },
    #[error("the update failed and the previous version could not be put back")]
    PutBack {
        #[source]
        source: Box<Self>,
    },
    #[error("protect {path}")]
    Protect {
        path: PathBuf,
        #[source]
        source: OsError,
    },
    #[error("write {path}")]
    Write {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("read {path}")]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("read the settings already on this computer")]
    Settings(#[from] LoadSettingsError),
    #[error("save the first settings")]
    Save(#[from] SaveSettingsError),
    #[error("restore the secure attention policy")]
    Attention(#[from] SendAttentionError),
}

pub(super) fn name() -> Vec<u16> {
    wide(NAME)
}

struct Handle(SC_HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        if let Err(error) = unsafe { CloseServiceHandle(self.0) } {
            tracing::warn!(%error, "close a Windows service handle");
        }
    }
}

fn manager(access: u32) -> Result<Handle, ServiceError> {
    unsafe { OpenSCManagerW(None, None, access) }
        .map(Handle)
        .map_err(ServiceError::Manager)
}

fn find(access: u32) -> Result<Option<Handle>, ServiceError> {
    let manager = manager(SC_MANAGER_CONNECT)?;
    let name = name();
    match unsafe { OpenServiceW(manager.0, PCWSTR(name.as_ptr()), access) } {
        Ok(service) => Ok(Some(Handle(service))),
        Err(error) if error.code() == ERROR_SERVICE_DOES_NOT_EXIST.to_hresult() => Ok(None),
        Err(error) => Err(ServiceError::Open(error)),
    }
}

fn existing(access: u32) -> Result<Handle, ServiceError> {
    find(access)?.ok_or_else(|| {
        ServiceError::Open(OsError::from_hresult(
            ERROR_SERVICE_DOES_NOT_EXIST.to_hresult(),
        ))
    })
}

fn state(service: &Handle) -> Result<SERVICE_STATUS_PROCESS, ServiceError> {
    let mut bytes = [0_u8; size_of::<SERVICE_STATUS_PROCESS>()];
    let mut needed = 0;
    unsafe {
        QueryServiceStatusEx(
            service.0,
            SC_STATUS_PROCESS_INFO,
            Some(&mut bytes),
            &raw mut needed,
        )
    }
    .map_err(ServiceError::Query)?;
    Ok(unsafe {
        bytes
            .as_ptr()
            .cast::<SERVICE_STATUS_PROCESS>()
            .read_unaligned()
    })
}

pub(super) fn process() -> Result<Option<u32>, ServiceError> {
    let Some(service) = find(SERVICE_QUERY_STATUS)? else {
        return Ok(None);
    };
    let state = state(&service)?;
    Ok(Some(state.dwProcessId).filter(|process| *process != 0))
}

fn within<T>(mut done: impl FnMut() -> Result<Option<T>, ServiceError>) -> Result<T, ServiceError> {
    let deadline = Instant::now() + WAIT;
    loop {
        if let Some(value) = done()? {
            return Ok(value);
        }
        if Instant::now() >= deadline {
            return Err(ServiceError::Late);
        }
        std::thread::sleep(STEP);
    }
}

fn halt(service: &Handle) -> Result<(), ServiceError> {
    let running = state(service)?;
    let process = if running.dwProcessId == 0 {
        None
    } else {
        Some(
            unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, running.dwProcessId) }
                .map(|handle| unsafe { OwnedHandle::from_raw_handle(handle.0) })
                .map_err(ServiceError::Process)?,
        )
    };
    let mut status = SERVICE_STATUS::default();
    if let Err(error) = unsafe { ControlService(service.0, SERVICE_CONTROL_STOP, &raw mut status) }
        && error.code() != ERROR_SERVICE_NOT_ACTIVE.to_hresult()
    {
        return Err(ServiceError::Stop(error));
    }
    within(|| Ok((state(service)?.dwCurrentState == SERVICE_STOPPED).then_some(())))?;
    if let Some(process) = process {
        let wait = u32::try_from(WAIT.as_millis()).expect("invariant: the wait fits in u32");
        if unsafe { WaitForSingleObject(HANDLE(process.as_raw_handle()), wait) } != WAIT_OBJECT_0 {
            return Err(ServiceError::Late);
        }
    }
    Ok(())
}

fn configure<T>(service: &Handle, kind: SERVICE_CONFIG, value: &T) -> Result<(), ServiceError> {
    unsafe { ChangeServiceConfig2W(service.0, kind, Some(std::ptr::from_ref(value).cast())) }
        .map_err(ServiceError::Configure)
}

fn register() -> Result<(), ServiceError> {
    let program = wide(format!("\"{}\"", places::service().display()));
    let program = PCWSTR(program.as_ptr());
    let name = name();
    let service = if let Some(service) = find(SERVICE_ALL_ACCESS)? {
        unsafe {
            ChangeServiceConfigW(
                service.0,
                SERVICE_WIN32_OWN_PROCESS,
                SERVICE_AUTO_START,
                SERVICE_ERROR_NORMAL,
                program,
                None,
                None,
                None,
                w!("LocalSystem"),
                None,
                TITLE,
            )
        }
        .map_err(ServiceError::Configure)?;
        service
    } else {
        let manager = manager(SC_MANAGER_CONNECT | SC_MANAGER_CREATE_SERVICE)?;
        unsafe {
            CreateServiceW(
                manager.0,
                PCWSTR(name.as_ptr()),
                TITLE,
                SERVICE_ALL_ACCESS,
                SERVICE_WIN32_OWN_PROCESS,
                SERVICE_AUTO_START,
                SERVICE_ERROR_NORMAL,
                program,
                None,
                None,
                None,
                None,
                None,
            )
        }
        .map(Handle)
        .map_err(ServiceError::Register)?
    };
    let mut description = wide(DESCRIPTION);
    configure(
        &service,
        SERVICE_CONFIG_DESCRIPTION,
        &SERVICE_DESCRIPTIONW {
            lpDescription: PWSTR(description.as_mut_ptr()),
        },
    )?;
    let mut restarts = [1_000, 5_000, 30_000].map(|delay| SC_ACTION {
        Type: SC_ACTION_RESTART,
        Delay: delay,
    });
    configure(
        &service,
        SERVICE_CONFIG_FAILURE_ACTIONS,
        &SERVICE_FAILURE_ACTIONSW {
            dwResetPeriod: FORGET_FAILURES,
            lpRebootMsg: PWSTR::null(),
            lpCommand: PWSTR::null(),
            cActions: 3,
            lpsaActions: restarts.as_mut_ptr(),
        },
    )?;
    configure(
        &service,
        SERVICE_CONFIG_FAILURE_ACTIONS_FLAG,
        &SERVICE_FAILURE_ACTIONS_FLAG {
            fFailureActionsOnNonCrashFailures: true.into(),
        },
    )?;
    let access = Descriptor::parse(SERVICE_ACCESS).map_err(ServiceError::Configure)?;
    unsafe { SetServiceObjectSecurity(service.0, DACL_SECURITY_INFORMATION, access.raw()) }
        .map_err(ServiceError::Configure)
}

fn write<T>(path: &Path, result: std::io::Result<T>) -> Result<T, ServiceError> {
    result.map_err(|source| ServiceError::Write {
        path: path.to_owned(),
        source,
    })
}

fn closed_source(files: &Path) -> Result<PathBuf, ServiceError> {
    let folder = std::fs::canonicalize(files).map_err(|source| ServiceError::Read {
        path: files.to_owned(),
        source,
    })?;
    match first_open_ancestor(&folder) {
        Ok(None) => Ok(folder),
        Ok(Some(open)) => Err(ServiceError::OpenSource { folder, open }),
        Err(source) => Err(ServiceError::Access {
            path: folder,
            source,
        }),
    }
}

fn settle(installation: &Installation) -> Result<(), ServiceError> {
    register()?;
    let settings = places::settings();
    let kept = settings.exists() && Settings::load(&settings)?.owner == installation.owner;
    if !kept {
        Settings {
            owner: installation.owner.clone(),
            access: Access::Unattended,
        }
        .save(&settings)?;
    }
    Ok(())
}

fn rename(from: &Path, to: &Path) -> Result<(), ServiceError> {
    write(to, std::fs::rename(from, to))
}

fn put_back(previous: &Path) -> Result<(), ServiceError> {
    if let Some(service) = find(SERVICE_STOP | SERVICE_QUERY_STATUS)? {
        halt(&service)?;
    }
    clear(&places::programs())?;
    rename(previous, &places::programs())
}

fn unregister() -> Result<(), ServiceError> {
    if let Some(service) = find(SERVICE_ALL_ACCESS)? {
        halt(&service)?;
        unsafe { DeleteService(service.0) }.map_err(ServiceError::Remove)?;
    }
    within(|| Ok(find(SERVICE_QUERY_STATUS)?.is_none().then_some(())))
}

fn undo(previous: Option<&Path>, staged: &Path, was_running: bool) -> Result<(), ServiceError> {
    if let Some(previous) = previous {
        put_back(previous)?;
    } else {
        unregister()?;
        clear(&places::programs())?;
    }
    clear(staged)?;
    if was_running {
        ManagedService.start()?;
    }
    Ok(())
}

fn stage(source: &Path, installation: &Installation, staged: &Path) -> Result<(), ServiceError> {
    clear(staged)?;
    write(staged, std::fs::create_dir(staged))?;
    delivery::copy(source, &installation.digests, staged)?;
    Installed::of(&installation.version, &installation.digests)?
        .save(&staged.join(places::RECORD))?;
    let version = staged.join(places::VERSION);
    write(&version, std::fs::write(&version, &installation.version))
}

fn place(installation: &Installation) -> Result<(), ServiceError> {
    let source = closed_source(&installation.files)?;
    let folder = places::folder();
    write(&folder, std::fs::create_dir_all(&folder))?;
    Descriptor::parse(FOLDER_ACCESS)
        .and_then(|access| access.protect(&folder))
        .map_err(|source| ServiceError::Protect {
            path: folder.clone(),
            source,
        })?;
    let programs = places::programs();
    let staged = folder.join("next");
    let previous = folder.join("previous");
    if previous.exists() {
        put_back(&previous)?;
    }
    if let Err(error) = stage(&source, installation, &staged) {
        clear(&staged)?;
        return Err(error);
    }
    let was_running = match find(SERVICE_STOP | SERVICE_QUERY_STATUS)? {
        Some(service) => {
            let running = state(&service)?.dwCurrentState != SERVICE_STOPPED;
            halt(&service)?;
            running
        }
        None => false,
    };
    let kept = programs.exists();
    if kept && let Err(error) = rename(&programs, &previous) {
        clear(&staged)?;
        if was_running {
            ManagedService.start()?;
        }
        return Err(error);
    }
    let finished = rename(&staged, &programs)
        .and_then(|()| settle(installation))
        .and_then(|()| {
            if was_running {
                ManagedService.start()
            } else {
                Ok(())
            }
        });
    if let Err(error) = finished {
        tracing::warn!(error = %diagnostics::chain(&error), "put the previous remote desktop version back");
        undo(kept.then_some(previous.as_path()), &staged, was_running).map_err(|source| {
            ServiceError::PutBack {
                source: Box::new(source),
            }
        })?;
        return Err(error);
    }
    Ok(clear(&previous)?)
}

#[derive(Debug)]
pub struct ManagedService;

impl Service for ManagedService {
    type Error = ServiceError;

    fn program(&self) -> PathBuf {
        places::service()
    }

    fn status(&self) -> Result<ServiceStatus, ServiceError> {
        let Some(service) = find(SERVICE_QUERY_STATUS)? else {
            return Ok(ServiceStatus::Missing);
        };
        let path = places::version();
        let version =
            std::fs::read_to_string(&path).map_err(|source| ServiceError::Read { path, source })?;
        Ok(if state(&service)?.dwCurrentState == SERVICE_RUNNING {
            ServiceStatus::Running { version }
        } else {
            ServiceStatus::Stopped { version }
        })
    }

    fn install(&self, installation: &Installation) -> Result<(), ServiceError> {
        place(installation)
    }

    fn start(&self) -> Result<(), ServiceError> {
        let service = existing(SERVICE_START | SERVICE_QUERY_STATUS)?;
        if let Err(error) = unsafe { StartServiceW(service.0, None) }
            && error.code() != ERROR_SERVICE_ALREADY_RUNNING.to_hresult()
        {
            return Err(ServiceError::Start(error));
        }
        within(|| match state(&service)?.dwCurrentState {
            SERVICE_RUNNING => Ok(Some(())),
            SERVICE_STOPPED => Err(ServiceError::Ended),
            _ => Ok(None),
        })
    }

    fn stop(&self) -> Result<(), ServiceError> {
        halt(&existing(SERVICE_STOP | SERVICE_QUERY_STATUS)?)
    }

    fn remove(&self) -> Result<(), ServiceError> {
        unregister()?;
        attention::restore()?;
        Ok(clear(&places::folder())?)
    }
}
