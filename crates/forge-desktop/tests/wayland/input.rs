use super::{Size, coordinates, symbol};

#[test]
fn pointer_coordinates_stay_relative_to_the_chosen_logical_display() {
    let surface = Size::new(1920, 1080).expect("high density display");
    assert_eq!(
        coordinates((1440, 810), surface, Some((1280, 720))),
        (960., 540.)
    );
    assert_eq!(coordinates((1440, 810), surface, None), (1440., 810.));
}

#[test]
fn unicode_text_uses_latin_one_and_extended_xkb_keysyms() {
    assert_eq!(
        ['ø', 'Z', 'か', '🌍'].map(symbol),
        [0xf8, 90, 0x0100_304b, 0x0101_f30d]
    );
}
