use crate::ui::kit::control::focus_ring;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use aqua_core::{
    CursorIcon, DisplayItem, InputEvent, Key, Modifiers, NamedKey, Point, PointerButton, Rect,
};
use aqua_ui::element::{Element, ui};
use aqua_ui::input::{
    CaptureRequest, EventPhase, FocusRequest, InputKind, InputResponse, RoutedInput,
};
use aqua_ui::style::{Length, Style};
use editor_assets::AssetId;

use super::Drawing;
use crate::ui::kit::{Space, Surface, TextRole};
use crate::ui::theme::ArtisanTheme;

const MIN_ZOOM: f32 = 0.25;
const MAX_ZOOM: f32 = 8.0;
const ZOOM_STEP: f32 = 1.25;
const REFERENCE_LINE_PX: f32 = 20.0;
const AQUA_LINE_PX: f32 = 16.0;
const WHEEL_ZOOM_PER_PIXEL: f32 = 0.01 * REFERENCE_LINE_PX / AQUA_LINE_PX;
const KEY_PAN_PX: f32 = 32.0;
const MIN_VIEWPORT_PX: f32 = 120.0;
const MAX_VIEWPORT_PX: f32 = 440.0;
const PENDING_LINE_PX: f32 = 36.0;
const INSTRUCTIONS: &str = "Drag to pan; scroll to zoom; 0 to fit.";

#[derive(Default)]
pub(crate) struct DiagramState {
    diagram: Option<Arc<Drawing>>,
    zoom: f32,
    pan: Point,
    drag: Option<Point>,
}

impl DiagramState {
    pub(crate) fn new() -> Self {
        Self {
            zoom: 1.0,
            ..Self::default()
        }
    }

    fn sync(&mut self, diagram: &Arc<Drawing>) {
        if !self
            .diagram
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, diagram))
        {
            self.reset();
            self.diagram = Some(Arc::clone(diagram));
        }
    }

    fn zoom_by(&mut self, factor: f32) {
        let previous = self.zoom;
        self.zoom = (self.zoom * factor).clamp(MIN_ZOOM, MAX_ZOOM);
        let ratio = self.zoom / previous;
        self.pan = Point {
            x: self.pan.x * ratio,
            y: self.pan.y * ratio,
        };
        self.drag = None;
    }

    fn reset(&mut self) {
        self.zoom = 1.0;
        self.pan = Point { x: 0.0, y: 0.0 };
        self.drag = None;
    }

    fn destination(&self, bounds: Rect, diagram: &Drawing, scale: f32) -> Rect {
        let (width, height) = (diagram.width, diagram.height);
        let fit = (bounds.w / width)
            .min(viewport_height(diagram, 1.0) / height)
            .min(1.0);
        let size = fit * scale * self.zoom;
        let displayed = (width * size, height * size);
        Rect {
            x: bounds.x + (bounds.w - displayed.0) / 2.0 + self.pan.x,
            y: bounds.y + (bounds.h - displayed.1) / 2.0 + self.pan.y,
            w: displayed.0,
            h: displayed.1,
        }
    }

    fn key(&mut self, key: Key) -> bool {
        match key {
            Key::Char('+' | '=') => self.zoom_by(ZOOM_STEP),
            Key::Char('-') => self.zoom_by(1.0 / ZOOM_STEP),
            Key::Char('0') => self.reset(),
            Key::Named(NamedKey::Left) => self.pan.x += KEY_PAN_PX,
            Key::Named(NamedKey::Right) => self.pan.x -= KEY_PAN_PX,
            Key::Named(NamedKey::Up) => self.pan.y += KEY_PAN_PX,
            Key::Named(NamedKey::Down) => self.pan.y -= KEY_PAN_PX,
            Key::Char(_) | Key::Named(_) => return false,
        }
        true
    }

    fn drag_to(&mut self, point: Point) -> bool {
        let Some(last) = self.drag else {
            return false;
        };
        self.pan = Point {
            x: self.pan.x + point.x - last.x,
            y: self.pan.y + point.y - last.y,
        };
        self.drag = Some(point);
        true
    }
}

fn viewport_height(diagram: &Drawing, scale: f32) -> f32 {
    (diagram.height * scale).clamp(MIN_VIEWPORT_PX, MAX_VIEWPORT_PX)
}

pub(crate) fn pending(theme: &ArtisanTheme, id: &str, source: &str) -> Element {
    let lines = crate::ui::rich::charts::scale::f32_of_count(source.lines().count());
    let height = (lines * PENDING_LINE_PX).clamp(MIN_VIEWPORT_PX, MAX_VIEWPORT_PX);
    let content = ui::Container::column()
        .width(Length::Pct(100.0))
        .height(height * theme.typography.scale)
        .style(
            Style::new()
                .align(aqua_ui::AlignItems::CENTER)
                .justify(aqua_ui::JustifyContent::CENTER),
        )
        .child(
            TextRole::Label
                .text(theme, "Drawing diagram\u{2026}")
                .hsl_color(theme.colors.text_muted.to_reference_text_color())
                .build(),
        )
        .build()
        .with_key(format!("{id}-pending"));
    framed(theme, vec![content])
}

fn framed(theme: &ArtisanTheme, layers: Vec<Element>) -> Element {
    Surface::Code.build(theme, layers).style(
        Style::new()
            .width(Length::Pct(100.0))
            .min_width(Length::Px(0.0)),
    )
}

type Shared = Rc<RefCell<DiagramState>>;

fn changing(
    state: &Shared,
    invalidate: &Rc<dyn Fn()>,
    change: impl Fn(&mut DiagramState) -> bool + 'static,
) -> impl Fn() + 'static {
    let state = Rc::clone(state);
    let invalidate = Rc::clone(invalidate);
    move || {
        if change(&mut state.borrow_mut()) {
            invalidate();
        }
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "one diagram view built from its layout, interaction state and invalidation"
)]
pub(crate) fn view(
    theme: &ArtisanTheme,
    id: &str,
    diagram: &Arc<Drawing>,
    ink: Option<&Arc<str>>,
    state: &Shared,
    invalidate: &Rc<dyn Fn()>,
) -> Element {
    state.borrow_mut().sync(diagram);
    let (changed, dragging) = {
        let state = state.borrow();
        (
            (state.zoom - 1.0).abs() > f32::EPSILON || state.pan != Point::new(0.0, 0.0),
            state.drag.is_some(),
        )
    };
    let ink = ink.cloned();
    let scale = theme.typography.scale;
    let paint_state = Rc::clone(state);
    let paint_diagram = Arc::clone(diagram);
    let canvas = ui::Canvas::new()
        .width(Length::Pct(100.0))
        .height(Length::Pct(100.0))
        .on_paint(move |bounds| {
            let destination = paint_state
                .borrow_mut()
                .destination(bounds, &paint_diagram, scale);
            ink.iter()
                .map(|source| DisplayItem::SvgMask {
                    bounds: destination,
                    source: Arc::clone(source),
                    tint: None,
                    opacity: 1.0,
                })
                .collect()
        })
        .build();
    let down_state = Rc::clone(state);
    let down_invalidate = Rc::clone(invalidate);
    let move_state = Rc::clone(state);
    let move_invalidate = Rc::clone(invalidate);
    let release = changing(state, invalidate, |state| state.drag.take().is_some());
    let cancel = changing(state, invalidate, |state| state.drag.take().is_some());
    let pinch_state = Rc::clone(state);
    let pinch_invalidate = Rc::clone(invalidate);
    let wheel_state = Rc::clone(state);
    let wheel_invalidate = Rc::clone(invalidate);
    let key_state = Rc::clone(state);
    let key_invalidate = Rc::clone(invalidate);
    let viewport = ui::Container::new()
        .width(Length::Pct(100.0))
        .height(viewport_height(diagram, scale))
        .clip(true)
        .child(canvas)
        .build()
        .with_key(format!("{id}-viewport"))
        .debug_selector(crate::ui::preferences::WHEEL_ZOOM)
        .focusable(true)
        .focus_visible_style(focus_ring(theme))
        .aria_label("Mermaid diagram")
        .aria_description(if diagram.summary.is_empty() {
            INSTRUCTIONS.to_owned()
        } else {
            format!("{}. {INSTRUCTIONS}", diagram.summary)
        })
        .cursor(if dragging {
            CursorIcon::Grabbing
        } else {
            CursorIcon::Grab
        })
        .on_input(InputKind::PointerDown, EventPhase::Bubble, move |event| {
            let RoutedInput::Native(InputEvent::PointerDown(pointer, PointerButton::Primary)) =
                &event.input
            else {
                return InputResponse::default();
            };
            {
                let mut state = down_state.borrow_mut();
                if event.click_count.unwrap_or(1) >= 2 {
                    state.reset();
                } else {
                    state.drag = Some(pointer.position);
                }
            }
            down_invalidate();
            InputResponse {
                stop_propagation: true,
                focus: FocusRequest::Focus,
                pointer_capture: CaptureRequest::Capture,
                ..InputResponse::handled()
            }
        })
        .on_input(InputKind::PointerMove, EventPhase::Bubble, move |event| {
            let RoutedInput::Native(InputEvent::PointerMove(pointer)) = &event.input else {
                return InputResponse::default();
            };
            if move_state.borrow_mut().drag_to(pointer.position) {
                move_invalidate();
                return InputResponse {
                    stop_propagation: true,
                    ..InputResponse::handled()
                };
            }
            InputResponse::default()
        })
        .on_input(InputKind::PointerUp, EventPhase::Bubble, move |_| {
            release();
            InputResponse {
                pointer_capture: CaptureRequest::Release,
                stop_propagation: true,
                ..InputResponse::handled()
            }
        })
        .on_input(InputKind::PointerCancel, EventPhase::Bubble, move |_| {
            cancel();
            InputResponse {
                pointer_capture: CaptureRequest::Release,
                stop_propagation: true,
                ..InputResponse::handled()
            }
        })
        .on_input(
            InputKind::Gesture,
            EventPhase::Bubble,
            crate::ui::preferences::magnify(move |_, factor| {
                pinch_state.borrow_mut().zoom_by(factor);
                pinch_invalidate();
            }),
        )
        .on_input(InputKind::Scroll, EventPhase::Bubble, move |event| {
            let RoutedInput::Native(InputEvent::Scroll { delta, .. }) = &event.input else {
                return InputResponse::default();
            };
            wheel_state
                .borrow_mut()
                .zoom_by((-delta.logical().y * WHEEL_ZOOM_PER_PIXEL).exp());
            wheel_invalidate();
            InputResponse {
                stop_propagation: true,
                ..InputResponse::handled()
            }
        })
        .on_input(InputKind::KeyDown, EventPhase::Bubble, move |event| {
            let RoutedInput::Native(InputEvent::KeyDown(key)) = &event.input else {
                return InputResponse::default();
            };
            if [Modifiers::CONTROL, Modifiers::LOGO, Modifiers::ALT]
                .into_iter()
                .any(|modifier| key.modifiers.contains(modifier))
            {
                return InputResponse::default();
            }
            if !key_state.borrow_mut().key(key.key) {
                return InputResponse::default();
            }
            key_invalidate();
            InputResponse {
                stop_propagation: true,
                ..InputResponse::handled()
            }
        });
    let mut layers = vec![viewport];
    if changed {
        let reset = changing(state, invalidate, |state| {
            state.reset();
            true
        });
        layers.push(crate::ui::media::preview::frame_button(
            theme,
            &format!("{id}-reset"),
            AssetId::TABLER_ARROW_BACK_UP,
            "Reset view",
            Space::S12,
            reset,
        ));
    }
    framed(theme, layers)
}

#[cfg(test)]
#[path = "../../../../tests/markdown/diagram/view.rs"]
mod tests;
