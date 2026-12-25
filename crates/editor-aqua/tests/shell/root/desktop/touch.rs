use super::{Spot, Step, Style, Touch};
use aqua_core::Point;
use artisan_api::desktop::shared::{Button, ButtonChange, Phase};

const HERE: Point = Point { x: 100.0, y: 100.0 };

const fn point(x: f32, y: f32) -> Point {
    Point { x, y }
}

const fn anywhere(_: Point) -> bool {
    true
}

fn presses(steps: &[Step]) -> Vec<(Spot, Button, u8)> {
    steps
        .iter()
        .filter_map(|step| {
            if let Step::Button {
                spot,
                button,
                change: ButtonChange::Down { clicks },
            } = step
            {
                Some((*spot, *button, clicks.get()))
            } else {
                None
            }
        })
        .collect()
}

fn tap(touch: &mut Touch, style: Style, now: f64) -> Vec<Step> {
    assert!(touch.down(style, 1, HERE, anywhere, now).is_empty());
    touch.up(style, 1, HERE, now + 0.05)
}

#[test]
fn a_tap_clicks_where_the_finger_was_and_a_second_tap_double_clicks() {
    let mut touch = Touch::default();
    let first = tap(&mut touch, Style::Clicks, 1.0);
    assert_eq!(presses(&first), [(Spot::Finger(HERE), Button::Left, 1)]);
    let second = tap(&mut touch, Style::Clicks, 1.2);
    assert_eq!(presses(&second), [(Spot::Finger(HERE), Button::Left, 2)]);
}

#[test]
fn holding_a_finger_still_right_clicks_once() {
    let mut touch = Touch::default();
    touch.down(Style::Clicks, 1, HERE, anywhere, 1.0);
    let due = touch.deadline().expect("a waiting finger has a deadline");
    assert!(touch.tick(Style::Clicks, due - 0.01).is_empty());
    let held = touch.tick(Style::Clicks, due);
    assert_eq!(presses(&held), [(Spot::Finger(HERE), Button::Right, 1)]);
    assert!(touch.up(Style::Clicks, 1, HERE, due + 1.0).is_empty());
}

#[test]
fn moving_a_finger_drags_from_where_it_started() {
    let mut touch = Touch::default();
    touch.down(Style::Clicks, 1, HERE, anywhere, 1.0);
    assert!(
        touch
            .moved(Style::Clicks, 1, point(104.0, 100.0), 1.1)
            .is_empty()
    );
    let dragged = touch.moved(Style::Clicks, 1, point(140.0, 100.0), 1.2);
    assert_eq!(presses(&dragged), [(Spot::Finger(HERE), Button::Left, 1)]);
    let lifted = touch.up(Style::Clicks, 1, point(150.0, 100.0), 1.3);
    assert!(matches!(
        lifted.as_slice(),
        [Step::Button {
            change: ButtonChange::Up,
            ..
        }]
    ));
}

#[test]
fn a_trackpad_glide_moves_the_pointer_without_pressing() {
    let mut touch = Touch::default();
    touch.down(Style::Trackpad, 1, HERE, anywhere, 1.0);
    let glide = touch.moved(Style::Trackpad, 1, point(130.0, 100.0), 1.1);
    assert!(matches!(glide.as_slice(), [Step::Nudge { x, .. }] if *x > 0.0));
    assert!(
        touch
            .up(Style::Trackpad, 1, point(130.0, 100.0), 1.2)
            .is_empty()
    );
}

#[test]
fn tapping_and_then_sliding_on_a_trackpad_drags() {
    let mut touch = Touch::default();
    assert_eq!(
        presses(&tap(&mut touch, Style::Trackpad, 1.0)),
        [(Spot::Pointer, Button::Left, 1)]
    );
    touch.down(Style::Trackpad, 1, HERE, anywhere, 1.2);
    let slid = touch.moved(Style::Trackpad, 1, point(130.0, 100.0), 1.3);
    assert_eq!(presses(&slid), [(Spot::Pointer, Button::Left, 1)]);
}

#[test]
fn two_fingers_scroll_together_zoom_apart_and_right_click_when_tapped() {
    let other = point(160.0, 100.0);
    let begin = |touch: &mut Touch| {
        touch.down(Style::Clicks, 1, HERE, anywhere, 1.0);
        touch.down(Style::Clicks, 2, other, anywhere, 1.02);
    };
    let mut scrolling = Touch::default();
    begin(&mut scrolling);
    let mut steps = Vec::new();
    for step in 1_u8..=4 {
        let y = f32::from(step).mul_add(-8.0, 100.0);
        steps.extend(scrolling.moved(Style::Clicks, 1, point(100.0, y), 1.1));
        steps.extend(scrolling.moved(Style::Clicks, 2, point(160.0, y), 1.1));
    }
    assert!(!steps.is_empty());
    assert!(
        steps
            .iter()
            .all(|step| matches!(step, Step::Wheel { y, .. } if *y > 0.0))
    );

    let mut pinching = Touch::default();
    begin(&mut pinching);
    let apart = pinching.moved(Style::Clicks, 2, point(220.0, 100.0), 1.1);
    assert!(matches!(
        apart.as_slice(),
        [Step::Magnify { ratio, .. }, Step::Pan { .. }] if *ratio > 1.0
    ));

    let mut tapped = Touch::default();
    begin(&mut tapped);
    let lifted = tapped.up(Style::Clicks, 2, other, 1.1);
    assert_eq!(
        presses(&lifted),
        [(Spot::Finger(point(130.0, 100.0)), Button::Right, 1)]
    );
    assert!(tapped.up(Style::Clicks, 1, HERE, 1.12).is_empty());
}

#[test]
fn a_second_finger_takes_back_a_touch_already_sent() {
    let mut touch = Touch::default();
    assert!(matches!(
        touch
            .down(Style::Contacts, 1, HERE, anywhere, 1.0)
            .as_slice(),
        [Step::Contact {
            phase: Phase::Down,
            ..
        }]
    ));
    assert!(matches!(
        touch
            .down(Style::Contacts, 2, point(200.0, 100.0), anywhere, 1.1)
            .as_slice(),
        [Step::Contact {
            phase: Phase::Cancel,
            ..
        }]
    ));
}

#[test]
fn a_finger_that_lands_beside_the_picture_never_touches_the_computer() {
    let picture = |at: Point| at.y >= 200.0;
    for style in [Style::Clicks, Style::Contacts] {
        let mut touch = Touch::default();
        assert!(touch.down(style, 1, HERE, picture, 1.0).is_empty());
        assert_eq!(touch.deadline(), None);
        assert!(touch.moved(style, 1, point(100.0, 300.0), 1.1).is_empty());
        assert!(touch.up(style, 1, point(100.0, 300.0), 1.2).is_empty());
        touch.down(style, 1, point(100.0, 300.0), picture, 2.0);
        assert!(!touch.up(style, 1, point(100.0, 300.0), 2.1).is_empty());
    }
}

#[test]
fn a_pinch_that_starts_beside_the_picture_still_magnifies() {
    let mut touch = Touch::default();
    let nowhere = |_: Point| false;
    touch.down(Style::Contacts, 1, HERE, nowhere, 1.0);
    touch.down(Style::Contacts, 2, point(200.0, 100.0), nowhere, 1.1);
    let steps = touch.moved(Style::Contacts, 2, point(260.0, 100.0), 1.2);
    assert!(
        matches!(steps.as_slice(), [Step::Magnify { ratio, .. }, Step::Pan { .. }] if *ratio > 1.5)
    );
}

#[test]
fn an_interrupted_finger_lets_go_and_the_next_gesture_works() {
    let mut touch = Touch::default();
    touch.down(Style::Clicks, 1, HERE, anywhere, 1.0);
    touch.moved(Style::Clicks, 1, point(140.0, 100.0), 1.1);
    assert_eq!(
        touch.interrupt(Style::Clicks),
        [Step::Button {
            spot: Spot::Finger(point(140.0, 100.0)),
            button: Button::Left,
            change: ButtonChange::Up,
        }]
    );
    touch.down(Style::Clicks, 1, HERE, anywhere, 2.0);
    touch.down(Style::Clicks, 2, point(200.0, 100.0), anywhere, 2.1);
    assert!(touch.interrupt(Style::Clicks).is_empty());
    assert!(!touch.holds(1) && !touch.holds(2));
    touch.down(Style::Clicks, 3, HERE, anywhere, 3.0);
    touch.down(Style::Clicks, 4, point(200.0, 100.0), anywhere, 3.0);
    let tapped = touch.up(Style::Clicks, 4, point(200.0, 100.0), 3.1);
    assert_eq!(
        presses(&tapped),
        [(Spot::Finger(point(150.0, 100.0)), Button::Right, 1)]
    );
}
