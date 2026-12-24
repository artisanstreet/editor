use super::{
    places,
    seats::locked,
    text::wide,
    token::{Token, TokenError},
};
use crate::{
    broker::admission::{AdmissionError, Admissions, Application, RecordError, digest},
    ipc::{DeviceAccess, HelperRole, ScreenSession, SessionId, SessionScene},
    local_file::{self, LocalFileError},
    platform::{Launched, Launcher, Peer},
};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{Seek as _, SeekFrom},
    os::windows::io::{AsRawHandle as _, FromRawHandle as _, OwnedHandle},
    path::{Path, PathBuf},
};
use windows::{
    Win32::{
        Foundation::{HANDLE, HANDLE_FLAG_INHERIT, SetHandleInformation, WAIT_OBJECT_0},
        System::{
            Environment::{CreateEnvironmentBlock, DestroyEnvironmentBlock},
            JobObjects::{
                CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
                JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
                SetInformationJobObject,
            },
            Threading::{
                CREATE_NO_WINDOW, CREATE_UNICODE_ENVIRONMENT, CreateProcessAsUserW,
                DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT,
                InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST,
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROC_THREAD_ATTRIBUTE_JOB_LIST,
                PROCESS_INFORMATION, STARTF_USESTDHANDLES, STARTUPINFOEXW, TerminateProcess,
                UpdateProcThreadAttribute, WaitForSingleObject,
            },
        },
    },
    core::{Error as OsError, PCWSTR, PWSTR},
};

const END_WAIT: u32 = 5_000;
const LOG_LIMIT: u64 = 2 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum LaunchError {
    #[error("session {session} is not a Windows session number")]
    Session {
        session: SessionId,
        #[source]
        source: std::num::ParseIntError,
    },
    #[error("prepare the account a desktop helper runs as")]
    Account(#[from] TokenError),
    #[error("nobody is signed in to session {session}")]
    NobodySignedIn { session: u32 },
    #[error("another person signed in to session {session}")]
    SomeoneElse { session: u32 },
    #[error("session {session} shows a screen that agents may not use")]
    Closed { session: u32 },
    #[error("read which programs were installed")]
    Record(#[from] RecordError),
    #[error("open the computer use helper")]
    Open(#[from] LocalFileError),
    #[error("read the computer use helper")]
    Read(#[source] std::io::Error),
    #[error("check the computer use helper")]
    Admission(#[from] AdmissionError),
    #[error("open the desktop helper log {path}")]
    Log {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("prepare to start a program in session {session}")]
    Prepare {
        session: u32,
        #[source]
        source: OsError,
    },
    #[error("start a program in session {session}")]
    Start {
        session: u32,
        #[source]
        source: OsError,
    },
    #[error("end desktop helper {process}")]
    End {
        process: u32,
        #[source]
        source: OsError,
    },
    #[error("desktop helper {process} did not end")]
    Unending { process: u32 },
}

struct Attributes {
    memory: Vec<u64>,
}

impl Attributes {
    fn new(count: u32) -> Result<Self, OsError> {
        let mut size = 0;
        if unsafe { InitializeProcThreadAttributeList(None, count, None, &raw mut size) }.is_ok()
            || size == 0
        {
            return Err(OsError::from_thread());
        }
        let mut list = Self {
            memory: vec![0; size.div_ceil(size_of::<u64>())],
        };
        unsafe { InitializeProcThreadAttributeList(Some(list.raw()), count, None, &raw mut size) }?;
        Ok(list)
    }

    const fn raw(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        LPPROC_THREAD_ATTRIBUTE_LIST(self.memory.as_mut_ptr().cast())
    }

    fn set(&mut self, attribute: u32, handle: &HANDLE) -> Result<(), OsError> {
        unsafe {
            UpdateProcThreadAttribute(
                self.raw(),
                0,
                attribute as usize,
                Some(std::ptr::from_ref(handle).cast()),
                size_of::<HANDLE>(),
                None,
                None,
            )
        }
    }
}

impl Drop for Attributes {
    fn drop(&mut self) {
        unsafe { DeleteProcThreadAttributeList(self.raw()) };
    }
}

struct Environment(*mut std::ffi::c_void);

impl Environment {
    fn of(token: &Token) -> Result<Self, OsError> {
        let mut block = std::ptr::null_mut();
        unsafe { CreateEnvironmentBlock(&raw mut block, Some(token.raw()), false) }?;
        Ok(Self(block))
    }
}

impl Drop for Environment {
    fn drop(&mut self) {
        if let Err(error) = unsafe { DestroyEnvironmentBlock(self.0) } {
            tracing::warn!(%error, "free a program environment");
        }
    }
}

fn job() -> Result<OwnedHandle, OsError> {
    let job = unsafe { OwnedHandle::from_raw_handle(CreateJobObjectW(None, None)?.0) };
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    unsafe {
        SetInformationJobObject(
            HANDLE(job.as_raw_handle()),
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            u32::try_from(size_of_val(&limits)).expect("invariant: job limits fit in u32"),
        )
    }?;
    Ok(job)
}

fn log() -> Result<File, LaunchError> {
    let path = places::helper_log();
    let open = || {
        let mut file = File::options()
            .create(true)
            .write(true)
            .truncate(false)
            .open(&path)?;
        if file.metadata()?.len() > LOG_LIMIT {
            file.set_len(0)?;
        }
        file.seek(SeekFrom::End(0))?;
        Ok(file)
    };
    open().map_err(|source| LaunchError::Log {
        path: path.clone(),
        source,
    })
}

#[derive(Debug)]
pub(super) struct Child {
    process: OwnedHandle,
    id: u32,
    _job: OwnedHandle,
}

impl Child {
    pub(super) fn start(
        program: &Path,
        argument: Option<&str>,
        token: &Token,
        session: u32,
    ) -> Result<Self, LaunchError> {
        let log = log()?;
        let prepare = |source| LaunchError::Prepare { session, source };
        let output = HANDLE(log.as_raw_handle());
        unsafe { SetHandleInformation(output, HANDLE_FLAG_INHERIT.0, HANDLE_FLAG_INHERIT) }
            .map_err(prepare)?;
        let job = job().map_err(prepare)?;
        let job_handle = HANDLE(job.as_raw_handle());
        let mut attributes = Attributes::new(2).map_err(prepare)?;
        attributes
            .set(PROC_THREAD_ATTRIBUTE_HANDLE_LIST, &output)
            .map_err(prepare)?;
        attributes
            .set(PROC_THREAD_ATTRIBUTE_JOB_LIST, &job_handle)
            .map_err(prepare)?;
        let environment = Environment::of(token).map_err(prepare)?;
        let mut desktop = wide(r"winsta0\default");
        let mut startup = STARTUPINFOEXW::default();
        startup.StartupInfo.cb = u32::try_from(size_of::<STARTUPINFOEXW>())
            .expect("invariant: the startup information fits in u32");
        startup.StartupInfo.lpDesktop = PWSTR(desktop.as_mut_ptr());
        startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        startup.StartupInfo.hStdError = output;
        startup.lpAttributeList = attributes.raw();
        let folder = wide(places::folder());
        let mut command = wide(argument.map_or_else(
            || format!("\"{}\"", program.display()),
            |argument| format!("\"{}\" {argument}", program.display()),
        ));
        let program = wide(program);
        let mut started = PROCESS_INFORMATION::default();
        unsafe {
            CreateProcessAsUserW(
                Some(token.raw()),
                PCWSTR(program.as_ptr()),
                Some(PWSTR(command.as_mut_ptr())),
                None,
                None,
                true,
                CREATE_UNICODE_ENVIRONMENT | CREATE_NO_WINDOW | EXTENDED_STARTUPINFO_PRESENT,
                Some(environment.0.cast_const()),
                PCWSTR(folder.as_ptr()),
                (&raw const startup).cast(),
                &raw mut started,
            )
        }
        .map_err(|source| LaunchError::Start { session, source })?;
        drop(unsafe { OwnedHandle::from_raw_handle(started.hThread.0) });
        Ok(Self {
            process: unsafe { OwnedHandle::from_raw_handle(started.hProcess.0) },
            id: started.dwProcessId,
            _job: job,
        })
    }

    pub(super) fn ended(&self, wait: u32) -> bool {
        let waited = unsafe { WaitForSingleObject(HANDLE(self.process.as_raw_handle()), wait) };
        waited == WAIT_OBJECT_0
    }

    fn end(&self) -> Result<(), LaunchError> {
        if self.ended(0) {
            return Ok(());
        }
        let ended = unsafe { TerminateProcess(HANDLE(self.process.as_raw_handle()), 1) };
        if self.ended(END_WAIT) {
            return Ok(());
        }
        ended.map_err(|source| LaunchError::End {
            process: self.id,
            source,
        })?;
        Err(LaunchError::Unending { process: self.id })
    }
}

pub(super) fn number(session: &SessionId) -> Result<u32, LaunchError> {
    session
        .as_str()
        .parse()
        .map_err(|source| LaunchError::Session {
            session: session.clone(),
            source,
        })
}

#[derive(Debug)]
pub struct HelperLauncher {
    admissions: Admissions,
    system: Token,
    children: BTreeMap<u32, Child>,
}

impl HelperLauncher {
    pub(super) fn new() -> Result<Self, LaunchError> {
        Ok(Self {
            admissions: Admissions::load(&places::record())?,
            system: Token::current()?,
            children: BTreeMap::new(),
        })
    }

    fn check_computer(&self) -> Result<(), LaunchError> {
        let program = local_file::open(&places::computer())?;
        let digest = digest(&program).map_err(LaunchError::Read)?;
        self.admissions
            .admit(Application::Computer, &digest, &places::programs())?;
        Ok(())
    }
}

impl Launcher for HelperLauncher {
    type Error = LaunchError;

    fn launch(
        &mut self,
        role: HelperRole,
        session: &ScreenSession,
    ) -> Result<Launched, LaunchError> {
        let scene = &session.scene;
        let session = number(&session.id)?;
        let token = match (role, scene) {
            (HelperRole::Screen, _) => self.system.in_session(session)?,
            (HelperRole::Agent, SessionScene::Active { account }) if !locked(session) => {
                let person =
                    Token::of_session(session)?.ok_or(LaunchError::NobodySignedIn { session })?;
                if person.account()? != *account {
                    return Err(LaunchError::SomeoneElse { session });
                }
                self.check_computer()?;
                person.unelevated()?
            }
            (
                HelperRole::Agent,
                SessionScene::SignIn | SessionScene::Locked { .. } | SessionScene::Active { .. },
            ) => return Err(LaunchError::Closed { session }),
        };
        let program = places::helper();
        let child = Child::start(&program, None, &token, session)?;
        let process = child.id;
        tracing::info!(process, session, ?role, "started a desktop helper");
        self.children.insert(process, child);
        Ok(Launched::Process(process))
    }

    fn devices(
        &mut self,
        _role: HelperRole,
        _session: &ScreenSession,
        _helper: &Peer,
    ) -> Result<DeviceAccess, LaunchError> {
        Ok(DeviceAccess::Own)
    }

    fn stop(&mut self, helper: &Launched) -> Result<(), LaunchError> {
        let Launched::Process(process) = helper else {
            unreachable!("invariant: Windows desktop helpers are launched as processes");
        };
        let child = self
            .children
            .remove(process)
            .expect("invariant: the broker stops each desktop helper once");
        child.end()
    }
}
