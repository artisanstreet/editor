use super::input;
use aqua_core::{InputEvent, Key, KeyEvent, Modifiers, NamedKey};
use artisan_api::desktop::{Input, Keyboard};

#[test]
fn norwegian_altgr_routes_only_the_committed_character() {
    let key = KeyEvent {
        key: Key::Char('7'),
        modifiers: Modifiers::CONTROL.union(Modifiers::ALT),
        repeat: false,
    };
    for mode in [Keyboard::Familiar, Keyboard::Native] {
        assert!(input::translate(&InputEvent::KeyDown(key), mode).is_none());
        assert!(
            matches!(input::translate(&InputEvent::TextInput{text:"{".into()},mode),Some(Input::Text{text}) if text=="{")
        );
        assert!(input::translate(&InputEvent::KeyUp(key), mode).is_none());
    }
    assert!(matches!(
        input::translate(&InputEvent::KeyDown(key), Keyboard::Physical),
        Some(Input::Key {
            code: 26,
            flags: 6,
            down: true
        })
    ));
    assert!(
        input::translate(
            &InputEvent::TextInput { text: "{".into() },
            Keyboard::Physical
        )
        .is_none()
    );
}

#[test]
fn home_preserves_selection_and_uses_line_navigation_in_familiar_mode() {
    let key = KeyEvent {
        key: Key::Named(NamedKey::Home),
        modifiers: Modifiers::SHIFT,
        repeat: false,
    };
    assert!(matches!(
        input::translate(&InputEvent::KeyDown(key), Keyboard::Familiar),
        Some(Input::Key {
            code: 123,
            flags: 9,
            down: true
        })
    ));
    assert!(matches!(
        input::translate(&InputEvent::KeyUp(key), Keyboard::Native),
        Some(Input::Key {
            code: 115,
            flags: 1,
            down: false
        })
    ));
}

#[test]
fn releasing_control_before_the_mapped_key_still_releases_the_remote_shortcut() {
    let key = |c, modifiers| KeyEvent {
        key: Key::Char(c),
        modifiers,
        repeat: false,
    };
    let from = InputEvent::KeyDown(key('j', Modifiers::CONTROL));
    let to = InputEvent::KeyDown(key('k', Modifiers::LOGO));
    let mut keys = input::Keys::default();
    let mappings = [(
        input::Chord::shortcut(&from).unwrap(),
        input::Chord::shortcut(&to).unwrap(),
    )];
    let down = keys.action(&from, Keyboard::Native, &mappings);
    let up = keys.action(
        &InputEvent::KeyUp(key('j', Modifiers::NONE)),
        Keyboard::Native,
        &mappings,
    );
    assert!(matches!(
        down,
        Some(Input::Key {
            code: 40,
            flags: 8,
            down: true
        })
    ));
    assert!(matches!(
        up,
        Some(Input::Key {
            code: 40,
            flags: 8,
            down: false
        })
    ));
}
