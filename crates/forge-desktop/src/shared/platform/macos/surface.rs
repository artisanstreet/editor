use crate::frame::{CaptureError, Size, Surface};
use std::sync::Arc;

const SPARE: usize = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Area {
    pub(super) x: u32,
    pub(super) y: u32,
    pub(super) width: u32,
    pub(super) height: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Stale {
    Everything,
    Areas(Vec<Area>),
}

impl Stale {
    pub(super) const fn nothing() -> Self {
        Self::Areas(Vec::new())
    }

    pub(super) fn add(&mut self, more: &Self) {
        match (&mut *self, more) {
            (Self::Areas(areas), Self::Areas(more)) => areas.extend_from_slice(more),
            (Self::Everything, _) => {}
            (Self::Areas(_), Self::Everything) => *self = Self::Everything,
        }
    }

    pub(super) const fn is_empty(&self) -> bool {
        match self {
            Self::Everything => false,
            Self::Areas(areas) => areas.is_empty(),
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Pixels<'a> {
    pub(super) bytes: &'a [u8],
    pub(super) stride: usize,
}

struct Slot {
    surface: Arc<Surface>,
    stale: Stale,
}

pub(super) struct Surfaces {
    size: Size,
    slots: Vec<Slot>,
}

fn copy(target: &mut [u8], size: Size, area: Area, from: Pixels<'_>) {
    let (width, height) = size.dimensions();
    let left = area.x.min(width);
    let across = (area.x.saturating_add(area.width).min(width) - left) as usize * 4;
    let left = left as usize * 4;
    let line = width as usize * 4;
    let rows = area.y.min(height)..area.y.saturating_add(area.height).min(height);
    for row in rows {
        let (to, source) = (
            row as usize * line + left,
            row as usize * from.stride + left,
        );
        target[to..to + across].copy_from_slice(&from.bytes[source..source + across]);
    }
}

impl Surfaces {
    pub(super) const fn new(size: Size) -> Self {
        Self {
            size,
            slots: Vec::new(),
        }
    }

    pub(super) fn latest(&self) -> Option<Arc<Surface>> {
        self.slots.last().map(|slot| Arc::clone(&slot.surface))
    }

    pub(super) fn paint(
        &mut self,
        changed: &Stale,
        from: Pixels<'_>,
    ) -> Result<Arc<Surface>, CaptureError> {
        for slot in &mut self.slots {
            slot.stale.add(changed);
        }
        let free = self
            .slots
            .iter_mut()
            .position(|slot| Arc::get_mut(&mut slot.surface).is_some());
        let mut slot = match free {
            Some(index) => self.slots.remove(index),
            None => Slot {
                surface: Arc::new(Surface::new(self.size, vec![0; self.size.bytes()])?),
                stale: Stale::Everything,
            },
        };
        let (width, height) = self.size.dimensions();
        let whole = [Area {
            x: 0,
            y: 0,
            width,
            height,
        }];
        let areas = match &slot.stale {
            Stale::Everything => whole.as_slice(),
            Stale::Areas(areas) => areas,
        };
        let target = Arc::get_mut(&mut slot.surface)
            .expect("invariant: a free surface is not shared")
            .bytes_mut();
        for area in areas {
            copy(target, self.size, *area, from);
        }
        slot.stale = Stale::nothing();
        let painted = Arc::clone(&slot.surface);
        if self.slots.len() >= SPARE {
            self.slots.remove(0);
        }
        self.slots.push(slot);
        Ok(painted)
    }
}

#[cfg(test)]
#[path = "../../../../tests/shared/platform/macos/surface.rs"]
mod tests;
