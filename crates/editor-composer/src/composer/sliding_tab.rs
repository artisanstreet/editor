use std::time::Instant;

use editor_ui::motion::{MotionDuration, smooth_out};

#[derive(Clone, Copy, Debug, PartialEq)]
struct Slide {
    from: f32,
    started: Instant,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SlidingTab {
    top: f32,
    target: f32,
    height: f32,
    slide: Option<Slide>,
}

impl SlidingTab {
    #[must_use]
    pub const fn new(top: f32, height: f32) -> Self {
        Self {
            top,
            target: top,
            height,
            slide: None,
        }
    }

    pub fn aim(&mut self, target: f32, now: Instant) {
        if (target - self.target).abs() > f32::EPSILON {
            self.target = target;
            self.slide = Some(Slide {
                from: self.top,
                started: now,
            });
        }
    }

    fn snap(&mut self) {
        self.top = self.target;
        self.slide = None;
    }

    #[must_use]
    pub const fn settled(&self) -> bool {
        self.slide.is_none()
    }

    #[must_use]
    pub fn span(&self) -> (f32, f32) {
        (self.top, self.top + self.height)
    }

    pub fn advance(&mut self, now: Instant) {
        let Some(Slide { from, started }) = self.slide else {
            return;
        };
        let progress = now.saturating_duration_since(started).as_secs_f32()
            / MotionDuration::Fast.as_duration().as_secs_f32();
        if progress >= 1.0 {
            self.snap();
        } else {
            self.top = (self.target - from).mul_add(smooth_out(progress), from);
        }
    }
}
