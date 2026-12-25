use super::{Mouse, Scrolling};
use aqua_core::{
    InputEvent, Point, PointerButton, PointerDetail, PointerEvent, PointerKind, ScrollDelta,
};
use artisan_api::desktop::shared::{At, Button, ButtonChange, DisplayId, Event, Modifiers, Wheel};

fn at(point: Point) -> At {
    At {
        display: DisplayId::stable("main"),
        x: crate::measure::saturate(point.x),
        y: crate::measure::saturate(point.y),
    }
}

fn pointer(x: f32, y: f32) -> PointerEvent {
    PointerEvent {
        contact: 1,
        kind: PointerKind::Mouse,
        position: Point::new(x, y),
        buttons: 1,
        detail: PointerDetail::NOT_REPORTED,
    }
}

fn hear(mouse: &mut Mouse, event: &InputEvent, now: f64) -> Option<Event> {
    mouse.event(
        event,
        |point| (point.x < 100.0).then(|| at(point)),
        at,
        Modifiers::NONE,
        now,
    )
}

fn press(mouse: &mut Mouse, x: f32, button: PointerButton, now: f64) -> u8 {
    let event = hear(
        mouse,
        &InputEvent::PointerDown(pointer(x, 5.0), button),
        now,
    );
    hear(mouse, &InputEvent::PointerUp(pointer(x, 5.0), button), now);
    match event {
        Some(Event::Button {
            change: ButtonChange::Down { clicks },
            ..
        }) => clicks.get(),
        other => panic!("expected a press, not {other:?}"),
    }
}

#[test]
fn quick_clicks_in_one_place_count_up_and_anything_else_starts_again() {
    let mut mouse = Mouse::default();
    assert_eq!(press(&mut mouse, 10.0, PointerButton::Primary, 1.0), 1);
    assert_eq!(press(&mut mouse, 11.0, PointerButton::Primary, 1.2), 2);
    assert_eq!(press(&mut mouse, 11.0, PointerButton::Primary, 1.4), 3);
    assert_eq!(press(&mut mouse, 11.0, PointerButton::Secondary, 1.5), 1);
    assert_eq!(press(&mut mouse, 40.0, PointerButton::Secondary, 1.6), 1);
    assert_eq!(press(&mut mouse, 40.0, PointerButton::Secondary, 3.0), 1);
}

#[test]
fn a_drag_continues_and_ends_outside_the_picture() {
    let mut mouse = Mouse::default();
    let moved = InputEvent::PointerMove(pointer(400.0, 5.0));
    assert_eq!(hear(&mut mouse, &moved, 0.0), None);
    press_only(&mut mouse);
    assert!(matches!(
        hear(&mut mouse, &moved, 0.1),
        Some(Event::Move { at }) if at.x == 400
    ));
    let lifted = InputEvent::PointerUp(pointer(400.0, 5.0), PointerButton::Primary);
    assert!(matches!(
        hear(&mut mouse, &lifted, 0.2),
        Some(Event::Button {
            button: Button::Left,
            change: ButtonChange::Up,
            ..
        })
    ));
    assert_eq!(hear(&mut mouse, &lifted, 0.3), None);
}

fn press_only(mouse: &mut Mouse) {
    let down = InputEvent::PointerDown(pointer(10.0, 5.0), PointerButton::Primary);
    assert!(hear(mouse, &down, 0.0).is_some());
}

#[test]
fn slow_scrolling_adds_up_instead_of_getting_lost() {
    let mut scrolling = Scrolling::default();
    let slow = ScrollDelta::Pixels { x: 0.0, y: 0.4 };
    assert_eq!(scrolling.wheel(slow), None);
    assert_eq!(scrolling.wheel(slow), None);
    assert_eq!(scrolling.wheel(slow), Some(Wheel::Pixels { x: 0, y: 1 }));
    let notch = ScrollDelta::Lines { x: 0.0, y: -1.0 };
    assert_eq!(
        scrolling.wheel(notch),
        Some(Wheel::Notches120 { x: 0, y: -120 })
    );
}
