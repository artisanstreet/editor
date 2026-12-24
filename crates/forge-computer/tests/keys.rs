use super::Chord;

fn keys(text: &str) -> Vec<String> {
    Chord::parse(text)
        .expect("a chord")
        .all()
        .into_iter()
        .map(str::to_owned)
        .collect()
}

#[test]
fn chords_accept_the_names_agents_write() {
    assert_eq!(keys("Ctrl+Shift+S"), ["ctrl", "shift", "s"]);
    assert_eq!(keys("control + arrowdown"), ["ctrl", "down"]);
    assert_eq!(keys("Return"), ["return"]);
    assert_eq!(keys("alt+F4"), ["alt", "f4"]);
}

#[test]
fn a_plus_sign_can_be_the_key() {
    assert_eq!(keys("ctrl++"), ["ctrl", "+"]);
    assert_eq!(keys("+"), ["+"]);
}

#[test]
fn incomplete_and_unknown_chords_are_refused() {
    for wrong in ["", "ctrl+", "shift", "hyper+x", "ctrl+save", "f99"] {
        assert!(Chord::parse(wrong).is_err(), "{wrong:?} is not a chord");
    }
}
