use super::{
    engine::{Display, XError},
    monitors::Arrangement,
};
use crate::shared::platform::{
    Pointer, Shape,
    linux::compositor::{pixels::straight, wire::capture::portray},
};
use artisan_api::desktop::shared::Extent;
use std::sync::Arc;
use x11rb::protocol::{
    Event,
    xfixes::{ConnectionExt as _, CursorNotifyMask},
    xproto::{ConnectionExt as _, Window},
};

pub(super) struct Mouse {
    display: Display,
    root: Window,
    changed: bool,
    shape: Option<Arc<Shape>>,
}

fn rgba(argb: &[u32]) -> Vec<u8> {
    argb.iter()
        .flat_map(|pixel| {
            let [alpha, red, green, blue] = pixel.to_be_bytes();
            straight([red, green, blue, alpha])
        })
        .collect()
}

impl Mouse {
    pub(super) fn new(display: &Display, root: Window) -> Result<Self, XError> {
        display
            .xfixes_select_cursor_input(root, CursorNotifyMask::DISPLAY_CURSOR)?
            .check()?;
        Ok(Self {
            display: Display::clone(display),
            root,
            changed: true,
            shape: None,
        })
    }

    pub(super) const fn handle(&mut self, event: &Event) {
        if let Event::XfixesCursorNotify(_) = event {
            self.changed = true;
        }
    }

    pub(super) fn look(&mut self, arrangement: &Arrangement) -> Result<Pointer, XError> {
        if std::mem::take(&mut self.changed) {
            let image = self.display.xfixes_get_cursor_image()?.reply()?;
            self.shape = portray(
                Extent {
                    width: u32::from(image.width),
                    height: u32::from(image.height),
                },
                (i32::from(image.xhot), i32::from(image.yhot)),
                &rgba(&image.cursor_image),
            )
            .map(Arc::new);
        }
        let place = self.display.query_pointer(self.root)?.reply()?;
        Ok(arrangement
            .at(i32::from(place.root_x), i32::from(place.root_y))
            .zip(self.shape.as_ref())
            .map_or(Pointer::Hidden, |(at, shape)| Pointer::Shown {
                at,
                shape: Arc::clone(shape),
            }))
    }
}
