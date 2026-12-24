use super::{ABS, Kind, Pressed, Translator, uinput::Event};
use crate::platform::linux::device::{Gesture, MouseButton, Place, Stylus, Tip};

fn events(translator: &mut Translator, gesture: Gesture) -> Vec<(u16, u16, i32)> {
    let (_, events) = translator.translate(gesture).unwrap();
    events
        .into_iter()
        .map(|Event { kind, code, value }| (kind, code, value))
        .collect()
}

#[test]
fn small_wheel_steps_add_up_to_whole_notches() {
    let mut translator = Translator::default();
    let down = Gesture::Wheel { x: 0, y: 60 };
    assert_eq!(events(&mut translator, down), [(2, 0x0b, -60)]);
    assert_eq!(events(&mut translator, down), [(2, 0x0b, -60), (2, 8, -1)]);
    assert_eq!(events(&mut translator, down), [(2, 0x0b, -60)]);
    let up = Gesture::Wheel { x: 0, y: -60 };
    assert_eq!(events(&mut translator, up), [(2, 0x0b, 60)]);
}

#[test]
fn the_screen_is_touched_until_the_last_finger_leaves() {
    let mut translator = Translator::default();
    let at = |contact, place| Gesture::Finger { contact, place };
    let place = Some(Place { x: 5, y: 6 });
    let pressed = |events: &[(u16, u16, i32)]| {
        events
            .iter()
            .find(|(kind, code, _)| (*kind, *code) == (1, 0x14a))
            .map(|(_, _, value)| *value)
    };
    assert_eq!(pressed(&events(&mut translator, at(0, place))), Some(1));
    assert_eq!(pressed(&events(&mut translator, at(1, place))), None);
    assert_eq!(pressed(&events(&mut translator, at(0, None))), None);
    let last = events(&mut translator, at(1, None));
    assert_eq!(pressed(&last), Some(0));
    assert!(last.contains(&(ABS, 0x39, -1)), "the contact is lifted");
    assert!(events(&mut translator, at(1, None)).is_empty());
    translator.translate(at(10, place)).unwrap_err();
}

#[test]
fn turning_the_pen_over_lifts_the_tip_first() {
    let mut translator = Translator::default();
    let pen = |tip, eraser| {
        Gesture::Pen(Stylus {
            place: Place { x: 1, y: 2 },
            tip,
            tilt_x: 0,
            tilt_y: 0,
            eraser,
            barrel: false,
        })
    };
    events(&mut translator, pen(Tip::Touching { pressure: 700 }, false));
    let turned = events(&mut translator, pen(Tip::Near, true));
    let at = |wanted| turned.iter().position(|event| *event == wanted).unwrap();
    assert!(at((1, 0x14a, 0)) < at((1, 0x140, 0)));
    assert!(at((1, 0x140, 0)) < at((1, 0x141, 1)));
    let (kind, away) = translator.translate(pen(Tip::Away, true)).unwrap();
    assert_eq!(kind, Kind::Pen);
    assert_eq!(away.last().map(|event| event.code), Some(0x141));
}

#[test]
fn a_helper_that_dies_leaves_nothing_pressed() {
    let mut pressed = Pressed::default();
    let key = |code, down| Gesture::Key { code, down };
    let button = |down| Gesture::Button {
        button: MouseButton::Left,
        down,
    };
    for gesture in [key(29, true), key(30, true), key(30, false), button(true)] {
        pressed.note(gesture);
    }
    assert_eq!(pressed.release(), [key(29, false), button(false)]);
}
