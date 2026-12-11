use aqua_core::{InputEvent, Modifiers, Point, ScrollDelta};
use editor_aqua::shell::zoom::{Gesture, ZoomWheel};
use editor_ui::preferences::ZoomStep;

fn wheel(y: f32) -> InputEvent {
    InputEvent::Scroll {
        at: Point::new(10.0, 10.0),
        delta: ScrollDelta { x: 0.0, y },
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
    assert_eq!(
        offer(&mut zoom, &wheel(4.0)),
        Gesture::Hold,
        "reversing direction starts a fresh step"
    );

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
