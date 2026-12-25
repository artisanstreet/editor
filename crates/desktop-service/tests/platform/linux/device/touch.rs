use super::{operated_by_a_person, supports};

const KEYBOARD: &str = "402000000 3803078f800d001 feffffdfffefffff fffffffffffffffe";
const MOUSE: &str = "1f0000 0 0 0 0";
const POWER_BUTTON: &str = "10000000000000 0";

#[test]
fn keys_are_found_in_words_that_start_with_the_highest() {
    assert!(supports(KEYBOARD, 16));
    assert!(supports(MOUSE, 0x110));
    assert!(!supports(MOUSE, 16));
}

#[test]
fn only_things_people_hold_count_as_someone_at_the_computer() {
    assert!(operated_by_a_person(
        "AT Translated Set 2 keyboard\n",
        KEYBOARD
    ));
    assert!(operated_by_a_person("Logitech MX\n", MOUSE));
    assert!(!operated_by_a_person("Power Button\n", POWER_BUTTON));
    assert!(!operated_by_a_person("Artisan remote pointer\n", MOUSE));
}
