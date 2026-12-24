use super::{
    identity::{Caller, Standing},
    places,
    sockets::{SocketError, clear, open_to_everyone, prepare_runtime},
};
use crate::{
    ipc::{Account, DeviceAccess, HelperRole, ScreenSession, SessionId, SessionScene},
    platform::{Launched, Launcher, Peer},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    ffi::OsStr,
    io::{BufRead as _, BufReader, Write as _},
    os::{
        fd::{AsFd as _, AsRawFd as _, FromRawFd as _, OwnedFd},
        unix::{
            ffi::OsStrExt as _,
            net::{UnixListener, UnixStream},
        },
    },
    path::PathBuf,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    time::Duration,
};
use tokio::sync::Notify;

static NEXT: AtomicU64 = AtomicU64::new(1);
const ANSWER: Duration = Duration::from_secs(2);

#[derive(Debug, thiserror::Error)]
pub enum PadError {
    #[error("listen for desktop agents")]
    Listen(#[from] SocketError),
    #[error("start the thread that listens for desktop agents")]
    Thread(#[source] std::io::Error),
    #[error("session {0} is not an unlocked desktop of a signed-in account, so agents stay out")]
    NoDesktopForAgents(SessionId),
    #[error("no desktop agent runs in session {0}")]
    NoResident(SessionId),
    #[error("ask the desktop agent in session {session} for a helper")]
    Ask {
        session: SessionId,
        #[source]
        source: std::io::Error,
    },
    #[error("the desktop agent in session {session} did not start a helper in time")]
    Late {
        session: SessionId,
        #[source]
        source: mpsc::RecvTimeoutError,
    },
    #[error("the desktop agent in session {session} could not start a helper: {reason}")]
    Refused { session: SessionId, reason: String },
    #[error("stop helper process {process}")]
    Stop {
        process: u32,
        #[source]
        source: std::io::Error,
    },
    #[error("helper process {process} did not end in time")]
    Stuck { process: u32 },
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) enum PadOrder {
    Start { number: u64, role: HelperRole },
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) enum PadReport {
    Started { number: u64, process: u32 },
    Failed { number: u64, reason: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Resident {
    pub session: SessionId,
    pub account: Account,
}

#[derive(Debug)]
struct Line {
    resident: Resident,
    process: u32,
    orders: UnixStream,
}

type Outcome = Result<u32, String>;

#[derive(Debug, Default)]
struct Shared {
    lines: Mutex<Vec<Line>>,
    waiting: Mutex<BTreeMap<u64, mpsc::Sender<Outcome>>>,
    changed: Arc<Notify>,
}

#[derive(Clone, Debug)]
pub struct Pad(Arc<Shared>);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(super) fn say<T: Serialize>(mut stream: &UnixStream, message: &T) -> std::io::Result<()> {
    let mut line = serde_json::to_vec(message)?;
    line.push(b'\n');
    stream.write_all(&line)
}

impl Shared {
    fn answer(&self, number: u64, outcome: Outcome) {
        let waiting = lock(&self.waiting).remove(&number);
        if waiting.is_none_or(|waiting| waiting.send(outcome).is_err()) {
            tracing::warn!(
                number,
                "a desktop agent answered after its helper was given up"
            );
        }
    }

    fn follow(&self, stream: &UnixStream, process: u32) {
        for line in BufReader::new(stream).lines() {
            let report = line.and_then(|line| Ok(serde_json::from_str(&line)?));
            match report {
                Ok(PadReport::Started { number, process }) => self.answer(number, Ok(process)),
                Ok(PadReport::Failed { number, reason }) => self.answer(number, Err(reason)),
                Err(error) => {
                    tracing::warn!(process, %error, "read a desktop agent");
                    break;
                }
            }
        }
        lock(&self.lines).retain(|line| line.process != process);
        self.changed.notify_one();
    }

    fn greet(self: &Arc<Self>, stream: UnixStream) -> std::io::Result<()> {
        let caller = Caller::of(stream.as_fd()).map_err(std::io::Error::other)?;
        let standing = caller.standing().map_err(std::io::Error::other)?;
        if standing != Standing::Helper {
            return Err(std::io::Error::other(format!(
                "process {} is not the installed desktop helper",
                caller.process()
            )));
        }
        stream.set_write_timeout(Some(ANSWER))?;
        let resident = Resident {
            session: caller.session(),
            account: caller.account(),
        };
        tracing::info!(session = %resident.session, account = %resident.account, "a desktop agent is ready");
        lock(&self.lines).push(Line {
            resident,
            process: caller.process(),
            orders: stream.try_clone()?,
        });
        self.changed.notify_one();
        let shared = Arc::clone(self);
        std::thread::Builder::new()
            .name("desktop-agent".to_owned())
            .spawn(move || shared.follow(&stream, caller.process()))?;
        Ok(())
    }

    fn listen(self: &Arc<Self>, listener: &UnixListener) {
        for stream in listener.incoming() {
            if let Err(error) = stream.and_then(|stream| self.greet(stream)) {
                tracing::warn!(%error, "refuse a desktop agent");
            }
        }
    }
}

fn program_of(process: libc::pid_t) -> Option<PathBuf> {
    let mut path = vec![0_u8; libc::PROC_PIDPATHINFO_MAXSIZE.cast_unsigned() as usize];
    let size = u32::try_from(path.len()).expect("invariant: a path buffer fits in u32");
    let length = unsafe { libc::proc_pidpath(process, path.as_mut_ptr().cast(), size) };
    let length = usize::try_from(length).expect("invariant: proc_pidpath returns a length or zero");
    (length > 0).then(|| PathBuf::from(OsStr::from_bytes(&path[..length])))
}

fn wait_for_end(process: libc::pid_t) -> std::io::Result<bool> {
    let queue = unsafe { libc::kqueue() };
    if queue < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let queue = unsafe { OwnedFd::from_raw_fd(queue) };
    let watch = libc::kevent {
        ident: process.cast_unsigned() as usize,
        filter: libc::EVFILT_PROC,
        flags: libc::EV_ADD | libc::EV_ONESHOT,
        fflags: libc::NOTE_EXIT,
        data: 0,
        udata: std::ptr::null_mut(),
    };
    let mut ended = watch;
    let patience = libc::timespec {
        tv_sec: 2,
        tv_nsec: 0,
    };
    let seen = unsafe {
        libc::kevent(
            queue.as_raw_fd(),
            &raw const watch,
            1,
            &raw mut ended,
            1,
            &raw const patience,
        )
    };
    match seen {
        0 => Ok(false),
        1 if ended.flags & libc::EV_ERROR == 0 => Ok(true),
        1 => match i32::try_from(ended.data) {
            Ok(libc::ESRCH) => Ok(true),
            Ok(code) => Err(std::io::Error::from_raw_os_error(code)),
            Err(error) => Err(std::io::Error::other(error)),
        },
        _ => Err(std::io::Error::last_os_error()),
    }
}

fn end(process: u32) -> Result<(), PadError> {
    let failed = |source| PadError::Stop { process, source };
    let pid =
        libc::pid_t::try_from(process).expect("invariant: macOS process numbers fit in pid_t");
    if program_of(pid) != Some(places::helper_program()) {
        return Ok(());
    }
    if unsafe { libc::kill(pid, libc::SIGKILL) } != 0 {
        let error = std::io::Error::last_os_error();
        return if error.raw_os_error() == Some(libc::ESRCH) {
            Ok(())
        } else {
            Err(failed(error))
        };
    }
    if wait_for_end(pid).map_err(failed)? {
        Ok(())
    } else {
        Err(PadError::Stuck { process })
    }
}

#[must_use]
pub fn open_to_agents(session: &ScreenSession, residents: &[Resident]) -> bool {
    match &session.scene {
        SessionScene::Active { account } => residents
            .iter()
            .rfind(|resident| resident.session == session.id)
            .is_some_and(|resident| resident.account == *account && *account != Account::new("0")),
        SessionScene::Locked { .. } | SessionScene::SignIn => false,
    }
}

impl Pad {
    pub(super) fn shared() -> Result<Self, PadError> {
        static PAD: Mutex<Option<Pad>> = Mutex::new(None);
        let mut pad = lock(&PAD);
        if let Some(pad) = pad.as_ref() {
            return Ok(pad.clone());
        }
        let opened = Self::open()?;
        *pad = Some(opened.clone());
        drop(pad);
        Ok(opened)
    }

    fn open() -> Result<Self, PadError> {
        prepare_runtime()?;
        let path = places::session_socket();
        clear(&path)?;
        let listener = UnixListener::bind(&path).map_err(|source| {
            PadError::Listen(SocketError::File {
                step: "listen",
                path: path.clone(),
                source,
            })
        })?;
        open_to_everyone(&path)?;
        let shared = Arc::<Shared>::default();
        let listening = Arc::clone(&shared);
        std::thread::Builder::new()
            .name("desktop-agents".to_owned())
            .spawn(move || listening.listen(&listener))
            .map_err(PadError::Thread)?;
        Ok(Self(shared))
    }

    pub(super) fn changed(&self) -> Arc<Notify> {
        Arc::clone(&self.0.changed)
    }

    pub(super) fn residents(&self) -> Vec<Resident> {
        lock(&self.0.lines)
            .iter()
            .map(|line| line.resident.clone())
            .collect()
    }
}

impl Launcher for Pad {
    type Error = PadError;

    fn launch(&mut self, role: HelperRole, session: &ScreenSession) -> Result<Launched, PadError> {
        if role == HelperRole::Agent && !open_to_agents(session, &self.residents()) {
            return Err(PadError::NoDesktopForAgents(session.id.clone()));
        }
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let (outcome, answer) = mpsc::channel();
        lock(&self.0.waiting).insert(number, outcome);
        let asked = lock(&self.0.lines)
            .iter()
            .rfind(|line| line.resident.session == session.id)
            .map(|line| say(&line.orders, &PadOrder::Start { number, role }));
        let answered = match asked {
            Some(Ok(())) => answer
                .recv_timeout(ANSWER)
                .map_err(|source| PadError::Late {
                    session: session.id.clone(),
                    source,
                })
                .and_then(|outcome| {
                    outcome.map_err(|reason| PadError::Refused {
                        session: session.id.clone(),
                        reason,
                    })
                }),
            Some(Err(source)) => Err(PadError::Ask {
                session: session.id.clone(),
                source,
            }),
            None => Err(PadError::NoResident(session.id.clone())),
        };
        lock(&self.0.waiting).remove(&number);
        answered.map(Launched::Process)
    }

    fn devices(
        &mut self,
        _role: HelperRole,
        _session: &ScreenSession,
        _helper: &Peer,
    ) -> Result<DeviceAccess, PadError> {
        Ok(DeviceAccess::Own)
    }

    fn stop(&mut self, helper: &Launched) -> Result<(), PadError> {
        match helper {
            Launched::Process(process) => end(*process),
            Launched::Session(session) => {
                unreachable!("invariant: macOS helpers are launched as processes, not as {session}")
            }
        }
    }
}
