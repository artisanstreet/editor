#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SliderRange {
    min: f64,
    max: f64,
    step: f64,
}
impl SliderRange {
    pub(crate) fn new(min: f64, max: f64, step: Option<f64>) -> Self {
        let (min, max) = if min.is_finite() && max.is_finite() && (max - min).is_finite() {
            (min.min(max), min.max(max))
        } else {
            (0.0, 1.0)
        };
        let span = max - min;
        let fallback = if span > 0.0 {
            (span / 100.0).max(f64::MIN_POSITIVE.min(span))
        } else {
            1.0
        };
        let step = step
            .filter(|step| step.is_finite() && *step > 0.0)
            .unwrap_or(fallback);
        Self { min, max, step }
    }
    #[expect(
        clippy::float_cmp,
        reason = "the clamped ends are kept exactly, not snapped"
    )]
    fn snap(self, value: f64) -> f64 {
        let value = if value.is_finite() {
            value.clamp(self.min, self.max)
        } else {
            self.min
        };
        if value == self.min || value == self.max {
            return value;
        }
        let steps = ((value - self.min) / self.step).round();
        let snapped = steps.mul_add(self.step, self.min);
        if snapped.is_finite() {
            snapped.clamp(self.min, self.max)
        } else {
            value
        }
    }
    fn command(self, value: f64, command: SliderCommand) -> f64 {
        match command {
            SliderCommand::Start => self.min,
            SliderCommand::End => self.max,
            SliderCommand::Previous => self.snap((value - self.step).max(self.min)),
            SliderCommand::Next => self.snap((value + self.step).min(self.max)),
        }
    }
}
#[derive(Debug, Clone, Copy)]
pub enum SliderCommand {
    Start,
    End,
    Previous,
    Next,
}
impl SliderCommand {}

use std::cell::RefCell;
use std::rc::Rc;

use aqua_core::{
    BackgroundPaint, CornerRadii, DisplayItem, InputEvent, Key as InputKey, NamedKey,
    NumericRangeSemantics, Oklch as PaintColor, PointerButton, Rect, Role,
};
use aqua_ui::{
    element::{Canvas, Container, Element, Key},
    input::{CaptureRequest, EventPhase, FocusRequest, InputKind, InputResponse, RoutedInput},
    style::{LayoutStyle, Length, Style},
    tree::{AccessibilityRequest, UiCommand},
};

use super::kit::{Space, Spaced, TextRole};
use super::theme::{ArtisanTheme, Opacity};

#[derive(Debug)]
pub struct SliderState {
    range: SliderRange,
    value: f64,
    dragging: bool,
}

impl SliderState {
    pub(crate) fn new(range: SliderRange, value: f64) -> Self {
        Self {
            range,
            value: range.snap(value),
            dragging: false,
        }
    }

    pub(crate) fn value(&self) -> f64 {
        self.value
    }

    pub(crate) fn reset(&mut self, range: SliderRange, value: f64) {
        self.range = range;
        self.value = range.snap(value);
        self.dragging = false;
    }

    fn set(&mut self, value: f64) -> bool {
        let value = self.range.snap(value);
        if self.value.to_bits() == value.to_bits() {
            return false;
        }
        self.value = value;
        true
    }

    fn seek(&mut self, x: f32, bounds: Rect) -> bool {
        if bounds.w <= 0.0 {
            return false;
        }
        let t = ((x - bounds.x) / bounds.w).clamp(0.0, 1.0);
        self.set(f64::mul_add(
            f64::from(t),
            self.range.max - self.range.min,
            self.range.min,
        ))
    }

    #[expect(
        clippy::cast_possible_truncation,
        reason = "the fraction is clamped to 0..=1"
    )]
    fn fraction(&self) -> f32 {
        let span = self.range.max - self.range.min;
        if span.abs() < f64::EPSILON {
            0.0
        } else {
            ((self.value - self.range.min) / span).clamp(0.0, 1.0) as f32
        }
    }
}

pub(crate) struct Slider {
    id: Key,
    theme: ArtisanTheme,
    label: String,
    readout: String,
    state: Rc<RefCell<SliderState>>,
    disabled: bool,
    on_change: Option<Rc<dyn Fn(f64)>>,
}

impl Slider {
    #[expect(
        clippy::large_types_passed_by_value,
        reason = "the slider stores this theme copy and paints from it when built"
    )]
    pub(crate) fn new(
        id: impl Into<Key>,
        theme: ArtisanTheme,
        label: impl Into<String>,
        readout: impl Into<String>,
        state: Rc<RefCell<SliderState>>,
    ) -> Self {
        Self {
            id: id.into(),
            theme,
            label: label.into(),
            readout: readout.into(),
            state,
            disabled: false,
            on_change: None,
        }
    }

    pub(crate) fn on_change(mut self, handler: impl Fn(f64) + 'static) -> Self {
        self.on_change = Some(Rc::new(handler));
        self
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one slider build: track, thumb, drag and keyboard semantics"
    )]
    pub(crate) fn build(self) -> Element {
        let theme = self.theme;
        let accent = theme.colors.amber.solid.to_reference_paint();
        let range = {
            let state = self.state.borrow();
            NumericRangeSemantics {
                min: state.range.min,
                max: state.range.max,
                value: state.value,
                step: state.range.step,
            }
        };
        let state = Rc::clone(&self.state);
        let layout = LayoutStyle {
            height: aqua_ui::style::Extent::Length(Length::Px(20.0)),
            min_width: Length::Px(80.0),
            flex_grow: 1.0,
            ..LayoutStyle::default()
        };
        let mut track = Canvas::new()
            .style(layout.clone())
            .radius(super::kit::Radius::Field.px())
            .border((1.0, PaintColor::TRANSPARENT))
            .on_paint(move |bounds| {
                let fraction = state.borrow().fraction();
                let bar = |x: f32, width: f32, fill| DisplayItem::BackgroundPaint {
                    bounds: Rect {
                        x,
                        y: bounds.y + 9.0,
                        w: width,
                        h: 2.0,
                    },
                    corners: CornerRadii::uniform(1.0),
                    background: BackgroundPaint::Solid(fill),
                };
                let thumb_bounds = Rect {
                    x: bounds.w.mul_add(fraction, bounds.x) - 6.0,
                    y: bounds.y + 4.0,
                    w: 12.0,
                    h: 12.0,
                };
                let mut items = vec![
                    bar(bounds.x, bounds.w, theme.colors.line.to_reference_paint()),
                    bar(bounds.x, bounds.w * fraction, accent),
                    DisplayItem::BackgroundPaint {
                        bounds: thumb_bounds,
                        corners: CornerRadii::uniform(6.0),
                        background: BackgroundPaint::Solid(
                            theme.colors.background.to_reference_paint(),
                        ),
                    },
                ];
                let outline =
                    super::carved::face::Outline::of(&theme).with_rim(theme.colors.amber.solid);
                items.extend(outline.item(thumb_bounds, 6.0));
                items
            })
            .build()
            .with_key(self.id)
            .role(Role::Slider)
            .aria_label(self.label.clone())
            .aria_value(self.readout.clone())
            .aria_range(range)
            .disabled(self.disabled)
            .focusable(!self.disabled);
        if self.disabled {
            self.state.borrow_mut().dragging = false;
            track = track.style(Style::new().opacity(Opacity::Disabled.alpha()));
        }
        if !self.disabled {
            let focus = Style::new().clear_focus_ring().hsla_shadows(vec![
                aqua_ui::style::HslaShadowLayer {
                    dx: 0.0,
                    dy: 0.0,
                    blur: 0.0,
                    spread: theme.interaction.focus_ring_width,
                    inset: false,
                    color: theme
                        .colors
                        .ring
                        .at(Opacity::FocusRing)
                        .to_reference_paint(),
                },
            ]);
            track = track
                .cursor(aqua_core::CursorIcon::EwResize)
                .focus_visible_style(focus);
            let state = Rc::clone(&self.state);
            let change = self.on_change.clone();
            let next_layout = layout.clone();
            track = track.on_input(InputKind::PointerDown, EventPhase::Bubble, move |event| {
                let RoutedInput::Native(InputEvent::PointerDown(pointer, PointerButton::Primary)) =
                    &event.input
                else {
                    return InputResponse::default();
                };
                let mut state = state.borrow_mut();
                state.dragging = true;
                let changed = state
                    .seek(pointer.position.x, event.bounds)
                    .then_some(state.value);
                drop(state);
                if let (Some(value), Some(change)) = (changed, &change) {
                    change(value);
                }
                InputResponse {
                    pointer_capture: CaptureRequest::Capture,
                    focus: FocusRequest::Focus,
                    commands: vec![UiCommand::SetStyle {
                        node: event.current_target,
                        style: next_layout.clone(),
                    }],
                    ..InputResponse::handled()
                }
            });
            let state = Rc::clone(&self.state);
            let change = self.on_change.clone();
            let next_layout = layout.clone();
            track = track.on_input(InputKind::PointerMove, EventPhase::Bubble, move |event| {
                let RoutedInput::Native(InputEvent::PointerMove(pointer)) = &event.input else {
                    return InputResponse::default();
                };
                let mut state = state.borrow_mut();
                if !state.dragging {
                    return InputResponse::default();
                }
                let changed = state
                    .seek(pointer.position.x, event.bounds)
                    .then_some(state.value);
                drop(state);
                if let (Some(value), Some(change)) = (changed, &change) {
                    change(value);
                }
                InputResponse {
                    commands: vec![UiCommand::SetStyle {
                        node: event.current_target,
                        style: next_layout.clone(),
                    }],
                    ..InputResponse::handled()
                }
            });
            let state = Rc::clone(&self.state);
            track = track.on_input(InputKind::PointerUp, EventPhase::Bubble, move |_| {
                state.borrow_mut().dragging = false;
                InputResponse {
                    pointer_capture: CaptureRequest::Release,
                    ..InputResponse::handled()
                }
            });
            let state = Rc::clone(&self.state);
            track = track.on_input(InputKind::PointerCancel, EventPhase::Bubble, move |_| {
                state.borrow_mut().dragging = false;
                InputResponse::default()
            });
            let state = Rc::clone(&self.state);
            let change = self.on_change.clone();
            track = track.on_accessibility_request(move |request| {
                let mut state = state.borrow_mut();
                let value = match request {
                    AccessibilityRequest::SetValue(value) => value,
                    AccessibilityRequest::Increment => {
                        state.range.command(state.value, SliderCommand::Next)
                    }
                    AccessibilityRequest::Decrement => {
                        state.range.command(state.value, SliderCommand::Previous)
                    }
                    AccessibilityRequest::ShowContextMenu => return,
                };
                let changed = state.set(value).then_some(state.value);
                drop(state);
                if let (Some(value), Some(change)) = (changed, &change) {
                    change(value);
                }
            });
            let state = Rc::clone(&self.state);
            let change = self.on_change;
            track = track.on_input(InputKind::KeyDown, EventPhase::Bubble, move |event| {
                let RoutedInput::Native(InputEvent::KeyDown(key)) = &event.input else {
                    return InputResponse::default();
                };
                let command = match key.key {
                    InputKey::Named(NamedKey::Home) => SliderCommand::Start,
                    InputKey::Named(NamedKey::End) => SliderCommand::End,
                    InputKey::Named(NamedKey::Left | NamedKey::Down) => SliderCommand::Previous,
                    InputKey::Named(NamedKey::Right | NamedKey::Up) => SliderCommand::Next,
                    InputKey::Char(_) | InputKey::Named(_) => return InputResponse::default(),
                };
                let mut state = state.borrow_mut();
                let value = state.range.command(state.value, command);
                let changed = state.set(value).then_some(state.value);
                drop(state);
                if let (Some(value), Some(change)) = (changed, &change) {
                    change(value);
                }
                InputResponse {
                    stop_propagation: true,
                    commands: vec![UiCommand::SetStyle {
                        node: event.current_target,
                        style: layout.clone(),
                    }],
                    ..InputResponse::handled()
                }
            });
        }
        let caption = |words: String, color: super::theme::Oklch| {
            TextRole::Caption
                .text(&theme, words)
                .hsl_color(color.to_reference_text_color())
        };
        let label = caption(self.label, theme.colors.text_muted)
            .style(
                Style::new()
                    .max_width(Length::Px(160.0))
                    .flex_shrink(0.0)
                    .text_wrap(false),
            )
            .build();
        let readout = caption(self.readout, theme.colors.text)
            .style(Style::new().flex_shrink(0.0).text_wrap(false))
            .build();
        Container::new()
            .spaced(Space::S12)
            .style(Style::new().align(aqua_ui::AlignItems::CENTER))
            .width(Length::Pct(100.0))
            .child(label)
            .child(track)
            .child(readout)
            .build()
    }
}

#[cfg(test)]
#[path = "../../tests/ui/slider.rs"]
mod tests;
