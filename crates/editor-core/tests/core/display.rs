use editor_core::Display;

#[test]
fn only_a_touch_first_screen_the_size_of_a_phone_counts_as_one() {
    assert_eq!(Display::of(390.0, 844.0, true), Display::PhoneBrowser);
    assert_eq!(Display::of(932.0, 430.0, true), Display::PhoneBrowser);
    assert_eq!(Display::of(820.0, 1180.0, true), Display::Standard);
    assert_eq!(Display::of(500.0, 900.0, false), Display::Standard);
}
