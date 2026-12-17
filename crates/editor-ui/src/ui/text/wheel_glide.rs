use aqua::Instant;
use std::time::Duration;

const LINE_UNIT: f32 = 16.0;
const NOTCH_LINES: f32 = 3.0;
const LINE_HEIGHT: f32 = 16.0 * std::f32::consts::GOLDEN_RATIO;
const NOTCH_DURATION: Duration = Duration::from_millis(100);
const PRECISE_DURATION: Duration = Duration::from_millis(32);
const SETTLED: f32 = 0.25;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum WheelInput {
    Notch(f32),
    Precise(f32),
}

impl WheelInput {
    #[must_use]
    pub fn classify(delta_y: f32) -> Option<Self> {
        if delta_y == 0.0 || !delta_y.is_finite() {
            return None;
        }
        let lines = delta_y / LINE_UNIT;
        Some(if lines.abs() >= 1.0 && lines.fract() == 0.0 {
            Self::Notch(lines * NOTCH_LINES * LINE_HEIGHT)
        } else {
            Self::Precise(delta_y)
        })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WheelGlide {
    motion: Option<Motion>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Motion {
    started: Instant,
    duration: Duration,
    last_frame: Option<Instant>,
    pending: f32,
    deferred: f32,
}

impl Motion {
    fn constrain(&mut self, offset: f32, max: f32) {
        let available = self.pending.clamp(-offset, max - offset);
        if available.abs() < self.pending.abs() {
            self.deferred *= available / self.pending;
            self.pending = available;
        }
    }

    fn remaining_at(self, now: Instant) -> f32 {
        let left = self.duration.saturating_sub(now - self.started);
        let fraction = left.div_duration_f32(self.duration);
        let remaining = self.deferred * fraction * fraction;
        if remaining.abs() <= SETTLED {
            0.0
        } else {
            remaining
        }
    }

    fn overlap(self, now: Instant, duration: Duration) -> (f32, Duration) {
        let remaining = self.remaining_at(now);
        let interval = now - self.started;
        let duration = if remaining == 0.0 {
            duration
        } else if interval.is_zero() {
            self.duration.min(duration)
        } else {
            interval.saturating_mul(2).clamp(PRECISE_DURATION, duration)
        };
        (remaining, duration)
    }
}

impl WheelGlide {
    #[must_use]
    pub fn distance_after(&self, input: WheelInput) -> f32 {
        let (WheelInput::Notch(delta) | WheelInput::Precise(delta)) = input;
        self.motion
            .filter(|motion| motion.pending.signum() == delta.signum())
            .map_or(delta, |motion| motion.pending + delta)
    }

    pub const fn cancel(&mut self) {
        self.motion = None;
    }

    pub fn push_down(&mut self, offset: f32, input: WheelInput, max: f32, now: Instant) {
        let (delta, immediate, duration) = match input {
            WheelInput::Notch(delta) => (delta, 0.125, NOTCH_DURATION),
            WheelInput::Precise(delta) => (delta, 0.5, PRECISE_DURATION),
        };
        self.motion = self
            .motion
            .filter(|motion| motion.pending.signum() == delta.signum());
        let max = max.max(0.0);
        let offset = offset.clamp(0.0, max);
        let pending = self.motion.map_or(0.0, |motion| motion.pending);
        let target = (offset + pending).clamp(0.0, max);
        let added = delta.clamp(-target, max - target);
        if added != 0.0 {
            let (remaining, duration) = self
                .motion
                .map_or((0.0, duration), |motion| motion.overlap(now, duration));
            self.motion = Some(Motion {
                started: now,
                duration,
                last_frame: None,
                pending: pending + added,
                deferred: added.mul_add(1.0 - immediate, remaining),
            });
        }
    }

    #[must_use]
    pub fn step_down(&mut self, offset: f32, max: f32, now: Instant) -> Option<f32> {
        let motion = self.motion.as_mut()?;
        if motion.last_frame.is_some_and(|last| now <= last) {
            return None;
        }
        let max = max.max(0.0);
        let offset = offset.clamp(0.0, max);
        motion.constrain(offset, max);
        let remaining = motion.remaining_at(now);
        let next = (offset + (motion.pending - remaining)).clamp(0.0, max);
        if remaining == 0.0 {
            self.cancel();
        } else {
            motion.last_frame = Some(now.max(motion.started));
            motion.pending -= next - offset;
        }
        ((next - offset).abs() > f32::EPSILON).then_some(next)
    }

    #[must_use]
    pub const fn active(&self) -> bool {
        self.motion.is_some()
    }
}
