use std::{sync::Arc, time::Duration};
use web_time::Instant;

use aqua_core::{
    BackgroundPaint, DisplayItem, Point, Transform2D,
    vector::{LineCap, LineJoin, PathCommand, PathPaint, VectorPath},
};
use aqua_ui::element::{Canvas, Container, Element};
use aqua_ui::style::Style;
use editor_ui::chrome::card::{POLAR_INK, SOLAR_INK};
use editor_ui::kit::IconSize;
use editor_ui::motion::MotionCurve;
use editor_ui::theme::Oklch;

use super::view::{Primary, primary_icon};

const DURATION: Duration = Duration::from_millis(250);
const SEND_FEEDBACK: Duration = Duration::from_millis(330);
const INCOMING: &str = "composer-primary-in";
const OUTGOING: &str = "composer-primary-out";
pub(crate) const POLAR_FACE: &str = "composer-primary-polar";
pub(crate) const SOLAR_FACE: &str = "composer-primary-solar";
const BLUR: f32 = 2.0;
const SHRINK: f32 = 0.25;
const EDGE: IconSize = IconSize::Md;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layer {
    opacity: f32,
    scale: f32,
    blur: f32,
}

impl Layer {
    #[must_use]
    fn incoming(progress: f32) -> Self {
        Self {
            opacity: progress,
            scale: SHRINK.mul_add(progress, 1.0 - SHRINK),
            blur: BLUR * (1.0 - progress),
        }
    }

    #[must_use]
    fn outgoing(progress: f32) -> Self {
        Self::incoming(1.0 - progress)
    }

    #[must_use]
    fn transform(self, angle: f32) -> Transform2D {
        let centre = EDGE.px() / 2.0;
        let (sin, cos) = angle.sin_cos();
        Transform2D::translate(-centre, -centre)
            .then(Transform2D {
                a: self.scale * cos,
                b: self.scale * sin,
                c: -self.scale * sin,
                d: self.scale * cos,
                tx: 0.0,
                ty: 0.0,
            })
            .then(Transform2D::translate(centre, centre))
    }

    fn style(self, angle: f32) -> Style {
        Style::new()
            .opacity(self.opacity)
            .content_blur(self.blur)
            .transform(self.transform(angle))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Swap {
    previous: Primary,
    started: Instant,
    previous_level: f32,
    incoming_level: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SwapFrame {
    previous: Primary,
    progress: f32,
    previous_level: f32,
    incoming_level: f32,
    sending_swap: bool,
}

impl SwapFrame {
    #[must_use]
    fn incoming(self) -> Layer {
        self.layer((1.0 - self.incoming_level).mul_add(self.progress, self.incoming_level))
    }

    #[must_use]
    fn outgoing(self) -> Layer {
        self.layer(self.previous_level * (1.0 - self.progress))
    }

    fn layer(self, opacity: f32) -> Layer {
        let layer = Layer::incoming(opacity);
        if self.sending_swap {
            Layer {
                scale: 0.75f32.mul_add(opacity, 0.25),
                ..layer
            }
        } else {
            layer
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Tone {
    from: f32,
    to: f32,
    started: Instant,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PrimarySwap {
    face: Option<Primary>,
    swap: Option<Swap>,
    tone: Option<Tone>,
    spin_started: Option<Instant>,
    feedback: SendFeedback,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum SendFeedback {
    #[default]
    Idle,
    Submitted,
    PresentingUntil(Instant),
}

const fn solar(face: Option<Primary>) -> f32 {
    match face {
        Some(Primary::InterruptSteer) => 1.0,
        Some(Primary::Send | Primary::Sending | Primary::Stop | Primary::Continue) | None => 0.0,
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Faces {
    pub(crate) polar: f32,
    pub(crate) solar: f32,
}

impl Faces {
    #[must_use]
    pub(crate) fn at(solar: f32) -> Self {
        let polar = if solar < 1.0 { 1.0 } else { 0.0 };
        Self { polar, solar }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tool {
    Stash,
    Voice,
    Queue,
}

impl Tool {
    const ALL: [Self; 3] = [Self::Stash, Self::Voice, Self::Queue];

    const fn polar_key(self) -> &'static str {
        match self {
            Self::Stash => "composer-stash-polar",
            Self::Voice => "composer-voice-polar",
            Self::Queue => "composer-queue-polar",
        }
    }

    const fn solar_key(self) -> &'static str {
        match self {
            Self::Stash => "composer-stash-solar",
            Self::Voice => "composer-voice-solar",
            Self::Queue => "composer-queue-solar",
        }
    }
}

pub(crate) fn tool_glyph(tool: Tool, faces: Faces, icon: editor_assets::AssetId) -> Element {
    let edge = EDGE.px();
    let layer = |ink: Oklch, opacity: f32, key: &'static str| {
        Container::new()
            .width(edge)
            .height(edge)
            .style(
                Style::new()
                    .absolute_at(Some(0.0), Some(0.0), None, None)
                    .opacity(opacity),
            )
            .child(EDGE.glyph(icon, ink.to_reference_paint()))
            .build()
            .with_key(key)
    };
    Container::new()
        .width(edge)
        .height(edge)
        .child(layer(POLAR_INK, faces.polar, tool.polar_key()))
        .child(layer(SOLAR_INK, faces.solar, tool.solar_key()))
        .build()
}

const fn ink(face: Primary) -> Oklch {
    match face {
        Primary::InterruptSteer => SOLAR_INK,
        Primary::Send | Primary::Sending | Primary::Stop | Primary::Continue => POLAR_INK,
    }
}

impl PrimarySwap {
    pub(crate) fn submitted(&mut self) {
        self.feedback = SendFeedback::Submitted;
    }

    pub(crate) fn feedback_elapsed(&self, now: Instant) -> bool {
        matches!(self.feedback, SendFeedback::PresentingUntil(until) if now >= until)
    }

    pub(crate) fn observe(&mut self, face: Primary, now: Instant, reduced_motion: bool) -> Primary {
        self.feedback = match self.feedback {
            SendFeedback::Submitted => SendFeedback::PresentingUntil(now + SEND_FEEDBACK),
            SendFeedback::PresentingUntil(_) if self.feedback_elapsed(now) => SendFeedback::Idle,
            feedback @ (SendFeedback::Idle | SendFeedback::PresentingUntil(_)) => feedback,
        };
        let face = if self.feedback == SendFeedback::Idle {
            face
        } else {
            Primary::Sending
        };
        if reduced_motion {
            self.face = Some(face);
            self.swap = None;
            self.tone = None;
            self.spin_started = None;
            return face;
        }
        if face == Primary::Sending {
            self.spin_started.get_or_insert(now);
        }
        let from = self.solar_level(now);
        let to = solar(Some(face));
        let active = self.progress(now);
        match self.face.replace(face) {
            Some(previous) if previous != face => {
                let previous_level = active.map_or(1.0, |frame| frame.incoming().opacity);
                let incoming_level = active
                    .filter(|frame| frame.previous == face)
                    .map_or(0.0, |frame| frame.outgoing().opacity);
                self.swap = Some(Swap {
                    previous,
                    started: now,
                    previous_level,
                    incoming_level,
                });
                self.tone = ((from - to).abs() > f32::EPSILON).then_some(Tone {
                    from,
                    to,
                    started: now,
                });
            }
            _ => {}
        }
        face
    }

    #[must_use]
    pub(crate) fn solar_level(&self, now: Instant) -> f32 {
        let Some(tone) = self.tone else {
            return solar(self.face);
        };
        let elapsed = now.saturating_duration_since(tone.started);
        if elapsed < DURATION {
            let eased =
                MotionCurve::EaseInOut.sample_f32(elapsed.as_secs_f64() / DURATION.as_secs_f64());
            (tone.to - tone.from).mul_add(eased, tone.from)
        } else {
            tone.to
        }
    }

    #[must_use]
    fn is_animating(&self, now: Instant) -> bool {
        self.progress(now).is_some()
            || self
                .tone
                .is_some_and(|tone| now.saturating_duration_since(tone.started) < DURATION)
    }

    #[must_use]
    pub(crate) fn needs_frame(&self, now: Instant) -> bool {
        self.is_animating(now)
            || (self.face == Some(Primary::Sending) && self.spin_started.is_some())
            || self.feedback != SendFeedback::Idle
    }

    fn angle(&self, face: Option<Primary>, now: Instant) -> f32 {
        match (face, self.spin_started) {
            (Some(Primary::Sending), Some(start)) => {
                now.saturating_duration_since(start).as_secs_f32().fract() * std::f32::consts::TAU
            }
            _ => 0.0,
        }
    }

    #[must_use]
    fn progress(&self, now: Instant) -> Option<SwapFrame> {
        let swap = self.swap?;
        let elapsed = now.saturating_duration_since(swap.started);
        (elapsed < DURATION).then(|| SwapFrame {
            previous: swap.previous,
            progress: MotionCurve::EaseInOut
                .sample_f32(elapsed.as_secs_f64() / DURATION.as_secs_f64()),
            previous_level: swap.previous_level,
            incoming_level: swap.incoming_level,
            sending_swap: swap.previous == Primary::Sending || self.face == Some(Primary::Sending),
        })
    }

    pub(crate) fn settle(&mut self, now: Instant) -> bool {
        let moving = self.swap.is_some() || self.tone.is_some();
        if !self.is_animating(now) {
            self.swap = None;
            self.tone = None;
            if self.face != Some(Primary::Sending) {
                self.spin_started = None;
            }
        }
        moving
    }
}

fn spinner_glyph(ink: Oklch, elapsed: Duration) -> Element {
    let size = IconSize::Md.px();
    let start = (elapsed.as_secs_f32().fract() - 0.25) * std::f32::consts::TAU;
    let color = ink.to_reference_paint();
    Canvas::new()
        .width(size)
        .height(size)
        .on_paint(move |bounds| {
            let center = size * 0.5;
            let radius = center - 1.5;
            let point = |angle: f32| {
                Point::new(
                    angle.cos().mul_add(radius, center),
                    angle.sin().mul_add(radius, center),
                )
            };
            vec![DisplayItem::VectorPath {
                transformed_window_logical_bounds: bounds,
                path: Arc::new(VectorPath {
                    commands_local: vec![
                        PathCommand::Move(point(start)),
                        PathCommand::Arc {
                            radii: Point::new(radius, radius),
                            rotation_radians: 0.0,
                            large: true,
                            sweep: true,
                            to: point(0.75f32.mul_add(std::f32::consts::TAU, start)),
                        },
                    ],
                    origin_window_logical: bounds.origin(),
                    element_transform: Transform2D::IDENTITY,
                    style: PathPaint::Stroke {
                        width: 1.5,
                        cap: LineCap::Round,
                        join: LineJoin::Round,
                        dash: Vec::new(),
                        dash_offset: 0.0,
                    },
                    background: BackgroundPaint::Solid(color),
                }),
            }]
        })
        .build()
        .exclude_from_hit_testing()
}

fn glyph(face: Primary, key: &'static str, layer: Layer, angle: f32) -> Element {
    let edge = EDGE.px();
    let ink = ink(face);
    let icon = match face {
        Primary::Sending => spinner_glyph(ink, Duration::ZERO),
        Primary::Send | Primary::InterruptSteer | Primary::Stop | Primary::Continue => {
            EDGE.glyph(primary_icon(face), ink.to_reference_paint())
        }
    };
    Container::new()
        .width(edge)
        .height(edge)
        .style(
            Style::new()
                .absolute_at(Some(0.0), Some(0.0), None, None)
                .with(&layer.style(angle)),
        )
        .child(icon)
        .build()
        .with_key(key)
}

#[must_use]
pub(crate) fn face(face: Primary, swap: PrimarySwap, now: Instant) -> Element {
    let edge = EDGE.px();
    let mut stack = Container::new().width(edge).height(edge);
    let incoming = match swap.progress(now) {
        Some(frame) => {
            stack = stack.child(glyph(
                frame.previous,
                OUTGOING,
                frame.outgoing(),
                swap.angle(Some(frame.previous), now),
            ));
            frame.incoming()
        }
        None => Layer::incoming(1.0),
    };
    stack
        .child(glyph(face, INCOMING, incoming, swap.angle(Some(face), now)))
        .build()
}

pub(crate) fn advance(app: &mut aqua::UiApp, swap: PrimarySwap, now: Instant) {
    let frame = swap.progress(now);
    let (incoming, outgoing) = frame.map_or_else(
        || (Layer::incoming(1.0), Layer::outgoing(1.0)),
        |frame| (frame.incoming(), frame.outgoing()),
    );
    for (key, layer, face) in [
        (INCOMING, incoming, swap.face),
        (OUTGOING, outgoing, frame.map(|frame| frame.previous)),
    ] {
        let hash = aqua_ui::tree::hash_key(aqua_ui::element::Key::from(key));
        let Some(node) = app.tree().sole_node_with_key(hash) else {
            continue;
        };
        let Some(mut paint) = app.tree().get(node).map(|record| record.paint().clone()) else {
            continue;
        };
        paint.opacity = Some(layer.opacity);
        paint.content_blur = Some(layer.blur);
        paint.transform = Some(layer.transform(swap.angle(face, now)));
        app.tree_mut().set_paint(node, paint);
    }
    let faces = Faces::at(swap.solar_level(now));
    let tools = Tool::ALL.into_iter().flat_map(|tool| {
        [
            (tool.polar_key(), faces.polar),
            (tool.solar_key(), faces.solar),
        ]
    });
    for (key, opacity) in [(POLAR_FACE, faces.polar), (SOLAR_FACE, faces.solar)]
        .into_iter()
        .chain(tools)
    {
        let hash = aqua_ui::tree::hash_key(aqua_ui::element::Key::from(key));
        if let Some(node) = app.tree().sole_node_with_key(hash)
            && let Some(mut paint) = app.tree().get(node).map(|record| record.paint().clone())
        {
            paint.opacity = Some(opacity);
            app.tree_mut().set_paint(node, paint);
        }
    }
}

#[cfg(test)]
#[path = "../../tests/composer/swap.rs"]
mod tests;
