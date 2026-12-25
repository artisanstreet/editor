use super::screens::{on_main, whole};
use crate::shared::platform::Shape;
use artisan_api::desktop::shared::{Extent, Hotspot, ShapeId};
use objc2::{AnyThread as _, rc::Retained};
use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep, NSCursor};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_core_graphics::CGImage;
use objc2_foundation::NSDictionary;
use std::{
    hash::{DefaultHasher, Hash as _, Hasher as _},
    sync::Arc,
};

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn CGSCurrentCursorSeed() -> i32;
}

#[derive(Debug, Default)]
pub(super) struct Cursors {
    seen: Option<(i32, u16)>,
    shape: Option<Arc<Shape>>,
}

struct Drawn {
    png: Vec<u8>,
    extent: Extent,
    hotspot: Hotspot,
}

fn png(image: &CGImage) -> Option<Vec<u8>> {
    let picture = NSBitmapImageRep::initWithCGImage(NSBitmapImageRep::alloc(), image);
    let data = unsafe {
        picture.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
    }?;
    Some(data.to_vec())
}

#[expect(
    deprecated,
    reason = "macOS offers no other way to read the cursor other apps show"
)]
fn system_cursor() -> Option<Retained<NSCursor>> {
    NSCursor::currentSystemCursor()
}

fn draw(percent: u16) -> Option<Drawn> {
    let cursor = system_cursor()?;
    let picture = cursor.image();
    let (points, hot) = (picture.size(), cursor.hotSpot());
    let scale = f64::from(percent) / 100.0;
    let mut wanted = CGRect::new(
        CGPoint::ZERO,
        CGSize::new(points.width * scale, points.height * scale),
    );
    let image =
        unsafe { picture.CGImageForProposedRect_context_hints(&raw mut wanted, None, None) }?;
    let side = |pixels: usize| u32::try_from(pixels).expect("invariant: a cursor is a small image");
    let extent = Extent {
        width: side(CGImage::width(Some(&image))),
        height: side(CGImage::height(Some(&image))),
    };
    let along = |hot: f64, points: f64, pixels: u32| {
        whole((hot * f64::from(pixels) / points).max(0.0)).min(pixels.saturating_sub(1))
    };
    Some(Drawn {
        png: png(&image)?,
        extent,
        hotspot: Hotspot {
            x: along(hot.x, points.width, extent.width),
            y: along(hot.y, points.height, extent.height),
        },
    })
}

impl Cursors {
    pub(super) fn shape(&mut self, percent: u16) -> Option<Arc<Shape>> {
        let now = (unsafe { CGSCurrentCursorSeed() }, percent);
        if self.seen != Some(now)
            && let Some(drawn) = on_main(|_| draw(percent))
        {
            self.seen = Some(now);
            let mut hasher = DefaultHasher::new();
            (&drawn.png, drawn.hotspot.x, drawn.hotspot.y).hash(&mut hasher);
            self.shape = Some(Arc::new(Shape {
                id: ShapeId::new(hasher.finish()),
                extent: drawn.extent,
                hotspot: drawn.hotspot,
                png: drawn.png,
            }));
        }
        self.shape.clone()
    }
}
