use super::physical;

#[test]
fn input_from_viewers_is_not_a_person_at_the_computer() {
    assert!(physical("AT Translated Set 2 keyboard"));
    assert!(!physical("Virtual core XTEST pointer"));
    assert!(!physical("Xwayland XTEST keyboard"));
    assert!(!physical("Artisan remote keyboard"));
}
