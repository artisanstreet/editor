use std::time::Duration;
use web_time::Instant;

use aqua_core::Transform2D;
use aqua_ui::element::{Container, Element};
use aqua_ui::style::Style;
use editor_assets::AssetId;
use editor_ui::chrome::card::{POLAR_INK, SOLAR_INK};
use editor_ui::kit::IconSize;
use editor_ui::motion::MotionCurve;
use editor_ui::theme::Oklch;

use super::view::Primary;

const DURATION: Duration = Duration::from_millis(250);
const INCOMING: &str = "composer-primary-in";
const OUTGOING: &str = "composer-primary-out";
pub(crate) const SOLAR_FACE: &str = "composer-primary-solar";
pub(crate) const PROMPT: &str = "composer-prompt-settle";
const SETTLE: Duration = Duration::from_millis(250);
const SETTLE_RISE: f32 = 6.0;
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
    fn transform(self) -> Transform2D {
        let centre = EDGE.px() / 2.0;
        Transform2D::translate(-centre, -centre)
            .then(Transform2D::scale(self.scale, self.scale))
            .then(Transform2D::translate(centre, centre))
    }

    fn style(self) -> Style {
        Style::new()
            .opacity(self.opacity)
            .content_blur(self.blur)
            .transform(self.transform())
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Swap {
    previous: Primary,
    started: Instant,
    previous_level: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SwapFrame {
    pub(crate) previous: Primary,
    progress: f32,
    previous_level: f32,
}

impl SwapFrame {
    #[must_use]
    fn incoming(self) -> Layer {
        Layer::incoming(self.progress)
    }

    #[must_use]
    fn outgoing(self) -> Layer {
        Layer::incoming(self.previous_level * (1.0 - self.progress))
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
}

const fn solar(face: Option<Primary>) -> f32 {
    match face {
        Some(Primary::InterruptSteer) => 1.0,
        Some(Primary::Send | Primary::Stop | Primary::Continue) | None => 0.0,
    }
}

pub(crate) const fn ink(face: Primary) -> Oklch {
    match face {
        Primary::InterruptSteer => SOLAR_INK,
        Primary::Send | Primary::Stop | Primary::Continue => POLAR_INK,
    }
}

impl PrimarySwap {
    pub(crate) fn observe(&mut self, face: Primary, now: Instant, reduced_motion: bool) {
        let from = self.solar_level(now);
        let to = solar(Some(face));
        match self.face.replace(face) {
            Some(previous) if previous != face && !reduced_motion => {
                let previous_level = self.progress(now).map_or(1.0, |frame| frame.progress);
                self.swap = Some(Swap {
                    previous,
                    started: now,
                    previous_level,
                });
                self.tone = ((from - to).abs() > f32::EPSILON).then_some(Tone {
                    from,
                    to,
                    started: now,
                });
            }
            Some(previous) if previous != face => {
                self.swap = None;
                self.tone = None;
            }
            _ => {}
        }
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
    pub(crate) fn is_animating(&self, now: Instant) -> bool {
        self.progress(now).is_some()
            || self
                .tone
                .is_some_and(|tone| now.saturating_duration_since(tone.started) < DURATION)
    }

    #[must_use]
    pub(crate) fn progress(&self, now: Instant) -> Option<SwapFrame> {
        let swap = self.swap?;
        let elapsed = now.saturating_duration_since(swap.started);
        (elapsed < DURATION).then(|| SwapFrame {
            previous: swap.previous,
            progress: MotionCurve::EaseInOut
                .sample_f32(elapsed.as_secs_f64() / DURATION.as_secs_f64()),
            previous_level: swap.previous_level,
        })
    }

    pub(crate) fn settle(&mut self, now: Instant) -> bool {
        let moving = self.swap.is_some() || self.tone.is_some();
        if !self.is_animating(now) {
            self.swap = None;
            self.tone = None;
        }
        moving
    }
}

fn glyph(icon: AssetId, ink: Oklch, key: &'static str, layer: Layer) -> Element {
    let edge = EDGE.px();
    Container::new()
        .width(edge)
        .height(edge)
        .style(
            Style::new()
                .absolute_at(Some(0.0), Some(0.0), None, None)
                .with(&layer.style()),
        )
        .child(EDGE.glyph(icon, ink.to_reference_paint()))
        .build()
        .with_key(key)
}

#[must_use]
pub(crate) fn face(
    icon: AssetId,
    ink: Oklch,
    outgoing: Option<(AssetId, Oklch, SwapFrame)>,
) -> Element {
    let edge = EDGE.px();
    let mut stack = Container::new().width(edge).height(edge);
    let incoming = match outgoing {
        Some((previous, previous_ink, frame)) => {
            stack = stack.child(glyph(previous, previous_ink, OUTGOING, frame.outgoing()));
            frame.incoming()
        }
        None => Layer::incoming(1.0),
    };
    stack.child(glyph(icon, ink, INCOMING, incoming)).build()
}

pub(crate) fn advance(app: &mut aqua::UiApp, frame: Option<SwapFrame>, solar: f32) {
    let (incoming, outgoing) = frame.map_or_else(
        || (Layer::incoming(1.0), Layer::outgoing(1.0)),
        |frame| (frame.incoming(), frame.outgoing()),
    );
    for (key, layer) in [(INCOMING, incoming), (OUTGOING, outgoing)] {
        let hash = aqua_ui::tree::hash_key(aqua_ui::element::Key::from(key));
        let Some(node) = app.tree().sole_node_with_key(hash) else {
            continue;
        };
        let Some(mut paint) = app.tree().get(node).map(|record| record.paint().clone()) else {
            continue;
        };
        paint.opacity = Some(layer.opacity);
        paint.content_blur = Some(layer.blur);
        paint.transform = Some(layer.transform());
        app.tree_mut().set_paint(node, paint);
    }
    let hash = aqua_ui::tree::hash_key(aqua_ui::element::Key::from(SOLAR_FACE));
    if let Some(node) = app.tree().sole_node_with_key(hash)
        && let Some(mut paint) = app.tree().get(node).map(|record| record.paint().clone())
    {
        paint.opacity = Some(solar);
        app.tree_mut().set_paint(node, paint);
    }
}

#[must_use]
pub(crate) fn settle_progress(cleared: Instant, now: Instant) -> Option<f32> {
    let elapsed = now.saturating_duration_since(cleared);
    (elapsed < SETTLE)
        .then(|| MotionCurve::EaseOut.sample_f32(elapsed.as_secs_f64() / SETTLE.as_secs_f64()))
}

pub(crate) fn advance_prompt(app: &mut aqua::UiApp, progress: f32) {
    let hash = aqua_ui::tree::hash_key(aqua_ui::element::Key::from(PROMPT));
    let Some(node) = app.tree().sole_node_with_key(hash) else {
        return;
    };
    let Some(mut paint) = app.tree().get(node).map(|record| record.paint().clone()) else {
        return;
    };
    paint.opacity = Some(progress);
    paint.transform = Some(Transform2D::translate(0.0, SETTLE_RISE * (1.0 - progress)));
    app.tree_mut().set_paint(node, paint);
}

#[cfg(test)]
#[path = "../../tests/composer/swap.rs"]
mod tests;
