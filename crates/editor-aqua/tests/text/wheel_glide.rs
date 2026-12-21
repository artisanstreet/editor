use aqua::Instant;
use aqua_core::ScrollDelta;
use editor_aqua::ui::text::wheel_glide::{WheelGlide, WheelInput};
use std::time::Duration;

const FRAME: Duration = Duration::from_millis(16);

fn settle(glide: &mut WheelGlide, mut offset: f32, max: f32) -> (f32, usize) {
    let mut now = Instant::ZERO;
    for frame in 1..=60 {
        now += FRAME;
        if let Some(next) = glide.step_down(offset, max, now) {
            offset = next;
        }
        if !glide.active() {
            return (offset, frame);
        }
    }
    panic!("the wheel never stopped moving")
}

#[test]
fn wheel_units_distinguish_fractional_notches_and_whole_pixel_gestures() {
    let lines = |y| WheelInput::classify(ScrollDelta::Lines { x: 0.0, y });
    let pixels = |y| WheelInput::classify(ScrollDelta::Pixels { x: 0.0, y });
    let Some(WheelInput::Notch(whole)) = lines(-1.0) else {
        panic!("a wheel notch must travel the full distance");
    };
    let Some(WheelInput::Notch(quarter)) = lines(-0.25) else {
        panic!("fractional notches must keep their wheel units");
    };
    assert!(whole < -70.0);
    assert!(quarter.mul_add(-4.0, whole).abs() < 0.001);
    assert_eq!(pixels(16.0), Some(WheelInput::Precise(16.0)));
    assert_eq!(pixels(7.5), Some(WheelInput::Precise(7.5)));
    assert_eq!(pixels(0.0), None);
    assert_eq!(lines(f32::NAN), None);
}

#[test]
fn a_notch_glides_down_over_several_frames_to_its_distance() {
    let mut glide = WheelGlide::default();
    glide.push_down(100.0, WheelInput::Notch(60.0), 500.0, Instant::ZERO);
    assert!(glide.active());
    let (offset, frames) = settle(&mut glide, 100.0, 500.0);
    assert!((offset - 160.0).abs() < 0.001);
    assert!(frames > 5);
    assert!(!glide.active());
}

#[test]
fn resampling_a_frame_does_not_move_the_list_again() {
    let mut glide = WheelGlide::default();
    let input = WheelInput::classify(ScrollDelta::Lines { x: 0.0, y: 1.0 }).unwrap();
    glide.push_down(300.0, input, 500.0, Instant::ZERO);
    let frame = Instant::ZERO + Duration::from_millis(56);
    let offset = glide.step_down(300.0, 500.0, frame).unwrap();
    assert_eq!(glide.step_down(offset, 500.0, frame), None);
    assert_eq!(glide.step_down(offset, 500.0, frame - FRAME), None);
    assert!(glide.step_down(offset, 500.0, frame + FRAME).unwrap() > offset);
}

#[test]
fn ticks_accumulate_in_one_direction() {
    let mut glide = WheelGlide::default();
    glide.push_down(0.0, WheelInput::Notch(50.0), 500.0, Instant::ZERO);
    glide.push_down(0.0, WheelInput::Notch(50.0), 500.0, Instant::ZERO);
    let (offset, _) = settle(&mut glide, 0.0, 500.0);
    assert!((offset - 100.0).abs() < 0.001);
}

#[test]
fn reversing_the_wheel_drops_the_queued_distance() {
    let mut glide = WheelGlide::default();
    glide.push_down(250.0, WheelInput::Notch(100.0), 500.0, Instant::ZERO);
    glide.push_down(250.0, WheelInput::Notch(-30.0), 500.0, Instant::ZERO);
    let (offset, _) = settle(&mut glide, 250.0, 500.0);
    assert!((offset - 220.0).abs() < 0.001);
}

#[test]
fn the_glide_stops_at_both_edges() {
    let mut glide = WheelGlide::default();
    glide.push_down(450.0, WheelInput::Notch(400.0), 500.0, Instant::ZERO);
    assert!((settle(&mut glide, 450.0, 500.0).0 - 500.0).abs() < 0.001);
    glide.push_down(30.0, WheelInput::Notch(-400.0), 500.0, Instant::ZERO);
    assert!(settle(&mut glide, 30.0, 500.0).0.abs() < 0.001);
}

#[test]
fn a_glide_in_an_unscrollable_list_never_starts() {
    let mut glide = WheelGlide::default();
    glide.push_down(0.0, WheelInput::Notch(80.0), 0.0, Instant::ZERO);
    assert!(!glide.active());
    assert_eq!(glide.step_down(0.0, 0.0, Instant::ZERO + FRAME), None);
}

#[test]
fn cancelling_drops_the_backlog() {
    let mut glide = WheelGlide::default();
    glide.push_down(0.0, WheelInput::Notch(80.0), 500.0, Instant::ZERO);
    glide.cancel();
    assert!(!glide.active());
    assert_eq!(glide.step_down(0.0, 500.0, Instant::ZERO + FRAME), None);
}

#[test]
fn content_shrinking_under_a_glide_ends_it_at_the_new_edge() {
    let mut glide = WheelGlide::default();
    glide.push_down(100.0, WheelInput::Notch(200.0), 500.0, Instant::ZERO);
    let next = glide
        .step_down(100.0, 220.0, Instant::ZERO + FRAME)
        .unwrap();
    assert!(next <= 220.0);
    let (offset, _) = settle(&mut glide, next, 500.0);
    assert!((offset - 220.0).abs() < 0.001);
}

#[test]
fn the_same_time_travels_the_same_distance_at_any_refresh_rate() {
    let travel = |frame_ms, frames| {
        let mut glide = WheelGlide::default();
        let mut offset = 1_000_000.0;
        let max = offset + 500.0;
        glide.push_down(offset, WheelInput::Notch(100.0), max, Instant::ZERO);
        let mut now = Instant::ZERO;
        for _ in 0..frames {
            now += Duration::from_millis(frame_ms);
            offset = glide.step_down(offset, max, now).unwrap();
        }
        offset
    };
    assert!((travel(8, 6) - travel(16, 3)).abs() < 0.001);
}
