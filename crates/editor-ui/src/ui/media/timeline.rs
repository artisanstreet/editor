use crate::ui::{
    carved::face::Outline,
    chrome::card::vertical,
    kit::{Space, control::focus_glow},
    progress,
    theme::{ArtisanTheme, Opacity},
};
use aqua_core::{
    BackgroundPaint, CornerRadii, CursorIcon, DisplayItem, InputEvent, Key, NamedKey,
    NumericRangeSemantics, PointerButton, PointerEvent, Rect, Role,
};
use aqua_ui::{
    controls::{Control, SliderControl, SliderRange},
    element::{Canvas, Container, Element},
    input::{EventPhase, FocusRequest, InputKind, InputResponse, RoutedInput},
    style::{Length, Style},
    tree::AccessibilityRequest,
};
use std::{rc::Rc, time::Duration};

const STEP: Duration = Duration::from_secs(5);
const THUMB: f32 = 16.0;
const INSET: f32 = THUMB / 2.0;
const TRACK: f32 = 6.0;
const HEIGHT: f32 = Space::S32.px();

#[derive(Clone, Copy)]
pub(crate) struct Drag {
    contact: u64,
    offset: f32,
    pub(crate) position: Duration,
    pub(crate) resume: bool,
}

impl Drag {
    fn start(pointer: PointerEvent, bounds: Rect, timeline: Timeline) -> Self {
        let center = timeline.share().mul_add(bounds.w - THUMB, bounds.x + INSET);
        let offset = pointer.position.x - center;
        let grip = Self {
            contact: pointer.contact,
            offset: 0.0,
            position: timeline.position,
            resume: timeline.playing,
        };
        if offset.abs() <= INSET {
            Self { offset, ..grip }
        } else {
            grip.moved(pointer, bounds, timeline.duration)
        }
    }

    fn moved(self, pointer: PointerEvent, bounds: Rect, duration: Duration) -> Self {
        let x = pointer.position.x - bounds.x - self.offset - INSET;
        let share = f64::from((x / (bounds.w - THUMB).max(1.0)).clamp(0.0, 1.0));
        let position = if share >= 1.0 {
            duration
        } else {
            let millis = (share * duration.as_secs_f64() * 1000.0).round();
            Duration::from_secs_f64(millis / 1000.0).min(duration)
        };
        Self { position, ..self }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Seek {
    Preview(Drag),
    Commit(Duration),
    Cancel,
}

#[derive(Clone, Copy)]
pub(crate) struct Timeline {
    pub(crate) position: Duration,
    pub(crate) duration: Duration,
    pub(crate) playing: bool,
}

pub(crate) fn elapsed(position: Duration, duration: Option<Duration>) -> String {
    if duration == Some(position) {
        length(position)
    } else {
        clock(position.as_secs())
    }
}

pub(crate) fn length(duration: Duration) -> String {
    clock(
        duration
            .as_secs()
            .saturating_add(u64::from(duration.subsec_nanos() != 0)),
    )
}

fn clock(seconds: u64) -> String {
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum SeekCommand {
    Back,
    Forward,
    Start,
    End,
    To(f64),
}
impl SeekCommand {
    fn of_key(key: Key) -> Option<Self> {
        match key {
            Key::Named(NamedKey::Left | NamedKey::Down) => Some(Self::Back),
            Key::Named(NamedKey::Right | NamedKey::Up) => Some(Self::Forward),
            Key::Named(NamedKey::Home) => Some(Self::Start),
            Key::Named(NamedKey::End) => Some(Self::End),
            Key::Char(_) | Key::Named(_) => None,
        }
    }
    fn of_request(request: AccessibilityRequest) -> Option<Self> {
        match request {
            AccessibilityRequest::SetValue(seconds) => {
                seconds.is_finite().then_some(Self::To(seconds))
            }
            AccessibilityRequest::Increment => Some(Self::Forward),
            AccessibilityRequest::Decrement => Some(Self::Back),
            AccessibilityRequest::ShowContextMenu => None,
        }
    }
    fn target(self, position: Duration, duration: Duration) -> Duration {
        match self {
            Self::Back => position.saturating_sub(STEP),
            Self::Forward => position.saturating_add(STEP).min(duration),
            Self::Start => Duration::ZERO,
            Self::End => duration,
            Self::To(seconds) if seconds >= duration.as_secs_f64() => duration,
            Self::To(seconds) => Duration::from_secs_f64(seconds.max(0.0)),
        }
    }
}

fn rail(theme: &ArtisanTheme, share: f32) -> Container {
    let edge = (HEIGHT - TRACK) / 2.0;
    let radius = TRACK / 2.0;
    let glass = theme.colors.text;
    let track =
        Container::new()
            .style(Style::new().absolute_at(Some(INSET), Some(edge), Some(INSET), Some(edge)))
            .child(
                Canvas::new()
                    .style(Style::new().absolute_at(Some(0.0), Some(0.0), Some(0.0), Some(0.0)))
                    .on_paint(move |bounds| {
                        let corners = CornerRadii::uniform(radius);
                        vec![
                            DisplayItem::BackdropBlurRounded {
                                bounds,
                                radius: 8.0,
                                corners,
                            },
                            DisplayItem::BackgroundPaint {
                                bounds,
                                corners,
                                background: vertical(
                                    glass.at(Opacity::EngineEdge),
                                    glass.at(Opacity::ProgressTrack),
                                ),
                            },
                        ]
                    })
                    .build(),
            )
            .children((share > 0.0).then(|| {
                progress::horizontal_fill(theme.colors.link_gradient, share * 100.0, radius)
            }))
            .build()
            .exclude_from_hit_testing();
    let white = theme.colors.white.to_reference_paint();
    let outline = (!theme.colors.mode.is_dark()).then(|| Outline::of(theme));
    let handle = Canvas::new()
        .style(Style::new().absolute_at(Some(0.0), Some(0.0), Some(0.0), Some(0.0)))
        .on_paint(move |bounds| {
            let thumb = Rect {
                x: (bounds.w - THUMB).max(0.0).mul_add(share, bounds.x),
                y: bounds.center().y - INSET,
                w: THUMB,
                h: THUMB,
            };
            let radius = 5.0;
            let mut items = vec![DisplayItem::BackgroundPaint {
                bounds: thumb,
                corners: CornerRadii::uniform(radius),
                background: BackgroundPaint::Solid(white),
            }];
            items.extend(outline.and_then(|rim| rim.item(thumb, radius)));
            items
        })
        .build()
        .exclude_from_hit_testing();
    Container::new()
        .height(HEIGHT)
        .style(Style::new().flex_grow(1.0).min_width(Length::Px(THUMB)))
        .child(track)
        .child(handle)
}

pub(crate) fn unavailable(theme: &ArtisanTheme) -> Element {
    rail(theme, 0.0).build().exclude_from_hit_testing()
}

impl Timeline {
    pub(crate) fn share(self) -> f32 {
        (self.position.as_secs_f32() / self.duration.as_secs_f32()).clamp(0.0, 1.0)
    }

    pub(crate) fn view(
        self,
        theme: &ArtisanTheme,
        key: String,
        name: &str,
        drag: impl Fn() -> Option<Drag> + 'static,
        send: impl Fn(Seek) + 'static,
    ) -> Element {
        let input = Rc::new(Input {
            timeline: self,
            drag: Rc::new(drag),
            send: Rc::new(send),
        });
        let focus = Rc::clone(&input);
        let keys = Rc::clone(&input);
        let access = Rc::clone(&input);
        let mut bar = rail(theme, self.share())
            .child(self.pointer())
            .build()
            .with_key(key)
            .role(Role::Slider)
            .aria_label(format!("Seek {name}"))
            .aria_range(NumericRangeSemantics {
                min: 0.0,
                max: self.duration.as_secs_f64(),
                value: self.position.as_secs_f64(),
                step: STEP.as_secs_f64(),
            })
            .aria_value(format!(
                "{} of {}",
                elapsed(self.position, Some(self.duration)),
                length(self.duration)
            ))
            .focusable(true)
            .focus_visible_style(focus_glow(theme).clear_focus_ring())
            .on_focus_change(move |focused| {
                if !focused {
                    focus.cancel();
                }
            })
            .on_input(InputKind::KeyDown, EventPhase::Bubble, move |event| {
                let RoutedInput::Native(InputEvent::KeyDown(key)) = &event.input else {
                    return InputResponse::default();
                };
                if let Some(command) = SeekCommand::of_key(key.key) {
                    keys.command(command);
                } else if key.key != Key::Named(NamedKey::Escape) || !keys.cancel() {
                    return InputResponse::default();
                }
                InputResponse {
                    stop_propagation: true,
                    ..InputResponse::handled()
                }
            })
            .on_accessibility_request(move |request| {
                if let Some(command) = SeekCommand::of_request(request) {
                    access.command(command);
                }
            });
        for kind in [
            InputKind::PointerDown,
            InputKind::PointerMove,
            InputKind::PointerUp,
            InputKind::PointerCancel,
            InputKind::Focus,
        ] {
            let input = Rc::clone(&input);
            bar = bar.on_input(kind, EventPhase::Bubble, move |event| {
                let RoutedInput::Native(native) = &event.input else {
                    return InputResponse::default();
                };
                input.route(native, event.bounds)
            });
        }
        bar
    }

    fn pointer(self) -> Element {
        Container::new()
            .style(Style::new().absolute_at(Some(0.0), Some(0.0), Some(0.0), Some(0.0)))
            .control(Control::Slider(SliderControl {
                range: SliderRange::new(0.0, self.duration.as_secs_f64(), 0.001),
                value: self.position.as_secs_f64(),
                on_change: None,
            }))
            .build()
            .focusable(false)
            .aria_hidden()
            .cursor(CursorIcon::Pointer)
    }
}

struct Input {
    timeline: Timeline,
    drag: Rc<dyn Fn() -> Option<Drag>>,
    send: Rc<dyn Fn(Seek)>,
}

impl Input {
    fn cancel(&self) -> bool {
        if (self.drag)().is_none() {
            return false;
        }
        (self.send)(Seek::Cancel);
        true
    }

    fn command(&self, command: SeekCommand) {
        let target = command.target(self.timeline.position, self.timeline.duration);
        (self.send)(Seek::Commit(target));
    }

    fn route(&self, event: &InputEvent, bounds: Rect) -> InputResponse {
        let mut response = InputResponse {
            stop_propagation: true,
            ..InputResponse::default()
        };
        let action = match (event, (self.drag)()) {
            (InputEvent::PointerDown(pointer, PointerButton::Primary), None) => {
                response.focus = FocusRequest::Focus;
                Seek::Preview(Drag::start(*pointer, bounds, self.timeline))
            }
            (InputEvent::PointerDown(_, PointerButton::Primary), Some(_)) => {
                return InputResponse {
                    stop_propagation: true,
                    ..InputResponse::handled()
                };
            }
            (InputEvent::PointerMove(pointer), Some(drag)) if pointer.contact == drag.contact => {
                let next = drag.moved(*pointer, bounds, self.timeline.duration);
                if next.position == drag.position {
                    return response;
                }
                Seek::Preview(next)
            }
            (InputEvent::PointerUp(pointer, PointerButton::Primary), Some(drag))
                if pointer.contact == drag.contact =>
            {
                Seek::Commit(
                    drag.moved(*pointer, bounds, self.timeline.duration)
                        .position,
                )
            }
            (InputEvent::PointerCancel { contact }, Some(drag)) if *contact == drag.contact => {
                Seek::Cancel
            }
            (InputEvent::Focused(false), Some(_)) => Seek::Cancel,
            _ => return InputResponse::default(),
        };
        (self.send)(action);
        response
    }
}
