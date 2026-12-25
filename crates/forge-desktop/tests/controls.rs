use super::{Action, Controls, Key};
use crate::frame::Size;
use artisan_api::desktop::{Button, Input};

fn size() -> Size {
    Size::new(800, 600).expect("the screen fits")
}

fn ctrl_a(down: bool) -> Input {
    Input::Key {
        code: 0,
        flags: 2,
        down,
    }
}

#[test]
fn a_shortcut_releases_its_modifiers_before_typing_and_preserves_unicode() {
    let mut held = Controls::default();
    let commands = held
        .translate(
            size(),
            vec![
                ctrl_a(true),
                ctrl_a(false),
                Input::Text {
                    text: "ø釣🐋".into(),
                },
            ],
        )
        .expect("selection and replacement");
    assert!(matches!(commands.as_slice(),[
        Action::Key(Key(29),true),Action::Key(Key(30),true),Action::Key(Key(30),false),Action::Key(Key(29),false),Action::Text(text)
    ] if text=="ø釣🐋"));
    assert!(held.release().is_empty());
}

#[test]
fn cancelling_an_out_of_bounds_drag_releases_all_pressed_keys_and_buttons_once() {
    let mut held = Controls::default();
    let commands = held
        .translate(
            size(),
            vec![
                ctrl_a(true),
                Input::Click {
                    x: u32::MAX,
                    y: 600,
                    button: Button::Right,
                    down: true,
                },
            ],
        )
        .expect("drag");
    assert!(matches!(
        &commands[2..],
        [Action::Move(799, 599), Action::Button(Button::Right, true)]
    ));
    let release = held
        .translate(size(), vec![Input::Reset])
        .expect("focus loss");
    assert!(matches!(
        release.as_slice(),
        [
            Action::Key(Key(30), false),
            Action::Key(Key(29), false),
            Action::Button(Button::Right, false)
        ]
    ));
    assert!(held.release().is_empty());
}

#[test]
fn a_rejected_batch_cannot_forget_keys_already_down_or_release_local_keys() {
    let mut held = Controls::default();
    held.translate(size(), vec![ctrl_a(true)]).expect("down");
    let invalid = Input::Key {
        code: 600,
        flags: 0,
        down: true,
    };
    assert!(
        held.translate(size(), vec![ctrl_a(false), invalid])
            .is_err()
    );
    assert_eq!(held.release().len(), 2);
    assert!(
        held.translate(size(), vec![ctrl_a(false)])
            .expect("late release")
            .is_empty()
    );
}

#[test]
fn navigation_function_and_punctuation_keys_reach_their_physical_positions() {
    let mut held = Controls::default();
    let pressed = [123, 119, 113, 42].map(|code| Input::Key {
        code,
        flags: 0,
        down: true,
    });
    let scans: Vec<_> = held
        .translate(size(), Vec::from(pressed))
        .expect("keys")
        .into_iter()
        .map(|event| {
            let Action::Key(key, true) = event else {
                panic!("expected key down")
            };
            key.scan()
        })
        .collect();
    assert_eq!(
        scans,
        [(0x4b, true), (0x4f, true), (0x66, false), (0x2b, false)]
    );
}
