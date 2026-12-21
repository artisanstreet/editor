use artisan_api::DeviceId;
use std::{ptr, sync::OnceLock};
use windows::{
    Win32::{
        Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, RECT, WAIT_FAILED, WPARAM},
        Graphics::Gdi::{
            CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, COLOR_BTNFACE, CreateFontW, DEFAULT_CHARSET,
            DEFAULT_PITCH, DeleteObject, FW_NORMAL, FW_SEMIBOLD, GetSysColorBrush, HFONT,
            OUT_DEFAULT_PRECIS,
        },
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            HiDpi::GetDpiForSystem,
            Input::KeyboardAndMouse::{SetFocus, VK_ESCAPE},
            WindowsAndMessaging::{
                AdjustWindowRectEx, BS_DEFPUSHBUTTON, CreateWindowExW, DefWindowProcW,
                DestroyWindow, DispatchMessageW, GWLP_USERDATA, GetSystemMetrics,
                GetWindowLongPtrW, HMENU, IDC_ARROW, IsDialogMessageW, LoadCursorW, MSG,
                MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, PM_REMOVE, PeekMessageW,
                QS_ALLINPUT, RegisterClassW, SM_CXSCREEN, SM_CYSCREEN, SW_SHOWNA, SW_SHOWNORMAL,
                SendMessageW, SetWindowLongPtrW, ShowWindow, TranslateMessage, WINDOW_EX_STYLE,
                WINDOW_STYLE, WM_CLOSE, WM_COMMAND, WM_KEYDOWN, WM_QUIT, WM_SETFONT, WNDCLASSW,
                WS_BORDER, WS_CAPTION, WS_CHILD, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
                WS_POPUP, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE,
            },
        },
    },
    core::{Error as OsError, PCWSTR, w},
};

const CLASS: PCWSTR = w!("ArtisanStreet.DesktopConsent");
const DECLINE: usize = 1;
const ALLOW: usize = 51;

#[derive(Debug, thiserror::Error)]
pub(super) enum Error {
    #[error("locate the application module")]
    Module(#[source] OsError),
    #[error("register the local desktop prompt")]
    Class(#[source] OsError),
    #[error("measure the desktop prompt")]
    Measure(#[source] OsError),
    #[error("create the desktop prompt")]
    Window(#[source] OsError),
    #[error("create the local control {id}")]
    Control {
        id: usize,
        #[source]
        source: OsError,
    },
    #[error("load the desktop prompt font")]
    Font(#[source] OsError),
    #[error("wait for a local response")]
    Wait(#[source] OsError),
}

pub(super) enum Decision {
    Waiting,
    Allow,
    Stop,
}

unsafe extern "system" fn procedure(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match message {
        WM_COMMAND | WM_CLOSE => {
            let command = if message == WM_COMMAND && w.0 == ALLOW && l.0 != 0 {
                2
            } else {
                1
            };
            unsafe { SetWindowLongPtrW(window, GWLP_USERDATA, command) };
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(window, message, w, l) },
    }
}

fn register() -> Result<HINSTANCE, Error> {
    static CLASS_REGISTERED: OnceLock<Result<(), OsError>> = OnceLock::new();
    let module = HINSTANCE(unsafe { GetModuleHandleW(None) }.map_err(Error::Module)?.0);
    CLASS_REGISTERED
        .get_or_init(|| {
            let class = WNDCLASSW {
                hInstance: module,
                lpfnWndProc: Some(procedure),
                hCursor: unsafe { LoadCursorW(None, IDC_ARROW) }?,
                hbrBackground: unsafe { GetSysColorBrush(COLOR_BTNFACE) },
                lpszClassName: CLASS,
                ..WNDCLASSW::default()
            };
            if unsafe { RegisterClassW(&raw const class) } == 0 {
                return Err(OsError::from_thread());
            }
            Ok(())
        })
        .clone()
        .map_err(Error::Class)?;
    Ok(module)
}

struct Font(HFONT);

impl Font {
    fn new(height: i32, weight: u32) -> Result<Self, Error> {
        let font = unsafe {
            CreateFontW(
                -height,
                0,
                0,
                0,
                i32::try_from(weight).expect("invariant: Win32 font weights fit an int"),
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                u32::from(DEFAULT_PITCH.0),
                w!("Segoe UI"),
            )
        };
        if font.is_invalid() {
            return Err(Error::Font(OsError::from_thread()));
        }
        Ok(Self(font))
    }
}

impl Drop for Font {
    fn drop(&mut self) {
        if !unsafe { DeleteObject(self.0.into()) }.as_bool() {
            let error = OsError::from_thread();
            tracing::warn!(%error, "delete the local prompt font");
        }
    }
}

#[derive(Clone, Copy)]
enum Control {
    Text,
    Title,
    Button(usize),
}

pub(super) struct Prompt {
    handle: HWND,
    normal: Font,
    heading: Font,
    dpi: i32,
}

impl Drop for Prompt {
    fn drop(&mut self) {
        if let Err(error) = unsafe { DestroyWindow(self.handle) } {
            tracing::warn!(%error, "close the desktop prompt");
        }
    }
}

fn scale(px: i32, dpi: i32) -> i32 {
    (px * dpi + 48) / 96
}

impl Prompt {
    pub(super) const fn window(&self) -> HWND {
        self.handle
    }

    fn create(sharing: bool) -> Result<Self, Error> {
        let module = register()?;
        let dpi = i32::try_from(unsafe { GetDpiForSystem() })
            .expect("invariant: the system DPI fits an int")
            .max(96);
        let normal = Font::new(scale(15, dpi), FW_NORMAL.0)?;
        let heading = Font::new(scale(21, dpi), FW_SEMIBOLD.0)?;
        let (w, h, style, extra) = if sharing {
            (
                342,
                52,
                WS_POPUP | WS_BORDER,
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            )
        } else {
            (468, 254, WS_CAPTION | WS_SYSMENU, WS_EX_TOPMOST)
        };
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: scale(w, dpi),
            bottom: scale(h, dpi),
        };
        unsafe { AdjustWindowRectEx(&raw mut rect, style, false, extra) }
            .map_err(Error::Measure)?;
        let width = rect.right - rect.left;
        let height = rect.bottom - rect.top;
        let right = unsafe { GetSystemMetrics(SM_CXSCREEN) } - width;
        let bottom = unsafe { GetSystemMetrics(SM_CYSCREEN) } - height;
        let (x, y) = if sharing {
            (right - scale(12, dpi), scale(12, dpi))
        } else {
            (right / 2, bottom / 2)
        };
        let handle = unsafe {
            CreateWindowExW(
                extra,
                CLASS,
                w!("Artisan Remote Desktop"),
                style,
                x.max(0),
                y.max(0),
                width,
                height,
                None,
                None,
                Some(module),
                None,
            )
        }
        .map_err(Error::Window)?;
        Ok(Self {
            handle,
            normal,
            heading,
            dpi,
        })
    }

    fn control(&self, kind: Control, caption: PCWSTR, bounds: [i32; 4]) -> Result<HWND, Error> {
        let (class, id, style, font) = match kind {
            Control::Text => (w!("STATIC"), 0, WINDOW_STYLE::default(), &self.normal),
            Control::Title => (w!("STATIC"), 0, WINDOW_STYLE::default(), &self.heading),
            Control::Button(DECLINE) => (
                w!("BUTTON"),
                DECLINE,
                WS_TABSTOP | WINDOW_STYLE(BS_DEFPUSHBUTTON.cast_unsigned()),
                &self.normal,
            ),
            Control::Button(id) => (w!("BUTTON"), id, WS_TABSTOP, &self.normal),
        };
        let [x, y, width, height] = bounds.map(|px| scale(px, self.dpi));
        let button = if id == 0 {
            None
        } else {
            Some(HMENU(ptr::without_provenance_mut(id)))
        };
        let window = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                class,
                caption,
                WS_CHILD | WS_VISIBLE | style,
                x,
                y,
                width,
                height,
                Some(self.handle),
                button,
                None,
                None,
            )
        }
        .map_err(|source| Error::Control { id, source })?;
        unsafe {
            SendMessageW(
                window,
                WM_SETFONT,
                Some(WPARAM(font.0.0.addr())),
                Some(LPARAM(1)),
            )
        };
        Ok(window)
    }

    pub(super) fn request(owner: &DeviceId) -> Result<Self, Error> {
        let prompt = Self::create(false)?;
        prompt.control(
            Control::Title,
            w!("Share this computer?"),
            [24, 22, 420, 34],
        )?;
        prompt.control(
            Control::Text,
            w!("This paired device can see your main display, control your keyboard and mouse, and transfer clipboard text."),
            [24, 64, 420, 64],
        )?;
        let device = match uuid::Uuid::parse_str(owner.as_str()) {
            Ok(id) => format!("Device {id}"),
            Err(error) => {
                tracing::debug!(%error, "paired device has no displayable identifier");
                "Paired Artisan device".to_owned()
            }
        };
        let label: Vec<u16> = device.encode_utf16().chain([0]).collect();
        prompt.control(Control::Text, PCWSTR(label.as_ptr()), [24, 135, 423, 44])?;
        let decline =
            prompt.control(Control::Button(DECLINE), w!("Decline"), [186, 196, 116, 36])?;
        prompt.control(
            Control::Button(ALLOW),
            w!("Share once"),
            [314, 196, 130, 36],
        )?;
        unsafe { ShowWindow(prompt.handle, SW_SHOWNORMAL) }.as_bool();
        if let Err(error) = unsafe { SetFocus(Some(decline)) } {
            tracing::debug!(%error, "set initial focus on Decline");
        }
        Ok(prompt)
    }

    pub(super) fn indicator() -> Result<Self, Error> {
        let prompt = Self::create(true)?;
        prompt.control(
            Control::Text,
            w!("Artisan is sharing this screen"),
            [12, 16, 203, 26],
        )?;
        prompt.control(
            Control::Button(DECLINE),
            w!("Stop sharing"),
            [216, 8, 118, 36],
        )?;
        unsafe { ShowWindow(prompt.handle, SW_SHOWNA) }.as_bool();
        Ok(prompt)
    }

    pub(super) fn messages(&self, wait: u32) -> Result<Decision, Error> {
        if unsafe { MsgWaitForMultipleObjectsEx(None, wait, QS_ALLINPUT, MWMO_INPUTAVAILABLE) }
            == WAIT_FAILED
        {
            return Err(Error::Wait(OsError::from_thread()));
        }
        let mut message = MSG::default();
        while unsafe { PeekMessageW(&raw mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
            if message.message == WM_QUIT
                || (message.message == WM_KEYDOWN && message.wParam.0 == usize::from(VK_ESCAPE.0))
            {
                return Ok(Decision::Stop);
            }
            if !unsafe { IsDialogMessageW(self.handle, &raw const message) }.as_bool() {
                unsafe { TranslateMessage(&raw const message) }.as_bool();
                unsafe { DispatchMessageW(&raw const message) };
            }
        }
        match unsafe { GetWindowLongPtrW(self.handle, GWLP_USERDATA) } {
            0 => Ok(Decision::Waiting),
            1 => Ok(Decision::Stop),
            2 => Ok(Decision::Allow),
            command => unreachable!("invariant: unknown desktop prompt command {command}"),
        }
    }
}
