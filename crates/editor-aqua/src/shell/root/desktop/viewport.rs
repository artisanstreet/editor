use crate::measure::{exact, saturate};
use aqua_core::{Point, Rect};
use artisan_api::desktop::shared::{At, DisplayId, Extent};

const CLOSEST: f32 = 8.0;
const FIT_MARGIN: f32 = 1.02;
const REVEAL: f32 = 32.0;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum Zoom {
    #[default]
    Fit,
    Actual,
    Free(f32),
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Viewport {
    pub(super) size: (f32, f32),
    pub(super) origin: Point,
    pub(super) density: f32,
    pub(super) zoom: Zoom,
    offset: (f32, f32),
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Layout {
    pub(super) x: f32,
    pub(super) y: f32,
    pub(super) scale: f32,
    extent: Extent,
    view: Rect,
    density: f32,
}

impl Viewport {
    pub(super) const fn new(zoom: Zoom) -> Self {
        Self {
            size: (1.0, 1.0),
            origin: Point { x: 0.0, y: 0.0 },
            density: 1.0,
            zoom,
            offset: (0.0, 0.0),
        }
    }

    fn fit(&self, extent: Extent) -> f32 {
        (self.size.0 / exact(extent.width)).min(self.size.1 / exact(extent.height))
    }

    pub(super) fn layout(&self, extent: Extent) -> Layout {
        let scale = match self.zoom {
            Zoom::Fit => self.fit(extent),
            Zoom::Actual => self.density.recip(),
            Zoom::Free(scale) => scale,
        };
        let axis = |available: f32, length: f32, pan: f32| {
            let space = length.mul_add(-scale, available);
            let start = if space >= 0.0 {
                space / 2.0
            } else {
                pan.clamp(space, 0.0)
            };
            (start * self.density).round() / self.density
        };
        Layout {
            x: axis(self.size.0, exact(extent.width), self.offset.0),
            y: axis(self.size.1, exact(extent.height), self.offset.1),
            scale,
            extent,
            view: Rect {
                x: self.origin.x,
                y: self.origin.y,
                w: self.size.0,
                h: self.size.1,
            },
            density: self.density,
        }
    }

    pub(super) fn pan(&mut self, extent: Extent, by: (f32, f32)) -> bool {
        let before = self.layout(extent);
        self.offset = (before.x + by.0, before.y + by.1);
        let after = self.layout(extent);
        self.offset = (after.x, after.y);
        (before.x, before.y) != (after.x, after.y)
    }

    pub(super) fn magnify(&mut self, extent: Extent, ratio: f32, around: Point) {
        let before = self.layout(extent);
        let fit = self.fit(extent);
        let closest = (CLOSEST / self.density).max(fit);
        let scale = (before.scale * ratio).clamp(fit, closest);
        self.zoom = if scale <= fit * FIT_MARGIN {
            Zoom::Fit
        } else {
            Zoom::Free(scale)
        };
        let after = self.layout(extent).scale;
        let keep = |start: f32, at: f32| (start - at).mul_add(after / before.scale, at);
        self.offset = (
            keep(before.x, around.x - self.origin.x),
            keep(before.y, around.y - self.origin.y),
        );
    }

    pub(super) fn center(&self) -> Point {
        Point::new(
            self.size.0.mul_add(0.5, self.origin.x),
            self.size.1.mul_add(0.5, self.origin.y),
        )
    }

    pub(super) fn reveal(&mut self, extent: Extent, at: Point) -> bool {
        let push = |at: f32, start: f32, length: f32| {
            let margin = REVEAL.min(length / 4.0);
            let near = start + margin;
            let far = start + length - margin;
            if at < near {
                near - at
            } else if at > far {
                far - at
            } else {
                0.0
            }
        };
        let by = (
            push(at.x, self.origin.x, self.size.0),
            push(at.y, self.origin.y, self.size.1),
        );
        by != (0.0, 0.0) && self.pan(extent, by)
    }
}

impl Layout {
    pub(super) fn tile(&self, origin: (u32, u32), extent: Extent) -> Rect {
        let axis = |offset: f32, start: u32, length: u32| {
            let edge = |at: u32| {
                (exact(at).mul_add(self.scale, offset) * self.density).round() / self.density
            };
            let from = edge(start);
            (from, edge(start + length) - from)
        };
        let (x, w) = axis(self.x, origin.0, extent.width);
        let (y, h) = axis(self.y, origin.1, extent.height);
        Rect { x, y, w, h }
    }

    pub(super) fn at_page(&self, at: Point) -> (f32, f32) {
        (
            (at.x - self.view.x - self.x) / self.scale,
            (at.y - self.view.y - self.y) / self.scale,
        )
    }

    pub(super) fn within(&self, display: DisplayId, at: Point) -> Option<At> {
        let (x, y) = self.at_page(at);
        (self.view.contains(at)
            && (0.0..exact(self.extent.width)).contains(&x)
            && (0.0..exact(self.extent.height)).contains(&y))
        .then(|| At {
            display,
            x: saturate(x),
            y: saturate(y),
        })
    }

    pub(super) fn nearest(&self, display: DisplayId, at: Point) -> At {
        let (x, y) = self.at_page(at);
        At {
            display,
            x: saturate(x.max(0.0)),
            y: saturate(y.max(0.0)),
        }
        .within(self.extent)
    }

    pub(super) fn local(&self, remote: (f32, f32)) -> Point {
        Point::new(
            remote.0.mul_add(self.scale, self.x),
            remote.1.mul_add(self.scale, self.y),
        )
    }

    pub(super) fn on_page(&self, remote: (f32, f32)) -> Point {
        let local = self.local(remote);
        Point::new(local.x + self.view.x, local.y + self.view.y)
    }
}

#[cfg(test)]
#[path = "../../../../tests/shell/root/desktop/viewport.rs"]
mod tests;
