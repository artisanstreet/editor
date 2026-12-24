use super::{
    cursor::Cursor,
    desktop::{self, DesktopError, Follower},
    displays,
    presence::Presence,
};
use crate::shared::platform::{Observer, Pointer, Sight};
use artisan_api::desktop::shared::{
    CaptureFailure, Control, Displays, Obstacle, Prompt, Scene, Stage,
};
use desktop_service::ipc::{ScreenSession, SessionScene};
use std::time::{Duration, Instant};
use tokio::sync::{
    mpsc::{self, error::TrySendError},
    watch,
};
use windows::Win32::System::{
    Power::{ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, SetThreadExecutionState},
    RemoteDesktop::{WTS_PROCESS_INFOW, WTSEnumerateProcessesW, WTSFreeMemory},
    Threading::GetCurrentProcessId,
};

const LOOK: Duration = Duration::from_millis(16);
const LIST_AGAIN: Duration = Duration::from_millis(500);
const DEFAULT_DESKTOP: &str = "Default";
const APPROVAL: &str = "consent.exe";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shown {
    Desktop,
    Approval,
    Secure,
}

const fn scene(session: &SessionScene, shown: Shown) -> Scene {
    match (session, shown) {
        (SessionScene::SignIn, _) => Scene::SignIn,
        (SessionScene::Locked { .. }, _) => Scene::Locked,
        (SessionScene::Active { .. }, Shown::Desktop) => Scene::Desktop,
        (SessionScene::Active { .. }, Shown::Approval) => Scene::Protected(Prompt::Administrator),
        (SessionScene::Active { .. }, Shown::Secure) => Scene::Protected(Prompt::Credentials),
    }
}

fn own_session() -> u32 {
    let mut session = 0;
    unsafe {
        windows::Win32::System::RemoteDesktop::ProcessIdToSessionId(
            GetCurrentProcessId(),
            &raw mut session,
        )
    }
    .expect("invariant: this process has a session");
    session
}

fn asks_for_approval(session: u32) -> bool {
    let mut listed: *mut WTS_PROCESS_INFOW = std::ptr::null_mut();
    let mut count = 0;
    if let Err(error) =
        unsafe { WTSEnumerateProcessesW(None, 0, 1, &raw mut listed, &raw mut count) }
    {
        tracing::debug!(%error, "look for an administrator prompt");
        return false;
    }
    let found = unsafe { std::slice::from_raw_parts(listed, count as usize) }
        .iter()
        .filter(|process| process.SessionId == session && !process.pProcessName.is_null())
        .any(|process| {
            String::from_utf16_lossy(unsafe { process.pProcessName.as_wide() })
                .eq_ignore_ascii_case(APPROVAL)
        });
    unsafe { WTSFreeMemory(listed.cast()) };
    found
}

struct Eye {
    follower: Follower,
    cursor: Cursor,
    displays: Option<Displays>,
    listed: Option<Instant>,
    shown: Shown,
    own_session: u32,
    session: watch::Receiver<ScreenSession>,
    presence: Presence,
}

#[derive(Clone, PartialEq, Eq)]
struct View {
    stage: Stage,
    displays: Option<Displays>,
    pointer: Pointer,
}

impl Eye {
    fn list(&mut self) {
        match displays::read().and_then(|screens| displays::list(&screens)) {
            Ok(displays) => self.displays = displays,
            Err(error) => {
                tracing::debug!(error = %diagnostics::chain(&error), "find the displays");
            }
        }
        self.listed = Some(Instant::now());
        if self.follower.name() != DEFAULT_DESKTOP {
            self.shown = if asks_for_approval(self.own_session) {
                Shown::Approval
            } else {
                Shown::Secure
            };
        }
    }

    fn follow(&mut self) -> Result<(), DesktopError> {
        let moved = self.follower.follow()?;
        if moved {
            self.presence.move_to_input_desktop();
            self.shown = Shown::Desktop;
        }
        if moved
            || self
                .listed
                .is_none_or(|listed| listed.elapsed() > LIST_AGAIN)
        {
            self.list();
        }
        Ok(())
    }

    fn look(&mut self) -> View {
        let blocked = self.follow().err();
        let session = self.session.borrow().scene.clone();
        if let Some(error) = blocked {
            let shown = match desktop::input_name() {
                Ok(name) if name == DEFAULT_DESKTOP => Shown::Desktop,
                Ok(_) | Err(_) => Shown::Secure,
            };
            tracing::debug!(error = %diagnostics::chain(&error), "follow the desktop");
            return View {
                stage: Stage::Hidden {
                    scene: scene(&session, shown),
                    obstacle: Obstacle::SystemForbids,
                },
                displays: self.displays.clone(),
                pointer: Pointer::Hidden,
            };
        }
        let Some(displays) = &self.displays else {
            return View {
                stage: Stage::NoDisplay,
                displays: None,
                pointer: Pointer::Hidden,
            };
        };
        let pointer = match self.cursor.read(displays) {
            Ok(pointer) => pointer,
            Err(error) => {
                tracing::debug!(error = %diagnostics::chain(&error), "read the pointer");
                Pointer::Hidden
            }
        };
        View {
            stage: Stage::Showing {
                scene: scene(&session, self.shown),
                control: Control::Possible,
            },
            displays: Some(displays.clone()),
            pointer,
        }
    }
}

fn watch(mut eye: Eye, sights: &mpsc::Sender<Sight>) {
    desktop::measure_in_pixels();
    unsafe {
        SetThreadExecutionState(ES_CONTINUOUS | ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED);
    }
    let mut told: Option<View> = None;
    let mut touched = false;
    loop {
        let view = eye.look();
        touched |= eye.presence.touched();
        if touched || told.as_ref() != Some(&view) {
            match sights.try_send(Sight {
                stage: view.stage,
                displays: view.displays.clone(),
                pointer: view.pointer.clone(),
                touched,
            }) {
                Ok(()) => {
                    told = Some(view);
                    touched = false;
                }
                Err(TrySendError::Full(_)) => {}
                Err(TrySendError::Closed(_)) => return,
            }
        } else if sights.is_closed() {
            return;
        }
        std::thread::sleep(LOOK);
    }
}

#[derive(Debug)]
pub struct DesktopObserver(mpsc::Receiver<Sight>);

impl DesktopObserver {
    pub(super) fn open(session: watch::Receiver<ScreenSession>) -> Result<Self, std::io::Error> {
        let (sender, sights) = mpsc::channel(2);
        std::thread::Builder::new()
            .name("desktop-observer".to_owned())
            .spawn(move || {
                let eye = Eye {
                    follower: Follower::default(),
                    cursor: Cursor::default(),
                    displays: None,
                    listed: None,
                    shown: Shown::Desktop,
                    own_session: own_session(),
                    session,
                    presence: Presence::default(),
                };
                watch(eye, &sender);
            })?;
        Ok(Self(sights))
    }
}

impl Observer for DesktopObserver {
    async fn next(&mut self) -> Result<Sight, CaptureFailure> {
        self.0.recv().await.ok_or(CaptureFailure::Failed)
    }
}
