use std::time::Duration;

#[cfg(test)]
use super::motion::MotionCurve;
use aqua_core::Point;

#[cfg(test)]
const DURATION: Duration = Duration::from_millis(780);
#[cfg(test)]
const APPROACH: f64 = 0.22;
#[cfg(test)]
const FADE: f64 = 0.18;
#[cfg(test)]
const GLUE_START: f64 = 0.2;
#[cfg(test)]
const GLUE: f64 = 0.55;
#[cfg(test)]
const CURL_START: f64 = 0.5;
#[cfg(test)]
const CURL: f64 = 0.45;
#[cfg(test)]
const PRESS_START: f64 = 0.72;
#[cfg(test)]
const OFFSET_X: f32 = 20.0;
#[cfg(test)]
const OFFSET_Y: f32 = 16.0;
#[cfg(test)]
const LIFT_SCALE: f32 = 0.04;
#[cfg(test)]
const PRESS_SCALE: f32 = 0.006;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StickerFrame {
    opacity: f32,
    shift: Point,
    scale: f32,
    glue: f32,
    curl: f32,
}

#[cfg(test)]
impl StickerFrame {
    #[must_use]
    fn at(elapsed: Duration) -> Self {
        let t = elapsed.as_secs_f64() / DURATION.as_secs_f64();
        let approach = MotionCurve::SmoothOut.sample_f32(t / APPROACH);
        let glue = minimum_jerk(((t - GLUE_START) / GLUE).clamp(0.0, 1.0));
        let curl = 1.0 - MotionCurve::SmoothOut.sample_f32((t - CURL_START) / CURL);
        let press = ((t - PRESS_START) / (1.0 - PRESS_START)).clamp(0.0, 1.0);
        #[expect(clippy::cast_possible_truncation, reason = "a sine is in -1..=1")]
        let press = (press * std::f64::consts::PI).sin() as f32 * PRESS_SCALE;
        Self {
            opacity: MotionCurve::EaseOut.sample_f32(t / FADE),
            shift: Point::new(OFFSET_X * (1.0 - approach), -OFFSET_Y * (1.0 - approach)),
            scale: LIFT_SCALE.mul_add(1.0 - approach, 1.0) - press,
            glue,
            curl,
        }
    }
}

#[cfg(test)]
#[expect(
    clippy::cast_possible_truncation,
    reason = "the normalized sweep is in 0..=1"
)]
fn minimum_jerk(progress: f64) -> f32 {
    let t = progress.powf(0.84);
    (t.powi(3) * (t.mul_add(t.mul_add(6.0, -15.0), 10.0))) as f32
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sticker {
    elapsed: Duration,
}

#[cfg(test)]
#[path = "../../tests/ui/sticker.rs"]
mod tests;
