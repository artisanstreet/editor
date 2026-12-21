use crate::frame::{CaptureError, Size, Surface};
use std::{
    ptr::{self, NonNull},
    slice,
};
use windows::{
    Win32::{
        Foundation::{ERROR_INVALID_CURSOR_HANDLE, ERROR_INVALID_ICON_HANDLE},
        Graphics::Gdi::{
            BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT, CreateCompatibleDC,
            CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, GdiFlush, GetDC, HBITMAP,
            HDC, HGDIOBJ, ReleaseDC, SRCCOPY, SelectObject,
        },
        UI::WindowsAndMessaging::{
            CURSOR_SHOWING, CURSORINFO, DI_NORMAL, DrawIconEx, GetCursorInfo, GetIconInfo,
            GetSystemMetrics, HCURSOR, HICON, ICONINFO, IDC_ARROW, LoadCursorW, SM_CXSCREEN,
            SM_CYSCREEN,
        },
    },
    core::Error as OsError,
};

#[derive(Debug, thiserror::Error)]
pub(super) enum Error {
    #[error("invalid primary display dimensions {width} × {height}")]
    Size { width: i32, height: i32 },
    #[error("prepare the captured pixels")]
    Frame(#[from] CaptureError),
    #[error("open the primary display")]
    Display(#[source] OsError),
    #[error("create the capture context")]
    Context(#[source] OsError),
    #[error("allocate the capture bitmap")]
    Bitmap(#[source] OsError),
    #[error("select the capture bitmap")]
    Select(#[source] OsError),
    #[error("copy display pixels")]
    Copy(#[source] OsError),
    #[error("read the mouse cursor")]
    Cursor(#[source] OsError),
    #[error("load the system pointer")]
    Arrow(#[source] OsError),
    #[error("get the cursor hotspot")]
    Icon(#[source] OsError),
    #[error("draw the mouse cursor")]
    Draw(#[source] OsError),
    #[error("flush the captured pixels")]
    Flush(#[source] OsError),
}

pub(super) fn size() -> Result<Size, Error> {
    let width = unsafe { GetSystemMetrics(SM_CXSCREEN) };
    let height = unsafe { GetSystemMetrics(SM_CYSCREEN) };
    let bad = Error::Size { width, height };
    match (u32::try_from(width), u32::try_from(height)) {
        (Ok(w), Ok(h)) => Ok(Size::new(w, h)?),
        (Ok(_), Err(_)) | (Err(_), Ok(_) | Err(_)) => Err(bad),
    }
}

struct Display(HDC);

impl Drop for Display {
    fn drop(&mut self) {
        if unsafe { ReleaseDC(None, self.0) } == 0 {
            tracing::warn!("release the primary display failed");
        }
    }
}

struct Context(HDC);

impl Drop for Context {
    fn drop(&mut self) {
        if !unsafe { DeleteDC(self.0) }.as_bool() {
            let error = OsError::from_thread();
            tracing::warn!(%error, "delete the capture context");
        }
    }
}

struct Bitmap(HBITMAP);

impl Drop for Bitmap {
    fn drop(&mut self) {
        if !self.0.is_invalid() && !unsafe { DeleteObject(self.0.into()) }.as_bool() {
            let error = OsError::from_thread();
            tracing::warn!(%error, "delete a capture bitmap");
        }
    }
}

enum Pointer {
    Native,
    Substitute { source: HCURSOR, arrow: HCURSOR },
}

impl Pointer {
    fn draw(&mut self, dc: HDC) -> Result<(), Error> {
        let mut cursor = CURSORINFO {
            cbSize: u32::try_from(size_of::<CURSORINFO>())
                .expect("invariant: CURSORINFO fits a DWORD"),
            ..CURSORINFO::default()
        };
        unsafe { GetCursorInfo(&raw mut cursor) }.map_err(Error::Cursor)?;
        if cursor.flags != CURSOR_SHOWING || cursor.hCursor.is_invalid() {
            *self = Self::Native;
            return Ok(());
        }
        if let Self::Substitute { source, arrow } = self
            && *source == cursor.hCursor
        {
            return paint(dc, &cursor, HICON(arrow.0));
        }
        *self = Self::Native;
        let result = paint(dc, &cursor, HICON(cursor.hCursor.0));
        if let Err(error @ (Error::Icon(cause) | Error::Draw(cause))) = &result
            && (cause.code() == ERROR_INVALID_CURSOR_HANDLE.to_hresult()
                || cause.code() == ERROR_INVALID_ICON_HANDLE.to_hresult())
        {
            tracing::debug!(error = %diagnostics::chain(error), "use the system pointer for an inaccessible Windows cursor");
            let arrow = unsafe { LoadCursorW(None, IDC_ARROW) }.map_err(Error::Arrow)?;
            *self = Self::Substitute {
                source: cursor.hCursor,
                arrow,
            };
            return paint(dc, &cursor, HICON(arrow.0));
        }
        result
    }
}

fn paint(dc: HDC, cursor: &CURSORINFO, icon: HICON) -> Result<(), Error> {
    let mut info = ICONINFO::default();
    unsafe { GetIconInfo(icon, &raw mut info) }.map_err(Error::Icon)?;
    let _mask = Bitmap(info.hbmMask);
    let _color = Bitmap(info.hbmColor);
    let x = cursor.ptScreenPos.x.saturating_sub_unsigned(info.xHotspot);
    let y = cursor.ptScreenPos.y.saturating_sub_unsigned(info.yHotspot);
    unsafe { DrawIconEx(dc, x, y, icon, 0, 0, 0, None, DI_NORMAL) }.map_err(Error::Draw)
}

pub(super) struct Capture {
    display: Display,
    memory: Context,
    _bitmap: Bitmap,
    previous: HGDIOBJ,
    pixels: NonNull<u8>,
    size: Size,
    width: i32,
    height: i32,
    pointer: Pointer,
}

impl Drop for Capture {
    fn drop(&mut self) {
        if unsafe { SelectObject(self.memory.0, self.previous) }.is_invalid() {
            let error = OsError::from_thread();
            tracing::warn!(%error, "restore the Windows capture context");
        }
    }
}

impl Capture {
    pub(super) fn new(size: Size) -> Result<Self, Error> {
        let (width, height) = size.dimensions();
        let width = i32::try_from(width).expect("invariant: capture width fits Win32 dimensions");
        let height =
            i32::try_from(height).expect("invariant: capture height fits Win32 dimensions");
        let display = unsafe { GetDC(None) };
        if display.is_invalid() {
            return Err(Error::Display(OsError::from_thread()));
        }
        let display = Display(display);
        let memory = unsafe { CreateCompatibleDC(Some(display.0)) };
        if memory.is_invalid() {
            return Err(Error::Context(OsError::from_thread()));
        }
        let memory = Context(memory);
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: u32::try_from(size_of::<BITMAPINFOHEADER>())
                    .expect("invariant: a bitmap header fits a DWORD"),
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..BITMAPINFOHEADER::default()
            },
            ..BITMAPINFO::default()
        };
        let mut data = ptr::null_mut();
        let bitmap = Bitmap(
            unsafe {
                CreateDIBSection(
                    Some(display.0),
                    &raw const info,
                    DIB_RGB_COLORS,
                    &raw mut data,
                    None,
                    0,
                )
            }
            .map_err(Error::Bitmap)?,
        );
        let pixels = NonNull::new(data.cast::<u8>())
            .expect("invariant: a successfully allocated DIB section has mapped pixels");
        let previous = unsafe { SelectObject(memory.0, bitmap.0.into()) };
        if previous.is_invalid() {
            return Err(Error::Select(OsError::from_thread()));
        }
        Ok(Self {
            display,
            memory,
            _bitmap: bitmap,
            previous,
            pixels,
            size,
            width,
            height,
            pointer: Pointer::Native,
        })
    }

    pub(super) fn update(&mut self, size: Size) -> Result<Surface, Error> {
        if self.size != size {
            *self = Self::new(size)?;
        }
        let dc = self.memory.0;
        unsafe {
            BitBlt(
                dc,
                0,
                0,
                self.width,
                self.height,
                Some(self.display.0),
                0,
                0,
                SRCCOPY | CAPTUREBLT,
            )
        }
        .map_err(Error::Copy)?;
        if let Err(error) = self.pointer.draw(dc) {
            tracing::warn!(error = %diagnostics::chain(&error), "capture the Windows pointer");
        }
        if !unsafe { GdiFlush() }.as_bool() {
            return Err(Error::Flush(OsError::from_thread()));
        }
        let pixels = unsafe { slice::from_raw_parts(self.pixels.as_ptr(), self.size.bytes()) };
        Ok(Surface::new(self.size, pixels.to_vec())?)
    }
}
