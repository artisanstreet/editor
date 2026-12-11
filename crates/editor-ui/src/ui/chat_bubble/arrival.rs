use super::{MESSAGE_TAIL_HEIGHT, SegmentPosition};
use aqua_core::{Rect, Transform2D};
use aqua_ui::motion::{SpringParams, SpringSegment};
use aqua_ui::style::Style;
use std::time::Duration;

const LIFT: f32 = 68.0;
const WIDTH_CHANGE: f32 = 14.0;
const HEIGHT_CHANGE: f32 = 8.0;

#[derive(Clone, Copy, Debug)]
pub struct MessageArrival {
    remaining_growth: f32,
    lift: f32,
}

impl MessageArrival {
    pub const DURATION: Duration = Duration::from_millis(620);

    #[must_use]
    pub fn at(elapsed: Duration) -> Option<Self> {
        if elapsed >= Self::DURATION {
            return None;
        }
        let seconds = elapsed.as_secs_f64();
        Some(Self {
            remaining_growth: 1.0 - expansion(0.43, 0.34, seconds),
            lift: expansion(0.48, 0.30, seconds),
        })
    }

    pub(super) fn bounds(self, rest: Rect, position: SegmentPosition) -> Rect {
        let width = WIDTH_CHANGE.mul_add(-self.remaining_growth, rest.w);
        let height = rest.h - self.height_change(position);
        let remaining_lift = 1.0 - self.lift;
        let right = MESSAGE_TAIL_HEIGHT.mul_add(remaining_lift, rest.right());
        let bottom = LIFT.mul_add(remaining_lift, rest.bottom());
        Rect::from_edges(right - width, bottom - height, right, bottom)
    }

    pub(super) fn content_style(self, position: SegmentPosition) -> Style {
        let horizontal_center = WIDTH_CHANGE * self.remaining_growth * 0.5;
        let vertical_center = self.height_change(position) * 0.5;
        let remaining_lift = 1.0 - self.lift;
        Style::new().transform(Transform2D::translate(
            MESSAGE_TAIL_HEIGHT.mul_add(remaining_lift, horizontal_center),
            LIFT.mul_add(remaining_lift, vertical_center),
        ))
    }

    fn height_change(self, position: SegmentPosition) -> f32 {
        match position {
            SegmentPosition::Single => HEIGHT_CHANGE * self.remaining_growth,
            SegmentPosition::Head | SegmentPosition::Body | SegmentPosition::Tail => 0.0,
        }
    }
}

fn expansion(period: f32, bounce: f32, seconds: f64) -> f32 {
    SpringSegment {
        t0: 0.0,
        x0: 0.0,
        v0: 2.5,
        target: 1.0,
    }
    .sample(SpringParams::from_duration_bounce(period, bounce), seconds)
    .0
}
