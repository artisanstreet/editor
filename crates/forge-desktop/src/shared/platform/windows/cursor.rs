use super::glyph::{Drawn, Masks, draw};
use crate::shared::platform::{Pointer, Shape};
use artisan_api::desktop::shared::{Displays, Extent, Hotspot, ShapeId};
use image::{ExtendedColorType, ImageEncoder as _, codecs::png::PngEncoder};
use std::{
    hash::{DefaultHasher, Hash as _, Hasher as _},
    sync::Arc,
};
use windows::{
    Win32::{
        Graphics::Gdi::{
            BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC,
            GetDIBits, GetObjectW, HBITMAP, ReleaseDC,
        },
        UI::WindowsAndMessaging::{
            CURSOR_SHOWING, CURSORINFO, GetCursorInfo, GetIconInfo, HCURSOR, ICONINFO,
        },
    },
    core::Error as OsError,
};

const LARGEST: i32 = 512;

#[derive(Debug, thiserror::Error)]
pub(super) enum CursorError {
    #[error("read the pointer")]
    Read(#[source] OsError),
    #[error("read the shape of the pointer")]
    Shape(#[source] OsError),
    #[error("the pointer measures {width} by {height}")]
    Size { width: i32, height: i32 },
    #[error("store the shape of the pointer")]
    Encode(#[source] image::ImageError),
}

struct Bitmap(HBITMAP);

impl Drop for Bitmap {
    fn drop(&mut self) {
        if !self.0.is_invalid() && !unsafe { DeleteObject(self.0.into()) }.as_bool() {
            tracing::warn!("free the shape of the pointer");
        }
    }
}

fn measure(bitmap: &Bitmap) -> Result<(i32, i32), CursorError> {
    let mut described = BITMAP::default();
    let bytes = i32::try_from(size_of::<BITMAP>()).expect("invariant: a bitmap fits in i32");
    if unsafe { GetObjectW(bitmap.0.into(), bytes, Some((&raw mut described).cast())) } == 0 {
        return Err(CursorError::Shape(OsError::from_thread()));
    }
    let (width, height) = (described.bmWidth, described.bmHeight);
    if (1..=LARGEST).contains(&width) && (1..=LARGEST * 2).contains(&height) {
        Ok((width, height))
    } else {
        Err(CursorError::Size { width, height })
    }
}

fn pixels(bitmap: &Bitmap, (width, height): (i32, i32)) -> Result<Vec<[u8; 4]>, CursorError> {
    let mut layout = BITMAPINFO {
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
    let (columns, rows) = (width.unsigned_abs(), height.unsigned_abs());
    let mut found = vec![[0_u8; 4]; (columns * rows) as usize];
    let screen = unsafe { GetDC(None) };
    let copied = unsafe {
        GetDIBits(
            screen,
            bitmap.0,
            0,
            rows,
            Some(found.as_mut_ptr().cast()),
            &raw mut layout,
            DIB_RGB_COLORS,
        )
    };
    let failure = OsError::from_thread();
    unsafe { ReleaseDC(None, screen) };
    if copied == 0 {
        return Err(CursorError::Shape(failure));
    }
    Ok(found)
}

fn shape(cursor: HCURSOR) -> Result<Shape, CursorError> {
    let mut information = ICONINFO::default();
    unsafe { GetIconInfo(cursor.into(), &raw mut information) }.map_err(CursorError::Shape)?;
    let mask = Bitmap(information.hbmMask);
    let color = Bitmap(information.hbmColor);
    let masked = measure(&mask)?;
    let mask = pixels(&mask, masked)?;
    if color.0.is_invalid() {
        let extent = (masked.0, masked.1 / 2);
        let drawn = draw(
            &Masks::Monochrome { stacked: &mask },
            extent.0.unsigned_abs(),
        );
        return encode(&drawn, extent, &information);
    }
    let extent = measure(&color)?;
    let color = pixels(&color, extent)?;
    let masks = Masks::Color {
        mask: &mask,
        color: &color,
    };
    encode(&draw(&masks, extent.0.unsigned_abs()), extent, &information)
}

fn encode(
    drawn: &Drawn,
    (width, height): (i32, i32),
    information: &ICONINFO,
) -> Result<Shape, CursorError> {
    let extent = Extent {
        width: width.unsigned_abs(),
        height: height.unsigned_abs(),
    };
    let hotspot = Hotspot {
        x: information.xHotspot,
        y: information.yHotspot,
    };
    let mut hasher = DefaultHasher::new();
    (extent.width, extent.height, hotspot.x, hotspot.y, &drawn.0).hash(&mut hasher);
    let mut png = Vec::new();
    PngEncoder::new(&mut png)
        .write_image(
            drawn.0.as_flattened(),
            extent.width,
            extent.height,
            ExtendedColorType::Rgba8,
        )
        .map_err(CursorError::Encode)?;
    Ok(Shape {
        id: ShapeId::new(hasher.finish()),
        extent,
        hotspot,
        png,
    })
}

#[derive(Default)]
pub(super) struct Cursor(Option<(HCURSOR, Arc<Shape>)>);

impl Cursor {
    pub(super) fn read(&mut self, displays: &Displays) -> Result<Pointer, CursorError> {
        let mut information = CURSORINFO {
            cbSize: u32::try_from(size_of::<CURSORINFO>())
                .expect("invariant: pointer information fits in u32"),
            ..CURSORINFO::default()
        };
        unsafe { GetCursorInfo(&raw mut information) }.map_err(CursorError::Read)?;
        let position = information.ptScreenPos;
        let at = super::displays::locate(displays, position.x, position.y);
        let (true, Some(at)) = (information.flags == CURSOR_SHOWING, at) else {
            return Ok(Pointer::Hidden);
        };
        let handle = information.hCursor;
        let shape = match &self.0 {
            Some((known, shape)) if *known == handle => Arc::clone(shape),
            Some(_) | None => {
                let shape = Arc::new(shape(handle)?);
                self.0 = Some((handle, Arc::clone(&shape)));
                shape
            }
        };
        Ok(Pointer::Shown { at, shape })
    }
}
