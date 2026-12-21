use super::{LayoutKeys, Panel, State, View, Viewer, session};
use crate::core::Problem;
use crate::measure::{exact, narrow, saturate};
use crate::shell::layout::TITLEBAR_HEIGHT;
use crate::ui::theme::ArtisanTheme;
use aqua::images::{DecodedImage, ImageAssets, ImageHandle};
use aqua::prelude::{InputEvent, ObservedWindowState};
use aqua_core::{BackgroundPaint, Point, PointerButton, Rect};
use aqua_ui::{
    element::{Container, Element, Media},
    style::Style,
};
use artisan_api::desktop::{Button, Input, Support};
use std::collections::{BTreeMap, HashSet};

pub(super) struct Display {
    images: BTreeMap<(u32, u32), (u32, u32, ImageHandle)>,
    width: u32,
    height: u32,
}

#[derive(Default)]
pub(super) struct Viewport {
    size: (f32, f32),
    top: f32,
    scale: f32,
    offset: (f32, f32),
    pan: Option<Point>,
    held: HashSet<PointerButton>,
}

impl View {
    pub(super) fn apply(
        &mut self,
        assets: &ImageAssets,
        width: u32,
        height: u32,
        patches: Vec<session::Patch>,
    ) -> Result<(), Problem> {
        let create = || Display {
            images: BTreeMap::new(),
            width,
            height,
        };
        let display = match self {
            Self::Connecting | Self::AwaitingApproval => {
                *self = Self::Connected {
                    display: create(),
                    panel: Panel::Desktop,
                };
                let Self::Connected { display, .. } = self else {
                    unreachable!("invariant: the first desktop frame starts the display")
                };
                display
            }
            Self::Connected { display, .. } => {
                if (display.width, display.height) != (width, height) {
                    *display = create();
                }
                display
            }
        };
        for patch in patches {
            let pixels = patch.pixels;
            let image = DecodedImage::from_rgba(pixels.width, pixels.height, pixels.data)
                .map_err(|error| Problem::caused_by("Couldn’t read a desktop image.", &error))?;
            let handle = assets
                .insert(image)
                .map_err(|error| Problem::caused_by("Couldn’t display a desktop image.", &error))?;
            display
                .images
                .insert(patch.origin, (pixels.width, pixels.height, handle));
        }
        Ok(())
    }
}

impl Viewer {
    pub(super) fn display(
        &mut self,
        theme: &ArtisanTheme,
        window: &ObservedWindowState,
        titlebar: Element,
    ) -> Option<Element> {
        let State::Active {
            view:
                View::Connected {
                    display,
                    panel: Panel::Desktop,
                },
            ..
        } = &self.state
        else {
            return None;
        };
        let width = narrow(window.inner_size.width);
        let height = narrow(window.inner_size.height);
        self.viewport.top = crate::shell::titlebar::pinned_height(TITLEBAR_HEIGHT, window.zoom);
        self.viewport.size = (width, (height - self.viewport.top).max(1.0));
        self.viewport.scale = narrow(window.scale_factor);
        let layout = self.viewport.layout(display, self.settings.actual);
        let content = Container::new()
            .width(width)
            .height(self.viewport.size.1)
            .clip(true)
            .children(
                display
                    .images
                    .iter()
                    .map(|(&origin, (width, height, image))| {
                        let bounds = self.viewport.tile(&layout, origin, (*width, *height));
                        Container::new()
                            .width(bounds.w)
                            .height(bounds.h)
                            .style(Style::new().absolute_at(
                                Some(bounds.x),
                                Some(bounds.y),
                                None,
                                None,
                            ))
                            .child(
                                Media::new(image.clone())
                                    .width(bounds.w)
                                    .height(bounds.h)
                                    .fit(aqua_core::image::ImageFit::Fill)
                                    .build(),
                            )
                            .build()
                    }),
            )
            .build();
        Some(
            Container::column()
                .width(width)
                .height(height)
                .style(Style::new().background_paint(BackgroundPaint::Solid(
                    theme.colors.frame.to_reference_paint(),
                )))
                .child(titlebar)
                .child(content)
                .build()
                .with_key("desktop-display"),
        )
    }

    pub(super) fn forward(&mut self, event: &InputEvent, host: Support) -> bool {
        let State::Active {
            view:
                View::Connected {
                    display,
                    panel: Panel::Desktop,
                },
            ..
        } = &self.state
        else {
            return false;
        };
        let layout = self.viewport.layout(display, self.settings.actual);
        let last = self.viewport.offset;
        let action = match event {
            InputEvent::PointerMove(_)
            | InputEvent::PointerDown(..)
            | InputEvent::PointerUp(..)
            | InputEvent::Scroll { .. } => {
                self.viewport.pointer(event, &layout, self.settings.actual)
            }
            InputEvent::Gesture { .. }
            | InputEvent::PointerLeft
            | InputEvent::PointerCancel { .. }
            | InputEvent::KeyDown(_)
            | InputEvent::KeyUp(_)
            | InputEvent::ModifiersChanged(_)
            | InputEvent::TextInput { .. }
            | InputEvent::Ime(_)
            | InputEvent::ImeReplace { .. }
            | InputEvent::ImeSelect { .. }
            | InputEvent::Focused(_) => self.keys.action(
                event,
                host.keyboard(self.settings.keyboard.mode()),
                if self.settings.keyboard == LayoutKeys::Custom {
                    &self.settings.bindings
                } else {
                    &[]
                },
            ),
        };
        if matches!(action, Some(Input::Reset)) {
            self.viewport.release();
            self.keys.clear();
        }
        if let Some(action) = action {
            self.send(action);
        }
        self.viewport.offset != last || !self.presenting()
    }
}

impl Viewport {
    pub(super) fn release(&mut self) {
        self.pan = None;
        self.held.clear();
    }

    fn tile(&self, layout: &Layout, origin: (u32, u32), size: (u32, u32)) -> Rect {
        let axis = |offset: f32, start: u32, extent: u32| {
            let edge = |at: u32| (exact(at).mul_add(layout.scale, offset) * self.scale).round();
            let from = edge(start);
            (
                from / self.scale,
                (edge(start + extent) - from) / self.scale,
            )
        };
        let (x, w) = axis(layout.x, origin.0, size.0);
        let (y, h) = axis(self.top + layout.y, origin.1, size.1);
        Rect {
            x,
            y: y - self.top,
            w,
            h,
        }
    }

    fn layout(&self, display: &Display, actual: bool) -> Layout {
        Layout::new(
            self.size,
            (display.width, display.height),
            actual.then_some(self.scale),
            self.offset,
        )
    }

    fn pointer(&mut self, event: &InputEvent, layout: &Layout, actual: bool) -> Option<Input> {
        let position = |at| layout.position(self.size, self.top, at);
        match event {
            InputEvent::PointerDown(p, PointerButton::Middle) if actual => {
                position(p.position)?;
                self.pan = Some(p.position);
                None
            }
            InputEvent::PointerMove(p) if self.pan.is_some() => {
                let previous = self
                    .pan
                    .replace(p.position)
                    .expect("invariant: a middle drag has a previous pointer");
                self.offset = (
                    layout.x + p.position.x - previous.x,
                    layout.y + p.position.y - previous.y,
                );
                None
            }
            InputEvent::PointerUp(_, PointerButton::Middle) if actual => {
                self.pan = None;
                None
            }
            InputEvent::PointerMove(p) => position(p.position).map(|(x, y)| Input::Move { x, y }),
            InputEvent::PointerDown(p, b) | InputEvent::PointerUp(p, b) => {
                let button = match b {
                    PointerButton::Primary => Button::Left,
                    PointerButton::Middle => Button::Middle,
                    PointerButton::Secondary => Button::Right,
                    PointerButton::Extra(_) => return None,
                };
                let down = matches!(event, InputEvent::PointerDown(..));
                if down {
                    position(p.position)?;
                    self.held.insert(*b);
                } else if !self.held.remove(b) {
                    return None;
                }
                position(p.position).map_or(Some(Input::Reset), |(x, y)| {
                    Some(Input::Click { x, y, button, down })
                })
            }
            InputEvent::Scroll { at, delta, .. } => {
                position(*at)?;
                Some(Input::Wheel {
                    x: scroll_delta(delta.logical().x),
                    y: scroll_delta(delta.logical().y),
                })
            }
            InputEvent::Gesture { .. }
            | InputEvent::PointerLeft
            | InputEvent::PointerCancel { .. }
            | InputEvent::KeyDown(_)
            | InputEvent::KeyUp(_)
            | InputEvent::ModifiersChanged(_)
            | InputEvent::TextInput { .. }
            | InputEvent::Ime(_)
            | InputEvent::ImeReplace { .. }
            | InputEvent::ImeSelect { .. }
            | InputEvent::Focused(_) => {
                unreachable!("invariant: only pointer activity routes through the desktop viewport")
            }
        }
    }
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "desktop scroll events carry whole pixel deltas after rounding and saturation"
)]
fn scroll_delta(value: f32) -> i32 {
    value.round() as i32
}

struct Layout {
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    scale: f32,
}
impl Layout {
    fn new(view: (f32, f32), source: (u32, u32), actual: Option<f32>, offset: (f32, f32)) -> Self {
        let (w, h) = (exact(source.0), exact(source.1));
        let scale = actual.map_or_else(|| (view.0 / w).min(view.1 / h), f32::recip);
        let axis = |available: f32, extent: f32, pan: f32| {
            let space = extent.mul_add(-scale, available);
            let origin = if space >= 0.0 {
                space / 2.0
            } else {
                pan.clamp(space, 0.0)
            };
            actual.map_or(origin, |factor| (origin * factor).round() / factor)
        };
        Self {
            x: axis(view.0, w, offset.0),
            y: axis(view.1, h, offset.1),
            width: w * scale,
            height: h * scale,
            scale,
        }
    }

    fn position(&self, view: (f32, f32), top: f32, point: Point) -> Option<(u32, u32)> {
        let x = point.x - self.x;
        let y = point.y - top - self.y;
        ((0.0..view.0).contains(&point.x)
            && (top..top + view.1).contains(&point.y)
            && (0.0..self.width).contains(&x)
            && (0.0..self.height).contains(&y))
        .then_some((saturate(x / self.scale), saturate(y / self.scale)))
    }
}

#[cfg(test)]
#[path = "../../../../tests/shell/root/desktop/display.rs"]
mod tests;
