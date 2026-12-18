use editor_core::Display;
use serde_json::json;

#[test]
fn only_a_touch_first_screen_the_size_of_a_phone_counts_as_one() {
    assert_eq!(Display::of(390.0, 844.0, true), Display::PhoneBrowser);
    assert_eq!(Display::of(932.0, 430.0, true), Display::PhoneBrowser);
    assert_eq!(Display::of(820.0, 1180.0, true), Display::Standard);
    assert_eq!(Display::of(500.0, 900.0, false), Display::Standard);
}

#[test]
fn a_chosen_scaling_wins_over_the_smaller_one_a_phone_starts_with() {
    let phone = Display::PhoneBrowser;
    let untouched = phone.zoom_percent(None);
    assert!(untouched < Display::Standard.zoom_percent(None));
    assert_eq!(phone.zoom_percent(Some(&json!(100))), 100);
    assert_eq!(phone.zoom_percent(Some(&json!("large"))), untouched);
}
