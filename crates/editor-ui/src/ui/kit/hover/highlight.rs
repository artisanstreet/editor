use aqua_core::{Rect, Transform2D};
use std::time::Duration;
use web_time::Instant;

const ENTER: Duration = Duration::from_millis(230);
const LEAVE: Duration = Duration::from_millis(130);

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Pose {
    pub(super) opacity: f32,
    x: f32,
    y: f32,
}

impl Pose {
    pub(super) const FULL: Self = Self {
        opacity: 1.0,
        x: 1.0,
        y: 1.0,
    };
    const FADED: Self = Self {
        opacity: 0.0,
        x: 0.988,
        y: 0.91,
    };

    fn opening(t: f32) -> Self {
        let stretch = (1.0 - t).powi(2) * 2.65_f32.mul_add(t, -1.0);
        Self {
            opacity: ease_out((t / 0.7).min(1.0)),
            x: 0.041_f32.mul_add(stretch, 1.0),
            y: 0.34_f32.mul_add(stretch, 1.0),
        }
    }

    fn towards(self, target: Self, t: f32) -> Self {
        let progress = ease_out(t);
        let mix = |from: f32, to: f32| (to - from).mul_add(progress, from);
        Self {
            opacity: mix(self.opacity, target.opacity),
            x: mix(self.x, target.x),
            y: mix(self.y, target.y),
        }
    }

    pub(super) fn transform(self, bounds: Rect) -> Transform2D {
        let center = bounds.center();
        Transform2D::scale(self.x, self.y).then(Transform2D::translate(
            (1.0 - self.x) * center.x,
            (1.0 - self.y) * center.y,
        ))
    }
}

fn ease_out(t: f32) -> f32 {
    1.0 - (1.0 - t).powi(3)
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Run {
    start: Instant,
    duration: Duration,
    from: Pose,
}

impl Run {
    fn progress(self, now: Instant) -> f32 {
        (now.saturating_duration_since(self.start).as_secs_f32() / self.duration.as_secs_f32())
            .min(1.0)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Phase {
    #[default]
    Rest,
    Opening(Instant),
    Resuming(Run),
    Lit,
    Leaving(Run),
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Highlight {
    phase: Phase,
    pub(super) visible: Option<Pose>,
}

impl Highlight {
    fn pose(self, now: Instant) -> Pose {
        match self.phase {
            Phase::Rest => Pose::opening(0.0),
            Phase::Opening(start) => {
                let elapsed = now.saturating_duration_since(start).min(ENTER);
                Pose::opening(elapsed.as_secs_f32() / ENTER.as_secs_f32())
            }
            Phase::Resuming(run) => run.from.towards(Pose::FULL, run.progress(now)),
            Phase::Lit => Pose::FULL,
            Phase::Leaving(run) => run.from.towards(Pose::FADED, run.progress(now)),
        }
    }

    #[must_use]
    pub fn paint(self, now: Instant, bounds: Rect) -> (f32, Transform2D) {
        let pose = self.pose(now);
        (pose.opacity, pose.transform(bounds))
    }

    #[must_use]
    pub fn opacity(self, now: Instant) -> f32 {
        self.pose(now).opacity
    }

    #[must_use]
    pub fn scale(self, now: Instant) -> f32 {
        self.pose(now).y
    }

    #[must_use]
    pub const fn lit(self) -> bool {
        matches!(
            self.phase,
            Phase::Opening(_) | Phase::Resuming(_) | Phase::Lit
        )
    }

    #[must_use]
    pub fn light(self, on: bool, now: Instant, reduced: bool) -> Self {
        if reduced {
            return if on {
                Self {
                    phase: Phase::Lit,
                    visible: Some(Pose::FULL),
                }
            } else {
                Self::default()
            };
        }
        if self.lit() == on {
            return self;
        }
        let from = match (self.phase, self.visible) {
            (Phase::Leaving(_), Some(shown)) => shown,
            _ => self.pose(now),
        };
        let phase = match (on, from.opacity > 0.0) {
            (true, false) => Phase::Opening(now),
            (true, true) => Phase::Resuming(Run {
                start: now,
                duration: ENTER.mul_f32((1.0 - from.opacity).max(0.25)),
                from,
            }),
            (false, true) => Phase::Leaving(Run {
                start: now,
                duration: LEAVE.mul_f32(from.opacity.max(0.25)),
                from,
            }),
            (false, false) => Phase::Rest,
        };
        Self { phase, ..self }
    }

    #[must_use]
    pub fn settle(self, now: Instant) -> Self {
        let phase = match self.phase {
            Phase::Opening(start) if now.saturating_duration_since(start) >= ENTER => Phase::Lit,
            Phase::Resuming(run) if run.progress(now) >= 1.0 => Phase::Lit,
            Phase::Leaving(run) if run.progress(now) >= 1.0 => Phase::Rest,
            Phase::Rest
            | Phase::Opening(_)
            | Phase::Resuming(_)
            | Phase::Lit
            | Phase::Leaving(_) => self.phase,
        };
        let pose = self.pose(now);
        Self {
            phase,
            visible: (pose.opacity > 0.0).then_some(pose),
        }
    }

    #[must_use]
    pub const fn running(self) -> bool {
        matches!(
            self.phase,
            Phase::Opening(_) | Phase::Resuming(_) | Phase::Leaving(_)
        )
    }
}
