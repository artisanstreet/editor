use super::{Stroke, chords, strokes};
use crate::shared::platform::linux::compositor::keyboard::Keyboard;

const KEYMAP: &str = r#"xkb_keymap {
xkb_keycodes "t" { minimum = 8; maximum = 255;
<AB01> = 38; <AC02> = 26; <TLDE> = 35; <LFSH> = 50; <SPCE> = 65; };
xkb_types "t" {
virtual_modifiers None;
type "ONE_LEVEL" { modifiers = none; map[none] = Level1; };
type "TWO_LEVEL" { modifiers = Shift; map[Shift] = Level2; }; };
xkb_compatibility "t" { };
xkb_symbols "t" {
key <AB01> { type = "TWO_LEVEL", [ a, A ] };
key <AC02> { type = "TWO_LEVEL", [ e, E ] };
key <TLDE> { type = "TWO_LEVEL", [ dead_diaeresis, dead_circumflex ] };
key <SPCE> { type = "ONE_LEVEL", [ space ] };
key <LFSH> { type = "ONE_LEVEL", [ Shift_L ], actions = [ SetMods(modifiers = Shift) ] };
modifier_map Shift { <LFSH> };
};
};"#;

fn keys(text: &str) -> Option<Vec<(Vec<u16>, u16)>> {
    let keyboard = Keyboard::new(KEYMAP.to_owned()).unwrap();
    chords(&keyboard, text).map(|chords| {
        chords
            .into_iter()
            .map(|chord| (chord.modifiers, chord.key))
            .collect()
    })
}

#[test]
fn a_letter_behind_a_dead_key_is_typed_with_both_keys() {
    assert_eq!(
        keys("aê").unwrap(),
        [(vec![], 30), (vec![42], 27), (vec![], 18)]
    );
}

#[test]
fn an_accent_alone_ends_with_a_space_unless_that_types_a_quote() {
    assert_eq!(keys("^").unwrap(), [(vec![42], 27), (vec![], 57)]);
    assert_eq!(keys("¨").unwrap(), [(vec![], 27), (vec![], 27)]);
}

#[test]
fn nothing_is_typed_when_one_letter_is_impossible() {
    assert_eq!(keys("aæ"), None);
    let keyboard = Keyboard::new(KEYMAP.to_owned()).unwrap();
    assert_eq!(strokes(&keyboard, "aæ").last(), Some(&Stroke::Missing('æ')));
}
