use aqua_core::{InputEvent, Modifiers, Point, ScrollDelta};
use editor_aqua::shell::zoom::{Gesture, ZoomWheel};
use editor_ui::preferences::ZoomStep;

fn wheel(y: f32) -> InputEvent {
    InputEvent::Scroll {
        source: aqua_core::ScrollSource::Wheel,
        phase: aqua_core::ScrollPhase::NotReported,
        at: Point::new(10.0, 10.0),
        delta: ScrollDelta::Pixels { x: 0.0, y },
    }
}

fn offer(zoom: &mut ZoomWheel, event: &InputEvent) -> Gesture {
    zoom.offer(event, |_| false)
}

#[test]
fn control_wheel_zooms_one_step_per_notch_and_swallows_the_scroll() {
    let mut zoom = ZoomWheel::default();
    assert_eq!(offer(&mut zoom, &wheel(-16.0)), Gesture::Pass);

    offer(&mut zoom, &InputEvent::ModifiersChanged(Modifiers::CONTROL));
    assert_eq!(offer(&mut zoom, &wheel(-16.0)), Gesture::Step(ZoomStep::In));
    assert_eq!(
        offer(&mut zoom, &wheel(8.0)),
        Gesture::Step(ZoomStep::Out),
        "half a notch the other way steps back"
    );
    for _ in 0..3 {
        assert_eq!(offer(&mut zoom, &wheel(-2.0)), Gesture::Hold);
    }
    assert_eq!(
        offer(&mut zoom, &wheel(-2.0)),
        Gesture::Step(ZoomStep::In),
        "a touchpad pinch adds up its small deltas into one step"
    );
    assert_eq!(offer(&mut zoom, &wheel(-6.0)), Gesture::Hold);
    assert_eq!(offer(&mut zoom, &wheel(4.0)), Gesture::Hold);
    assert_eq!(offer(&mut zoom, &wheel(4.0)), Gesture::Step(ZoomStep::Out));

    offer(&mut zoom, &InputEvent::ModifiersChanged(Modifiers::NONE));
    assert_eq!(offer(&mut zoom, &wheel(-16.0)), Gesture::Pass);
}

#[test]
fn control_wheel_over_content_with_its_own_zoom_scrolls_that_content() {
    let mut zoom = ZoomWheel::default();
    offer(&mut zoom, &InputEvent::ModifiersChanged(Modifiers::CONTROL));
    assert_eq!(zoom.offer(&wheel(-16.0), |_| true), Gesture::Pass);
}

#[test]
fn losing_focus_forgets_a_held_control_key() {
    let mut zoom = ZoomWheel::default();
    offer(&mut zoom, &InputEvent::ModifiersChanged(Modifiers::CONTROL));
    offer(&mut zoom, &InputEvent::Focused(false));
    assert_eq!(offer(&mut zoom, &wheel(-16.0)), Gesture::Pass);
}

#[test]
fn pinches_accumulate_within_one_gesture_and_leave_previews_in_control() {
    use aqua_core::Phase;
    let pinch = |phase, ratio| InputEvent::Gesture {
        at: Point::new(23.0, 34.0),
        phase,
        gesture: aqua_core::Gesture::Magnify { ratio },
    };
    let mut zoom = ZoomWheel::default();
    assert_eq!(offer(&mut zoom, &pinch(Phase::Began, 1.05)), Gesture::Hold);
    assert_eq!(
        offer(&mut zoom, &pinch(Phase::Changed, 1.05)),
        Gesture::Step(ZoomStep::In)
    );
    assert_eq!(
        offer(&mut zoom, &pinch(Phase::Changed, 0.95)),
        Gesture::Hold
    );
    assert_eq!(
        offer(&mut zoom, &pinch(Phase::Cancelled, 1.0)),
        Gesture::Hold
    );
    assert_eq!(offer(&mut zoom, &pinch(Phase::Began, 0.95)), Gesture::Hold);
    assert_eq!(
        offer(&mut zoom, &pinch(Phase::Changed, 0.95)),
        Gesture::Step(ZoomStep::Out)
    );
    assert_eq!(offer(&mut zoom, &pinch(Phase::Ended, 1.0)), Gesture::Hold);
    assert_eq!(
        zoom.offer(&pinch(Phase::Began, 1.14), |at| at.x > 20.0),
        Gesture::Pass
    );
    let rotation = InputEvent::Gesture {
        at: Point::new(23.0, 34.0),
        phase: Phase::Changed,
        gesture: aqua_core::Gesture::Rotate {
            clockwise_radians: 0.2,
        },
    };
    assert_eq!(offer(&mut zoom, &rotation), Gesture::Pass);
}
