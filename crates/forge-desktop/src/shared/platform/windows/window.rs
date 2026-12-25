use super::presence::SENT;
use std::sync::OnceLock;
use windows::{
    Win32::{
        Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, RECT, WAIT_FAILED, WPARAM},
        Graphics::Gdi::{
            CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, COLOR_WINDOW, CreateFontW, DEFAULT_CHARSET,
            DEFAULT_PITCH, DeleteObject, FW_NORMAL, FW_SEMIBOLD, GetSysColorBrush, HDC, HFONT,
            OUT_DEFAULT_PRECIS,
        },
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            HiDpi::{AdjustWindowRectExForDpi, GetDpiForSystem},
            Input::KeyboardAndMouse::{SetFocus, VK_ESCAPE},
            Input::{
                GetCurrentInputMessageSource, IMDT_PEN, IMDT_TOUCH, IMO_INJECTED,
                INPUT_MESSAGE_SOURCE,
            },
            WindowsAndMessaging::{
                BS_DEFPUSHBUTTON, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
                GWLP_USERDATA, GetMessageExtraInfo, GetWindowLongPtrW, HMENU, IDC_ARROW,
                IsDialogMessageW, LoadCursorW, MSG, MWMO_INPUTAVAILABLE,
                MsgWaitForMultipleObjectsEx, PM_REMOVE, PeekMessageW, QS_ALLINPUT, RegisterClassW,
                SHOW_WINDOW_CMD, SPI_GETWORKAREA, SW_SHOWNA, SW_SHOWNORMAL,
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SendMessageW, SetForegroundWindow,
                SetWindowLongPtrW, ShowWindow, SystemParametersInfoW, TranslateMessage,
                WINDOW_EX_STYLE, WINDOW_STYLE, WM_CLOSE, WM_COMMAND, WM_CTLCOLORSTATIC, WM_KEYDOWN,
                WM_KEYFIRST, WM_KEYLAST, WM_MOUSEFIRST, WM_MOUSELAST, WM_POINTERDOWN, WM_POINTERUP,
                WM_SETFONT, WNDCLASSW, WS_BORDER, WS_CAPTION, WS_CHILD, WS_EX_NOACTIVATE,
                WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE,
            },
        },
    },
    core::{Error as OsError, PCWSTR, w},
};

const CLASS: PCWSTR = w!("ArtisanStreet.SharedDesktop");
const NO: usize = 1;
const YES: usize = 51;
const PUMP: u32 = 30;
const END_ELLIPSIS: u32 = 0x4000;
const DESIGN_DPI: i32 = 96;

#[derive(Debug, thiserror::Error)]
pub(super) enum WindowError {
    #[error("find this program")]
    Module(#[source] OsError),
    #[error("register the sharing window")]
    Class(#[source] OsError),
    #[error("measure the sharing window")]
    Measure(#[source] OsError),
    #[error("open the sharing window")]
    Open(#[source] OsError),
    #[error("load the font of the sharing window")]
    Font(#[source] OsError),
    #[error("wait for the person at the computer")]
    Wait(#[source] OsError),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Answer {
    Waiting,
    No,
    Yes,
}

unsafe extern "system" fn procedure(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match message {
        WM_COMMAND | WM_CLOSE => {
            let answer = if message == WM_COMMAND && w.0 == YES && l.0 != 0 {
                2
            } else {
                1
            };
            unsafe { SetWindowLongPtrW(window, GWLP_USERDATA, answer) };
            LRESULT(0)
        }
        WM_CTLCOLORSTATIC => {
            let brush = unsafe { GetSysColorBrush(COLOR_WINDOW) };
            let context = HDC(std::ptr::with_exposed_provenance_mut(w.0));
            unsafe {
                windows::Win32::Graphics::Gdi::SetBkMode(
                    context,
                    windows::Win32::Graphics::Gdi::TRANSPARENT,
                );
            }
            LRESULT(brush.0.expose_provenance().cast_signed())
        }
        _ => unsafe { DefWindowProcW(window, message, w, l) },
    }
}

fn register() -> Result<HINSTANCE, WindowError> {
    static REGISTERED: OnceLock<Result<(), OsError>> = OnceLock::new();
    let module = HINSTANCE(
        unsafe { GetModuleHandleW(None) }
            .map_err(WindowError::Module)?
            .0,
    );
    REGISTERED
        .get_or_init(|| {
            let class = WNDCLASSW {
                hInstance: module,
                lpfnWndProc: Some(procedure),
                hCursor: unsafe { LoadCursorW(None, IDC_ARROW) }?,
                hbrBackground: unsafe { GetSysColorBrush(COLOR_WINDOW) },
                lpszClassName: CLASS,
                ..WNDCLASSW::default()
            };
            if unsafe { RegisterClassW(&raw const class) } == 0 {
                return Err(OsError::from_thread());
            }
            Ok(())
        })
        .clone()
        .map_err(WindowError::Class)?;
    Ok(module)
}

struct Font(HFONT);

impl Font {
    fn new(height: i32, weight: u32) -> Result<Self, WindowError> {
        let font = unsafe {
            CreateFontW(
                -height,
                0,
                0,
                0,
                weight.cast_signed(),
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
            return Err(WindowError::Font(OsError::from_thread()));
        }
        Ok(Self(font))
    }
}

impl Drop for Font {
    fn drop(&mut self) {
        if !unsafe { DeleteObject(self.0.into()) }.as_bool() {
            tracing::warn!("free the font of the sharing window");
        }
    }
}

struct Handle(HWND);

impl Drop for Handle {
    fn drop(&mut self) {
        if let Err(error) = unsafe { DestroyWindow(self.0) } {
            tracing::warn!(%error, "close the sharing window");
        }
    }
}

#[derive(Clone, Copy)]
enum Part {
    Text,
    Title,
    Button(usize),
}

pub(super) struct Window {
    handle: Handle,
    normal: Font,
    heading: Font,
    dpi: i32,
}

const fn scaled(length: i32, dpi: i32) -> i32 {
    (length * dpi + DESIGN_DPI / 2) / DESIGN_DPI
}

fn work_area() -> Result<RECT, WindowError> {
    let mut area = RECT::default();
    unsafe {
        SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some((&raw mut area).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    }
    .map_err(WindowError::Measure)?;
    Ok(area)
}

#[derive(Clone, Copy)]
struct Look {
    size: (i32, i32),
    style: WINDOW_STYLE,
    extra: WINDOW_EX_STYLE,
    corner: bool,
}

impl Window {
    fn open(look: Look) -> Result<Self, WindowError> {
        let module = register()?;
        let system = unsafe { GetDpiForSystem() };
        let dpi = system.cast_signed().max(DESIGN_DPI);
        let normal = Font::new(scaled(15, dpi), FW_NORMAL.0)?;
        let heading = Font::new(scaled(20, dpi), FW_SEMIBOLD.0)?;
        let mut frame = RECT {
            left: 0,
            top: 0,
            right: scaled(look.size.0, dpi),
            bottom: scaled(look.size.1, dpi),
        };
        unsafe { AdjustWindowRectExForDpi(&raw mut frame, look.style, false, look.extra, system) }
            .map_err(WindowError::Measure)?;
        let (width, height) = (frame.right - frame.left, frame.bottom - frame.top);
        let area = work_area()?;
        let (x, y) = if look.corner {
            let margin = scaled(12, dpi);
            (area.right - width - margin, area.bottom - height - margin)
        } else {
            (
                i32::midpoint(area.left, area.right) - width / 2,
                i32::midpoint(area.top, area.bottom) - height / 2,
            )
        };
        let handle = unsafe {
            CreateWindowExW(
                look.extra,
                CLASS,
                w!("Artisan Remote Desktop"),
                look.style,
                x.max(area.left),
                y.max(area.top),
                width,
                height,
                None,
                None,
                Some(module),
                None,
            )
        }
        .map(Handle)
        .map_err(WindowError::Open)?;
        Ok(Self {
            handle,
            normal,
            heading,
            dpi,
        })
    }

    fn part(&self, part: Part, caption: &str, bounds: [i32; 4]) -> Result<HWND, WindowError> {
        let fitted = WINDOW_STYLE(END_ELLIPSIS);
        let (class, id, style, font) = match part {
            Part::Text => (w!("STATIC"), 0, WINDOW_STYLE::default(), &self.normal),
            Part::Title => (w!("STATIC"), 0, fitted, &self.heading),
            Part::Button(NO) => (
                w!("BUTTON"),
                NO,
                WS_TABSTOP | WINDOW_STYLE(BS_DEFPUSHBUTTON.cast_unsigned()),
                &self.normal,
            ),
            Part::Button(id) => (w!("BUTTON"), id, WS_TABSTOP, &self.normal),
        };
        let [x, y, width, height] = bounds.map(|length| scaled(length, self.dpi));
        let caption: Vec<u16> = caption.encode_utf16().chain([0]).collect();
        let window = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                class,
                PCWSTR(caption.as_ptr()),
                WS_CHILD | WS_VISIBLE | style,
                x,
                y,
                width,
                height,
                Some(self.handle.0),
                (id != 0).then(|| HMENU(std::ptr::without_provenance_mut(id))),
                None,
                None,
            )
        }
        .map_err(WindowError::Open)?;
        unsafe {
            SendMessageW(
                window,
                WM_SETFONT,
                Some(WPARAM(font.0.0.expose_provenance())),
                Some(LPARAM(1)),
            )
        };
        Ok(window)
    }

    fn show(&self, how: SHOW_WINDOW_CMD) {
        if unsafe { ShowWindow(self.handle.0, how) }.as_bool() {
            tracing::debug!("the sharing window was already visible");
        }
    }

    pub(super) fn question(name: &str) -> Result<Self, WindowError> {
        let window = Self::open(Look {
            size: (440, 178),
            style: WS_POPUP | WS_CAPTION | WS_SYSMENU,
            extra: WS_EX_TOPMOST,
            corner: false,
        })?;
        window.part(Part::Title, "Share this computer?", [24, 20, 392, 30])?;
        window.part(
            Part::Text,
            &format!("{name} wants to see this screen and use its mouse, keyboard and clipboard."),
            [24, 58, 392, 48],
        )?;
        let no = window.part(Part::Button(NO), "Decline", [196, 122, 104, 34])?;
        window.part(Part::Button(YES), "Allow", [312, 122, 104, 34])?;
        window.show(SW_SHOWNORMAL);
        if !unsafe { SetForegroundWindow(window.handle.0) }.as_bool() {
            tracing::debug!("another program keeps the keyboard");
        }
        if let Err(error) = unsafe { SetFocus(Some(no)) } {
            tracing::debug!(%error, "choose Decline at first");
        }
        Ok(window)
    }

    pub(super) fn sign() -> Result<Self, WindowError> {
        let window = Self::open(Look {
            size: (328, 48),
            style: WS_POPUP | WS_BORDER,
            extra: WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            corner: true,
        })?;
        window.part(
            Part::Text,
            "Artisan is sharing this screen",
            [14, 14, 204, 22],
        )?;
        window.part(Part::Button(NO), "Stop", [232, 8, 84, 32])?;
        window.show(SW_SHOWNA);
        Ok(window)
    }

    pub(super) fn answer(&self) -> Answer {
        match unsafe { GetWindowLongPtrW(self.handle.0, GWLP_USERDATA) } {
            0 => Answer::Waiting,
            1 => Answer::No,
            2 => Answer::Yes,
            answer => unreachable!("invariant: the sharing window has no answer {answer}"),
        }
    }
}

fn sent_by_us(message: u32) -> bool {
    let input = (WM_KEYFIRST..=WM_KEYLAST).contains(&message)
        || (WM_MOUSEFIRST..=WM_MOUSELAST).contains(&message)
        || (WM_POINTERDOWN..=WM_POINTERUP).contains(&message);
    if !input {
        return false;
    }
    let mut source = INPUT_MESSAGE_SOURCE::default();
    let drawn = unsafe { GetCurrentInputMessageSource(&raw mut source) }.is_ok()
        && source.originId == IMO_INJECTED
        && [IMDT_TOUCH, IMDT_PEN].contains(&source.deviceType);
    let carried = unsafe { GetMessageExtraInfo() }.0.cast_unsigned();
    drawn || SENT.iter().any(|mark| carried == *mark as usize)
}

pub(super) fn pump(windows: &[&Window]) -> Result<(), WindowError> {
    if unsafe { MsgWaitForMultipleObjectsEx(None, PUMP, QS_ALLINPUT, MWMO_INPUTAVAILABLE) }
        == WAIT_FAILED
    {
        return Err(WindowError::Wait(OsError::from_thread()));
    }
    let mut message = MSG::default();
    while unsafe { PeekMessageW(&raw mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
        if sent_by_us(message.message) {
            continue;
        }
        let escaped = message.message == WM_KEYDOWN && message.wParam.0 == usize::from(VK_ESCAPE.0);
        let handled = windows.iter().any(|window| {
            let mine = unsafe { IsDialogMessageW(window.handle.0, &raw const message) }.as_bool();
            if mine && escaped {
                unsafe { SetWindowLongPtrW(window.handle.0, GWLP_USERDATA, 1) };
            }
            mine
        });
        if !handled {
            unsafe { TranslateMessage(&raw const message) }.as_bool();
            unsafe { DispatchMessageW(&raw const message) };
        }
    }
    Ok(())
}
