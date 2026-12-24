use super::{Convention, Keys, Style, Transfer, shortcut, transfer};
use aqua_core::{
    HardwareKey, HidUsage, InputEvent, Key, KeyChange as Change, KeyEvent, Modifiers as Held,
    NamedKey,
};
use artisan_api::desktop::{
    Chord, LayoutKeys,
    shared::{Event, KeyChange, Modifiers},
};

const CTRL: u16 = 0xe0;
const SHIFT: u16 = 0xe1;
const ALT: u16 = 0xe2;
const META: u16 = 0xe3;
const ALT_GR: u16 = 0xe6;
const C: u16 = 0x06;
const TAB: u16 = 0x2b;

fn hardware(usage: u16, change: Change) -> HardwareKey {
    HardwareKey {
        usage: HidUsage::new(usage),
        change,
    }
}

fn down(keys: &mut Keys, usage: u16, style: &Style) -> Vec<Event> {
    keys.hardware(hardware(usage, Change::Down), style)
}

fn up(keys: &mut Keys, usage: u16, style: &Style) -> Vec<Event> {
    keys.hardware(hardware(usage, Change::Up), style)
}

fn letter(key: char, modifiers: Held) -> InputEvent {
    InputEvent::KeyDown(KeyEvent {
        key: Key::Char(key),
        modifiers,
        repeat: false,
    })
}

fn text(words: &str) -> InputEvent {
    InputEvent::TextInput { text: words.into() }
}

fn sent(events: &[Event]) -> Vec<(u16, KeyChange, u8)> {
    events
        .iter()
        .map(|event| {
            let Event::Key {
                key,
                change,
                modifiers,
            } = event
            else {
                panic!("expected a key, not {event:?}");
            };
            (key.usage(), *change, u8::from(*modifiers))
        })
        .collect()
}

fn familiar(there: Convention) -> Style {
    let here = match there {
        Convention::Apple => Convention::Other,
        Convention::Other => Convention::Apple,
    };
    Style::of(LayoutKeys::Familiar, &[], here, there)
}

#[test]
fn alt_gr_text_arrives_without_the_control_key_windows_invents() {
    let mut keys = Keys::new(Convention::Other);
    let style = Style::Native;
    assert_eq!(
        sent(&down(&mut keys, CTRL, &style)),
        [(CTRL, KeyChange::Down, 0)]
    );
    assert_eq!(
        sent(&down(&mut keys, ALT_GR, &style)),
        [(CTRL, KeyChange::Up, 0)]
    );
    assert!(down(&mut keys, 0x24, &style).is_empty());
    let combined = Held::CONTROL.union(Held::ALT);
    assert!(keys.text(&letter('7', combined), &style).is_empty());
    assert!(matches!(
        keys.text(&text("{"), &style).as_slice(),
        [Event::Text(typed)] if typed.as_str() == "{"
    ));
    for usage in [0x24, ALT_GR, CTRL] {
        assert!(up(&mut keys, usage, &style).is_empty());
    }
}

#[test]
fn shortcuts_follow_the_letter_on_the_local_layout() {
    let mut keys = Keys::new(Convention::Other);
    let style = Style::Native;
    down(&mut keys, CTRL, &style);
    assert!(down(&mut keys, 0x0c, &style).is_empty());
    assert_eq!(
        sent(&keys.text(&letter('c', Held::CONTROL), &style)),
        [(C, KeyChange::Down, 2), (C, KeyChange::Up, 2)]
    );
}

#[test]
fn physical_keys_ignore_the_local_layout() {
    let mut keys = Keys::new(Convention::Other);
    let style = Style::Physical;
    assert_eq!(
        sent(&down(&mut keys, 0x0c, &style)),
        [(0x0c, KeyChange::Down, 0)]
    );
    assert!(keys.text(&letter('c', Held::NONE), &style).is_empty());
    assert!(keys.text(&text("c"), &style).is_empty());
    assert_eq!(
        sent(&up(&mut keys, 0x0c, &style)),
        [(0x0c, KeyChange::Up, 0)]
    );
}

#[test]
fn holding_alt_keeps_the_remote_window_switcher_open() {
    let mut keys = Keys::new(Convention::Other);
    let style = Style::Native;
    assert_eq!(
        sent(&down(&mut keys, ALT, &style)),
        [(ALT, KeyChange::Down, 0)]
    );
    down(&mut keys, TAB, &style);
    assert_eq!(sent(&up(&mut keys, TAB, &style)), [(TAB, KeyChange::Up, 4)]);
    assert_eq!(sent(&up(&mut keys, ALT, &style)), [(ALT, KeyChange::Up, 0)]);
}

#[test]
fn familiar_shortcuts_reach_a_mac_as_command() {
    let style = familiar(Convention::Apple);
    let mut keys = Keys::new(Convention::Other);
    assert!(down(&mut keys, CTRL, &style).is_empty());
    down(&mut keys, C, &style);
    assert_eq!(
        sent(&keys.text(&letter('c', Held::CONTROL), &style)),
        [(C, KeyChange::Down, 8), (C, KeyChange::Up, 8)]
    );
    up(&mut keys, C, &style);
    assert_eq!(
        sent(&down(&mut keys, TAB, &style)),
        [(TAB, KeyChange::Down, 2)]
    );
    up(&mut keys, TAB, &style);
    up(&mut keys, CTRL, &style);
    assert_eq!(
        sent(&down(&mut keys, 0x4a, &style)),
        [(0x50, KeyChange::Down, 8)]
    );
    assert_eq!(
        sent(&up(&mut keys, 0x4a, &style)),
        [(0x50, KeyChange::Up, 8)]
    );
}

#[test]
fn familiar_shortcuts_from_a_mac_reach_windows_as_control() {
    let style = familiar(Convention::Other);
    let mut keys = Keys::new(Convention::Apple);
    assert!(down(&mut keys, META, &style).is_empty());
    assert_eq!(sent(&down(&mut keys, C, &style)), [(C, KeyChange::Down, 2)]);
    up(&mut keys, C, &style);
    assert_eq!(
        sent(&down(&mut keys, 0x50, &style)),
        [(0x4a, KeyChange::Down, 0)]
    );
}

#[test]
fn releasing_control_before_a_custom_shortcut_still_releases_the_remote_one() {
    let chord =
        |key, modifiers| shortcut(&letter(key, modifiers)).expect("a shortcut with a modifier");
    let bindings: [(Chord, Chord); 1] = [(chord('j', Held::ALT), chord('k', Held::LOGO))];
    let style = Style::Custom(bindings.to_vec());
    let mut keys = Keys::new(Convention::Other);
    down(&mut keys, ALT, &style);
    assert_eq!(
        sent(&down(&mut keys, 0x0d, &style)),
        [(0x0e, KeyChange::Down, 8)]
    );
    up(&mut keys, ALT, &style);
    assert_eq!(
        sent(&up(&mut keys, 0x0d, &style)),
        [(0x0e, KeyChange::Up, 8)]
    );
}

#[test]
fn a_keyboard_without_physical_keys_still_sends_named_keys_and_shortcuts() {
    let mut keys = Keys::new(Convention::Other);
    let style = Style::Native;
    let home = KeyEvent {
        key: Key::Named(NamedKey::Home),
        modifiers: Held::SHIFT,
        repeat: false,
    };
    assert_eq!(
        sent(&keys.text(&InputEvent::KeyDown(home), &style)),
        [(0x4a, KeyChange::Down, 1)]
    );
    assert_eq!(
        sent(&keys.text(&InputEvent::KeyUp(home), &style)),
        [(0x4a, KeyChange::Up, 1)]
    );
    assert!(keys.text(&letter('a', Held::NONE), &style).is_empty());
}

#[test]
fn the_shortcut_that_leaves_the_desktop_never_reaches_it() {
    let mut keys = Keys::new(Convention::Other);
    let style = Style::Native;
    down(&mut keys, CTRL, &style);
    down(&mut keys, SHIFT, &style);
    assert!(down(&mut keys, 0x07, &style).is_empty());
    let both = Held::CONTROL.union(Held::SHIFT);
    assert!(keys.text(&letter('D', both), &style).is_empty());
}

#[test]
fn copying_and_pasting_are_recognised_by_the_remote_system() {
    let event = |usage: u16, change, modifiers| Event::Key {
        key: usage.try_into().expect("a keyboard key"),
        change,
        modifiers,
    };
    let paste = event(0x19, KeyChange::Down, Modifiers::CONTROL);
    let copy = event(C, KeyChange::Up, Modifiers::META);
    assert_eq!(transfer(&paste, Convention::Other), Some(Transfer::Paste));
    assert_eq!(transfer(&paste, Convention::Apple), None);
    assert_eq!(transfer(&copy, Convention::Apple), Some(Transfer::Copy));
    assert_eq!(transfer(&copy, Convention::Other), None);
}
