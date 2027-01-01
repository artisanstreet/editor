use super::{
    Shared,
    cursor::Cursors,
    input::MARK,
    modes::ask_fresh_grants,
    permissions::Grants,
    scene::{self, Circumstances},
    screens::{at_point, displays},
};
use crate::shared::platform::{Observer, Pointer, Sight};
use artisan_api::desktop::shared::{
    CaptureFailure, Displays, EntryFailure, Obstacle, Permission, Prompt, Stage,
};
use desktop_service::ipc::ScreenSession;
use objc2_core_foundation::{CFMachPort, CFRetained, CFRunLoop, CFString, kCFRunLoopCommonModes};
use objc2_core_graphics::{
    CGEvent, CGEventField, CGEventMask, CGEventTapLocation, CGEventTapOptions, CGEventTapPlacement,
    CGEventTapProxy, CGEventType,
};
use objc2_io_kit::{
    IOPMAssertionCreateWithName, IOPMAssertionDeclareUserActivity, IOPMAssertionID,
    IOPMAssertionRelease, IOPMUserActiveType, kIOPMAssertionLevelOn,
};
use std::{
    ffi::c_void,
    ptr::NonNull,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::{sync::watch, time::Instant};

const POINTER: Duration = Duration::from_millis(8);
const SURVEY: Duration = Duration::from_millis(250);
const RECHECK: Duration = Duration::from_secs(3);
const AGENT_MARK: i64 = i64::from_be_bytes(*b"CUA_AGNT");
const REASON: &str = "Remote Desktops for Artisan Editor is showing this screen";

#[derive(Debug, thiserror::Error)]
enum WatchError {
    #[error("keep the display awake (code {code})")]
    Awake { code: i32 },
}

#[derive(Debug)]
struct Awake(IOPMAssertionID);

impl Awake {
    fn keep() -> Result<Self, WatchError> {
        let mut assertion = 0;
        let code = unsafe {
            IOPMAssertionCreateWithName(
                Some(&CFString::from_static_str("PreventUserIdleDisplaySleep")),
                kIOPMAssertionLevelOn,
                Some(&CFString::from_static_str(REASON)),
                &raw mut assertion,
            )
        };
        if code == 0 {
            Ok(Self(assertion))
        } else {
            Err(WatchError::Awake { code })
        }
    }
}

impl Drop for Awake {
    fn drop(&mut self) {
        let code = IOPMAssertionRelease(self.0);
        if code != 0 {
            tracing::warn!(code, "let the display sleep again");
        }
    }
}

fn wake() {
    let mut assertion = 0;
    let code = unsafe {
        IOPMAssertionDeclareUserActivity(
            Some(&CFString::from_static_str(REASON)),
            IOPMUserActiveType::Remote,
            &raw mut assertion,
        )
    };
    if code != 0 {
        tracing::warn!(code, "wake the display");
    }
}

unsafe extern "C-unwind" fn someone_acted(
    _proxy: CGEventTapProxy,
    _kind: CGEventType,
    event: NonNull<CGEvent>,
    touched: *mut c_void,
) -> *mut CGEvent {
    let mark = CGEvent::integer_value_field(
        Some(unsafe { event.as_ref() }),
        CGEventField::EventSourceUserData,
    );
    if ![MARK, AGENT_MARK].contains(&mark) {
        let touched: &AtomicBool = unsafe { &*touched.cast() };
        touched.store(true, Ordering::Relaxed);
    }
    event.as_ptr()
}

fn interest() -> CGEventMask {
    [
        CGEventType::LeftMouseDown,
        CGEventType::RightMouseDown,
        CGEventType::OtherMouseDown,
        CGEventType::MouseMoved,
        CGEventType::LeftMouseDragged,
        CGEventType::RightMouseDragged,
        CGEventType::KeyDown,
        CGEventType::FlagsChanged,
        CGEventType::ScrollWheel,
    ]
    .iter()
    .fold(0, |mask, kind| mask | (1 << kind.0))
}

struct Tap {
    port: CFRetained<CFMachPort>,
    thread: CFRetained<CFRunLoop>,
}

#[expect(
    clippy::non_send_fields_in_send_ty,
    reason = "the tap is only enabled, disabled and invalidated from other threads, which Core Foundation allows"
)]
unsafe impl Send for Tap {}

impl Tap {
    fn listen(touched: &Arc<AtomicBool>) -> Option<Self> {
        let (reply, opened) = std::sync::mpsc::sync_channel(1);
        let touched = Arc::clone(touched);
        let listening = std::thread::Builder::new()
            .name("desktop-touch".to_owned())
            .spawn(move || {
                let port = unsafe {
                    CGEvent::tap_create(
                        CGEventTapLocation::SessionEventTap,
                        CGEventTapPlacement::HeadInsertEventTap,
                        CGEventTapOptions::ListenOnly,
                        interest(),
                        Some(someone_acted),
                        Arc::as_ptr(&touched).cast_mut().cast(),
                    )
                };
                let tap = port.and_then(|port| {
                    let source = CFMachPort::new_run_loop_source(None, Some(&port), 0)?;
                    let thread = CFRunLoop::current()?;
                    thread.add_source(Some(&source), unsafe { kCFRunLoopCommonModes });
                    Some(Self { port, thread })
                });
                let listening = tap.is_some();
                if reply.send(tap).is_ok() && listening {
                    CFRunLoop::run();
                }
            });
        if let Err(error) = listening {
            tracing::warn!(%error, "watch for someone at the computer");
            return None;
        }
        opened.recv().unwrap_or_else(|error| {
            tracing::warn!(%error, "watch for someone at the computer");
            None
        })
    }

    fn keep_listening(&self) {
        if !CGEvent::tap_is_enabled(&self.port) {
            CGEvent::tap_enable(&self.port, true);
        }
    }
}

impl Drop for Tap {
    fn drop(&mut self) {
        CGEvent::tap_enable(&self.port, false);
        self.port.invalidate();
        self.thread.stop();
    }
}

#[derive(Clone, PartialEq)]
struct Seen {
    stage: Stage,
    displays: Option<Displays>,
    pointer: Pointer,
}

pub struct MacObserver {
    shared: Arc<Shared>,
    session: watch::Receiver<ScreenSession>,
    touched: Arc<AtomicBool>,
    tap: Option<Tap>,
    cursors: Cursors,
    prompt: Option<Prompt>,
    grants: Grants,
    surveyed: Option<Instant>,
    rechecked: Instant,
    last: Option<Seen>,
    _awake: Awake,
}

impl std::fmt::Debug for MacObserver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MacObserver").finish_non_exhaustive()
    }
}

impl MacObserver {
    pub(super) fn open(
        shared: Arc<Shared>,
        session: watch::Receiver<ScreenSession>,
    ) -> Result<Self, EntryFailure> {
        wake();
        let awake = Awake::keep().map_err(|error| {
            tracing::warn!(error = %diagnostics::chain(&error), "observe the desktop");
            EntryFailure::HelperFailed
        })?;
        let touched = Arc::new(AtomicBool::new(false));
        let tap = Tap::listen(&touched);
        Ok(Self {
            shared,
            session,
            touched,
            tap,
            cursors: Cursors::default(),
            prompt: None,
            grants: Grants::now(),
            surveyed: None,
            rechecked: Instant::now(),
            last: None,
            _awake: awake,
        })
    }

    async fn survey(&mut self) -> Result<(), CaptureFailure> {
        if self.surveyed.is_some_and(|at| at.elapsed() < SURVEY) {
            return Ok(());
        }
        self.surveyed = Some(Instant::now());
        let screens = self.shared.screens.refresh();
        self.grants = Grants::now();
        self.prompt = scene::prompt();
        match &self.tap {
            Some(tap) => tap.keep_listening(),
            None => self.tap = Tap::listen(&self.touched),
        }
        if self.rechecked.elapsed() < RECHECK {
            return Ok(());
        }
        self.rechecked = Instant::now();
        if screens.iter().any(|screen| screen.asleep) {
            wake();
        }
        if !self.grants.complete()
            && let Some(fresh) = ask_fresh_grants().await
            && fresh != self.grants
        {
            tracing::info!("a macOS permission changed, so the desktop helper starts again");
            return Err(CaptureFailure::Blocked(Obstacle::Permission(
                Permission::ScreenRecording,
            )));
        }
        Ok(())
    }

    fn look(&mut self) -> Seen {
        let screens = self.shared.screens.all();
        let stage = scene::stage(Circumstances {
            session: &self.session.borrow_and_update().scene,
            prompt: self.prompt,
            grants: self.grants,
            screens: &screens,
            input_ignored: self.shared.ignored.load(Ordering::Relaxed),
        });
        let point = CGEvent::location(CGEvent::new(None).as_deref());
        let at = at_point(&screens, point).filter(|_| visible());
        let pointer = at
            .and_then(|at| {
                let percent = screens
                    .iter()
                    .find(|screen| screen.display.id == at.display)?
                    .display
                    .scale
                    .percent();
                let shape = self.cursors.shape(percent)?;
                Some(Pointer::Shown { at, shape })
            })
            .unwrap_or_default();
        Seen {
            stage,
            displays: displays(&screens),
            pointer,
        }
    }
}

#[expect(
    deprecated,
    reason = "macOS offers no other way to learn that an app hid the cursor"
)]
fn visible() -> bool {
    objc2_core_graphics::CGCursorIsVisible()
}

impl Observer for MacObserver {
    async fn next(&mut self) -> Result<Sight, CaptureFailure> {
        loop {
            self.survey().await?;
            let seen = self.look();
            let touched = self.touched.swap(false, Ordering::Relaxed);
            if touched || self.last.as_ref() != Some(&seen) {
                self.last = Some(seen.clone());
                return Ok(Sight {
                    stage: seen.stage,
                    displays: seen.displays,
                    pointer: seen.pointer,
                    touched,
                });
            }
            tokio::time::sleep(POINTER).await;
        }
    }
}
