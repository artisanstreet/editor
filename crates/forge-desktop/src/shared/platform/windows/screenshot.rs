use super::displays::Screen;
use crate::frame::{CaptureError, Size, Surface};
use std::ffi::c_void;
use windows::{
    Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CreateCompatibleDC, CreateDIBSection,
        DIB_RGB_COLORS, DeleteDC, DeleteObject, GdiFlush, GetDC, HBITMAP, HDC, HGDIOBJ, ReleaseDC,
        SRCCOPY, SelectObject,
    },
    core::Error as OsError,
};

#[derive(Debug, thiserror::Error)]
pub(super) enum ScreenshotError {
    #[error("open the screen")]
    Screen(#[source] OsError),
    #[error("prepare a picture of the screen")]
    Prepare(#[source] OsError),
    #[error("copy the screen")]
    Copy(#[source] OsError),
    #[error("use the picture of the screen")]
    Picture(#[from] CaptureError),
}

struct ScreenContext(HDC);

impl Drop for ScreenContext {
    fn drop(&mut self) {
        if unsafe { ReleaseDC(None, self.0) } == 0 {
            tracing::warn!("release the screen");
        }
    }
}

struct MemoryContext(HDC);

impl Drop for MemoryContext {
    fn drop(&mut self) {
        if !unsafe { DeleteDC(self.0) }.as_bool() {
            tracing::warn!("free a drawing context");
        }
    }
}

struct Bitmap(HBITMAP);

impl Drop for Bitmap {
    fn drop(&mut self) {
        if !unsafe { DeleteObject(self.0.into()) }.as_bool() {
            tracing::warn!("free a picture of the screen");
        }
    }
}

struct Selected<'a> {
    context: &'a MemoryContext,
    previous: HGDIOBJ,
}

impl Drop for Selected<'_> {
    fn drop(&mut self) {
        unsafe { SelectObject(self.context.0, self.previous) };
    }
}

pub(super) fn take(screen: &Screen) -> Result<Surface, ScreenshotError> {
    let extent = screen.display.pixels;
    let size = Size::new(extent.width, extent.height)?;
    let signed = |value: u32| {
        i32::try_from(value).expect("invariant: a captured display is at most 8192 pixels wide")
    };
    let (width, height) = (signed(extent.width), signed(extent.height));
    let source = ScreenContext(unsafe { GetDC(None) });
    if source.0.is_invalid() {
        return Err(ScreenshotError::Screen(OsError::from_thread()));
    }
    let context = MemoryContext(unsafe { CreateCompatibleDC(Some(source.0)) });
    if context.0.is_invalid() {
        return Err(ScreenshotError::Prepare(OsError::from_thread()));
    }
    let layout = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: u32::try_from(size_of::<BITMAPINFOHEADER>())
                .expect("invariant: a bitmap header fits in u32"),
            biWidth: width,
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..BITMAPINFOHEADER::default()
        },
        ..BITMAPINFO::default()
    };
    let mut pixels: *mut c_void = std::ptr::null_mut();
    let bitmap = Bitmap(
        unsafe {
            CreateDIBSection(
                Some(source.0),
                &raw const layout,
                DIB_RGB_COLORS,
                &raw mut pixels,
                None,
                0,
            )
        }
        .map_err(ScreenshotError::Prepare)?,
    );
    let _selected = Selected {
        context: &context,
        previous: unsafe { SelectObject(context.0, bitmap.0.into()) },
    };
    let position = screen.display.position;
    unsafe {
        BitBlt(
            context.0,
            0,
            0,
            width,
            height,
            Some(source.0),
            position.x,
            position.y,
            SRCCOPY,
        )
    }
    .map_err(ScreenshotError::Copy)?;
    if !unsafe { GdiFlush() }.as_bool() {
        return Err(ScreenshotError::Copy(OsError::from_thread()));
    }
    let bytes = unsafe { std::slice::from_raw_parts(pixels.cast::<u8>(), size.bytes()) }.to_vec();
    Ok(Surface::new(size, bytes)?)
}
