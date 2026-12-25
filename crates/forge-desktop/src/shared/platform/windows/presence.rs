use super::desktop::{self, Follower};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::JoinHandle,
};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, WPARAM},
        System::Threading::GetCurrentThreadId,
        UI::{
            Input::{
                GetRawInputData, HRAWINPUT, RAWINPUT, RAWINPUTDEVICE, RAWINPUTHEADER, RID_INPUT,
                RIDEV_INPUTSINK, RIM_TYPEHID, RIM_TYPEKEYBOARD, RIM_TYPEMOUSE,
                RegisterRawInputDevices,
            },
            WindowsAndMessaging::{
                CreateWindowExW, DestroyWindow, DispatchMessageW, GetMessageW, HWND_MESSAGE, MSG,
                PostThreadMessageW, WINDOW_EX_STYLE, WINDOW_STYLE, WM_INPUT, WM_QUIT,
            },
        },
    },
    core::{Error as OsError, w},
};

pub(super) const OURS: u32 = 0x4152_5449;
const AGENT: u32 = 0x4355_4141;
pub(super) const SENT: [u32; 2] = [OURS, AGENT];
const FROM_TOUCH: u32 = 0xff51_5700;
const FROM_TOUCH_MASK: u32 = 0xffff_ff00;
const GENERIC: u16 = 0x01;
const MOUSE: u16 = 0x02;
const KEYBOARD: u16 = 0x06;
const DIGITIZER: u16 = 0x0d;
const PEN: u16 = 0x02;
const TOUCH_SCREEN: u16 = 0x04;

#[derive(Debug, thiserror::Error)]
enum ListenError {
    #[error("open a place for input messages")]
    Window(#[source] OsError),
    #[error("listen to the mouse, keyboard, touch screen and pen")]
    Register(#[source] OsError),
}

fn by_a_person(kind: u32, extra: u32) -> bool {
    kind == RIM_TYPEHID.0 || (!SENT.contains(&extra) && extra & FROM_TOUCH_MASK != FROM_TOUCH)
}

struct Window(HWND);

impl Drop for Window {
    fn drop(&mut self) {
        if let Err(error) = unsafe { DestroyWindow(self.0) } {
            tracing::debug!(%error, "close the place for input messages");
        }
    }
}

fn open() -> Result<Window, ListenError> {
    let window = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            w!("STATIC"),
            None,
            WINDOW_STYLE::default(),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            None,
            None,
        )
    }
    .map(Window)
    .map_err(ListenError::Window)?;
    let devices = [
        (GENERIC, MOUSE),
        (GENERIC, KEYBOARD),
        (DIGITIZER, PEN),
        (DIGITIZER, TOUCH_SCREEN),
    ]
    .map(|(page, usage)| RAWINPUTDEVICE {
        usUsagePage: page,
        usUsage: usage,
        dwFlags: RIDEV_INPUTSINK,
        hwndTarget: window.0,
    });
    let size = u32::try_from(size_of::<RAWINPUTDEVICE>())
        .expect("invariant: an input device description fits in u32");
    unsafe { RegisterRawInputDevices(&devices, size) }.map_err(ListenError::Register)?;
    Ok(window)
}

fn from_a_person(input: LPARAM) -> bool {
    let handle = HRAWINPUT(std::ptr::with_exposed_provenance_mut(
        input.0.cast_unsigned(),
    ));
    let header =
        u32::try_from(size_of::<RAWINPUTHEADER>()).expect("invariant: an input header fits in u32");
    let mut length = 0;
    unsafe { GetRawInputData(handle, RID_INPUT, None, &raw mut length, header) };
    let words = (length as usize)
        .max(size_of::<RAWINPUT>())
        .div_ceil(size_of::<u64>());
    let mut buffer = vec![0_u64; words];
    let read = unsafe {
        GetRawInputData(
            handle,
            RID_INPUT,
            Some(buffer.as_mut_ptr().cast()),
            &raw mut length,
            header,
        )
    };
    if read == u32::MAX || read == 0 {
        return false;
    }
    let input = unsafe { &*buffer.as_ptr().cast::<RAWINPUT>() };
    let kind = input.header.dwType;
    let extra = if kind == RIM_TYPEMOUSE.0 {
        unsafe { input.data.mouse.ulExtraInformation }
    } else if kind == RIM_TYPEKEYBOARD.0 {
        unsafe { input.data.keyboard.ExtraInformation }
    } else {
        0
    };
    by_a_person(kind, extra)
}

fn listen(touched: &AtomicBool, started: &mpsc::Sender<u32>) {
    desktop::measure_in_pixels();
    let mut follower = Follower::default();
    if let Err(error) = follower.follow() {
        tracing::debug!(error = %diagnostics::chain(&error), "listen on the desktop");
    }
    let window = open();
    if started.send(unsafe { GetCurrentThreadId() }).is_err() {
        return;
    }
    let _window = match window {
        Ok(window) => window,
        Err(error) => {
            tracing::warn!(error = %diagnostics::chain(&error), "notice the person at the computer");
            return;
        }
    };
    let mut message = MSG::default();
    while unsafe { GetMessageW(&raw mut message, None, 0, 0) }.0 > 0 {
        if message.message == WM_INPUT && from_a_person(message.lParam) {
            touched.store(true, Ordering::Relaxed);
        }
        unsafe { DispatchMessageW(&raw const message) };
    }
}

struct Ear {
    thread: u32,
    handle: JoinHandle<()>,
}

impl Ear {
    fn close(self) {
        if !self.handle.is_finished()
            && let Err(error) =
                unsafe { PostThreadMessageW(self.thread, WM_QUIT, WPARAM(0), LPARAM(0)) }
        {
            tracing::debug!(%error, "stop listening on a desktop");
            return;
        }
        self.handle
            .join()
            .expect("invariant: listening to input does not panic");
    }
}

#[derive(Default)]
pub(super) struct Presence {
    touched: Arc<AtomicBool>,
    ear: Option<Ear>,
}

impl Presence {
    pub(super) fn move_to_input_desktop(&mut self) {
        if let Some(ear) = self.ear.take() {
            ear.close();
        }
        let touched = Arc::clone(&self.touched);
        let (sender, started) = mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("desktop-presence".to_owned())
            .spawn(move || listen(&touched, &sender));
        self.ear = match spawned {
            Ok(handle) => Some(Ear {
                thread: started
                    .recv()
                    .expect("invariant: a listening thread names itself"),
                handle,
            }),
            Err(error) => {
                tracing::warn!(%error, "start noticing the person at the computer");
                None
            }
        };
    }

    pub(super) fn touched(&self) -> bool {
        self.touched.swap(false, Ordering::Relaxed)
    }
}

impl Drop for Presence {
    fn drop(&mut self) {
        if let Some(ear) = self.ear.take() {
            ear.close();
        }
    }
}

#[cfg(test)]
#[path = "../../../../tests/shared/platform/windows/presence.rs"]
mod tests;
