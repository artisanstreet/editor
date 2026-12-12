use super::{BAR, Layout, input};
use aqua_core::{InputEvent, Key, KeyEvent, Modifiers, NamedKey, Point};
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
fn letterbox_and_toolbar_do_not_send_clicks_to_the_host() {
    let target = |x, y| {
        Layout::new((1000.0, 500.0), (800, 800), None, (0.0, 0.0))
            .position((1000.0, 500.0), Point { x, y })
    };
    assert_eq!(target(250.0, BAR), Some((0, 0)));
    assert_eq!(target(500.0, BAR + 250.0), Some((400, 400)));
    assert_eq!(target(500.0, BAR - 1.0), None);
    assert_eq!(target(750.0, BAR + 250.0), None);
}

#[test]
fn physical_pixels_stay_aligned_after_panning_on_a_scaled_monitor() {
    let view = (800.0, 500.0);
    let layout = Layout::new(view, (2400, 1500), Some(1.5), (-2000.0, -100.2));
    assert_eq!(
        layout.position(view, Point { x: 0.0, y: BAR }),
        Some((1200, 150))
    );
    assert_eq!(
        layout.position(
            view,
            Point {
                x: 1.0,
                y: BAR - 1.0
            }
        ),
        None
    );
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
