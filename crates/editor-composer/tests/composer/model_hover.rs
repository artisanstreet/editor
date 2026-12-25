use super::{AIMED_DWELL, DWELL, ModelHover, ModelTarget};
use aqua_core::{Point, Rect};
use artisan_api::EngineId;
use std::time::Duration;
use web_time::Instant;

fn target(id: &str) -> ModelTarget {
    ModelTarget {
        engine: EngineId::Claude,
        id: id.to_owned(),
    }
}

#[test]
fn crossing_other_models_on_the_way_to_the_options_keeps_the_open_ones() {
    let start = Instant::now();
    let mut hover = ModelHover::default();
    hover.enter(target("opus"), start);
    assert!(hover.advance(start + DWELL));
    let mut now = start + DWELL;
    for crossed in ["sonnet", "haiku"] {
        hover.enter(target(crossed), now);
        now += DWELL / 2;
        assert!(!hover.advance(now));
        hover.leave(&target(crossed));
    }
    assert!(!hover.advance(now + Duration::from_secs(5)));
    assert_eq!(hover.shown(), Some(&target("opus")));
}

#[test]
fn resting_on_another_model_switches_to_its_options() {
    let start = Instant::now();
    let mut hover = ModelHover::default();
    hover.show(target("opus"));
    hover.enter(target("sonnet"), start);
    hover.leave(&target("opus"));
    assert!(hover.advance(start + DWELL));
    assert_eq!(hover.shown(), Some(&target("sonnet")));
    assert!(!hover.waiting());
}

const CARD: Rect = Rect {
    x: 637.0,
    y: 125.0,
    w: 184.0,
    h: 280.0,
};

fn shown_after_crossing_haiku(path: impl Fn(f32) -> Point) -> Option<ModelTarget> {
    const STEP: Duration = Duration::from_millis(16);
    let mut now = Instant::now();
    let mut hover = ModelHover::default();
    hover.show(target("sonnet"));
    hover.enter(target("sonnet"), now);
    hover.steer(path(0.0), CARD, now);
    hover.steer(path(0.02), CARD, now);
    hover.leave(&target("sonnet"));
    hover.enter(target("haiku"), now);
    for step in 1_u8..=30 {
        now += STEP;
        hover.steer(path(f32::from(step) / 30.0), CARD, now);
        hover.advance(now);
    }
    hover.shown().cloned()
}

#[test]
fn a_slow_diagonal_towards_the_options_never_switches_them() {
    let shown = shown_after_crossing_haiku(|t| {
        Point::new(137.0f32.mul_add(t, 500.0), 86.0f32.mul_add(t, 143.0))
    });
    assert_eq!(shown, Some(target("sonnet")));
}

#[test]
fn moving_straight_down_the_list_switches_to_the_model_under_the_pointer() {
    let shown = shown_after_crossing_haiku(|t| Point::new(500.0, 30.0f32.mul_add(t, 143.0)));
    assert_eq!(shown, Some(target("haiku")));
}

#[test]
fn hesitating_on_the_way_to_the_options_keeps_them_until_the_pointer_rests() {
    let start = Instant::now();
    let mut hover = ModelHover::default();
    hover.show(target("sonnet"));
    hover.steer(Point::new(500.0, 143.0), CARD, start);
    hover.steer(Point::new(540.0, 168.0), CARD, start);
    hover.enter(target("haiku"), start);
    assert!(!hover.advance(start + DWELL * 2));
    let resumed = start + DWELL * 2;
    hover.steer(Point::new(580.0, 193.0), CARD, resumed);
    assert!(!hover.advance(resumed + DWELL * 2));
    assert!(hover.advance(resumed + AIMED_DWELL));
    assert_eq!(hover.shown(), Some(&target("haiku")));
}

#[test]
fn turning_away_from_the_options_switches_as_fast_as_any_other_model() {
    let start = Instant::now();
    let mut hover = ModelHover::default();
    hover.show(target("sonnet"));
    hover.steer(Point::new(500.0, 143.0), CARD, start);
    hover.steer(Point::new(540.0, 168.0), CARD, start);
    hover.enter(target("haiku"), start);
    hover.steer(Point::new(520.0, 190.0), CARD, start);
    assert!(hover.advance(start + DWELL));
}

#[test]
fn the_safe_triangle_spans_from_the_open_row_to_both_near_corners_of_the_card() {
    let start = Instant::now();
    let apex = Point::new(500.0, 143.0);
    let passes = |to: Point| {
        let mut hover = ModelHover::default();
        hover.show(target("sonnet"));
        hover.enter(target("sonnet"), start);
        hover.steer(apex, CARD, start);
        hover.steer(to, CARD, start);
        hover.passing()
    };
    assert!(passes(Point::new(636.0, CARD.y)));
    assert!(passes(Point::new(636.0, CARD.bottom())));
    assert!(passes(Point::new(568.0, 260.0)));
    assert!(!passes(Point::new(568.0, 300.0)));
    assert!(!passes(Point::new(500.0, 170.0)));
    assert!(!passes(Point::new(460.0, 143.0)));
}

#[test]
fn small_steps_straight_down_stay_in_the_triangle_they_started_in() {
    let start = Instant::now();
    let mut hover = ModelHover::default();
    hover.show(target("sonnet"));
    hover.enter(target("sonnet"), start);
    hover.steer(Point::new(500.0, 143.0), CARD, start);
    hover.steer(Point::new(540.0, 155.0), CARD, start);
    hover.leave(&target("sonnet"));
    hover.enter(target("haiku"), start);
    for y in [160.0, 170.0, 180.0] {
        hover.steer(Point::new(540.0, y), CARD, start);
        assert!(hover.passing(), "left the triangle at {y}");
    }
}
