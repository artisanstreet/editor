use super::*;
use crate::shared::platform::linux::typing::chords;

const NORWEGIAN: &str = r#"
xkb_keymap {
xkb_keycodes "test" {
    minimum = 8; maximum = 255;
    <AC01> = 38; <AC10> = 47; <AE02> = 11; <LFSH> = 50; <LALT> = 64; <RALT> = 108; <CAPS> = 66;
};
xkb_types "test" {
    virtual_modifiers LevelThree;
    type "ONE_LEVEL" { modifiers = none; };
    type "ALPHABETIC" { modifiers = Shift+Lock; map[Shift] = Level2; map[Lock] = Level2; };
    type "FOUR_LEVEL" {
        modifiers = Shift+Mod5;
        map[Shift] = Level2; map[Mod5] = Level3; map[Shift+Mod5] = Level4;
    };
};
xkb_compatibility "test" { };
xkb_symbols "test" {
    key <AC01> { type = "ALPHABETIC", symbols[Group1] = [ a, A ], symbols[Group2] = [ a, A ] };
    key <AC10> {
        type[Group1] = "FOUR_LEVEL", symbols[Group1] = [ semicolon, colon ],
        type[Group2] = "ALPHABETIC", symbols[Group2] = [ oslash, Oslash ]
    };
    key <AE02> {
        type[Group1] = "FOUR_LEVEL", symbols[Group1] = [ 2, at ],
        type[Group2] = "FOUR_LEVEL", symbols[Group2] = [ 2, quotedbl, at, twosuperior ]
    };
    key <LFSH> { type = "ONE_LEVEL", symbols[Group1] = [ Shift_L ], actions[Group1] = [ SetMods(modifiers = Shift) ] };
    key <RALT> { type = "ONE_LEVEL", symbols[Group1] = [ ISO_Level3_Shift ], actions[Group1] = [ SetMods(modifiers = Mod5) ] };
    key <CAPS> { type = "ONE_LEVEL", symbols[Group1] = [ Caps_Lock ], actions[Group1] = [ LockMods(modifiers = Lock) ] };
    key <LALT> { type = "ONE_LEVEL", symbols[Group1] = [ ISO_Next_Group ], actions[Group1] = [ LockGroup(group = +1) ] };
};
};
"#;

const SHIFT: u16 = 42;
const ALT_GR: u16 = 100;
const NEXT_LAYOUT: u16 = 56;
const CAPS: u16 = 58;
const TWO: u16 = 3;
const OE: u16 = 39;

const SHIFT_L: u32 = 0xffe1;

fn keyboard() -> Keyboard {
    Keyboard::new(NORWEGIAN.to_owned()).unwrap()
}

fn chord(modifiers: &[u16], key: u16) -> Chord {
    Chord {
        modifiers: modifiers.to_vec(),
        key,
    }
}

#[test]
fn letters_are_found_on_the_layout_that_is_active() {
    let mut keyboard = keyboard();
    assert_eq!(chords(&keyboard, "@"), Some(vec![chord(&[SHIFT], TWO)]));
    assert_eq!(chords(&keyboard, "ø"), None);
    keyboard.start_from(1);
    assert_eq!(
        chords(&keyboard, "ø@Ø"),
        Some(vec![
            chord(&[], OE),
            chord(&[ALT_GR], TWO),
            chord(&[SHIFT], OE)
        ])
    );
}

#[test]
fn caps_lock_at_the_computer_does_not_change_the_text() {
    let mut keyboard = keyboard();
    keyboard.follow(2, 1);
    assert_eq!(
        chords(&keyboard, "aAø"),
        Some(vec![
            chord(&[SHIFT], 30),
            chord(&[], 30),
            chord(&[SHIFT], OE)
        ])
    );
}

#[test]
fn switching_layout_from_the_viewer_moves_the_group() {
    let mut keyboard = keyboard();
    keyboard.press(NEXT_LAYOUT, true);
    keyboard.press(NEXT_LAYOUT, false);
    assert_eq!(keyboard.held().group, 1);
    keyboard.start_from(1);
    assert_eq!(keyboard.held().group, 0);
}

#[test]
fn modifiers_stay_pressed_until_their_key_goes_up() {
    let mut keyboard = keyboard();
    assert_eq!(keyboard.press(SHIFT, true).pressed, 1);
    assert_eq!(keyboard.press(TWO, true).pressed, 1);
    assert_eq!(keyboard.press(SHIFT, false).pressed, 0);
    keyboard.press(CAPS, true);
    assert_eq!(keyboard.press(CAPS, false).locked, 2);
}

fn spelled(typed: &[Typed]) -> String {
    let mut table = BTreeMap::new();
    let mut text = String::new();
    for part in typed {
        if let Some(keymap) = &part.keymap {
            let keyboard = Keyboard::new(keymap.replace("include \"complete\"", "")).unwrap();
            table = keyboard
                .keymap
                .keys()
                .filter_map(|key| {
                    let symbol = key
                        .groups()
                        .flatten()
                        .next()?
                        .levels()
                        .next()?
                        .symbols()
                        .first()?
                        .char()?;
                    Some((evdev(key.keycode())?, symbol))
                })
                .collect();
        }
        text.extend(part.keys.iter().map(|key| table[key]));
    }
    text
}

#[test]
fn any_text_is_typed_letter_for_letter() {
    let mut keys = TextKeys::default();
    for text in ["Blåbærsyltetøy @ 20 €", "日本語 Привет 🎉🧑‍💻", "again €"]
    {
        let plan = keys.plan(text);
        let mut fresh = TextKeys::default();
        assert_eq!(spelled(&fresh.plan(text)), text);
        assert!(!plan.is_empty(), "{text}");
    }
    assert_eq!(keys.plan("again €")[0].keymap, None);
}

#[test]
fn the_keymap_for_text_holds_a_key_that_x11_apps_need_to_accept_it() {
    let plan = TextKeys::default().plan("å");
    let keymap = plan[0].keymap.as_ref().expect("a new keymap");
    let keyboard = Keyboard::new(keymap.clone()).expect("a keymap that parses");
    assert_eq!(keyboard.symbol(SHIFT_L), Some(chord(&[], 247)));
    assert_eq!(keyboard.letters().get(&'å'), Some(&chord(&[], 16)));
}

#[test]
fn a_long_text_with_many_letters_is_split_over_several_keymaps() {
    let text: String = (0..350)
        .map(|index| char::from_u32(0x4e00 + index).unwrap())
        .collect();
    let plan = TextKeys::default().plan(&text);
    assert_eq!(plan.len(), 4);
    assert_eq!(spelled(&plan), text);
}
