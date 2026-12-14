use editor_speech::{Country, Language};

#[test]
fn language_change_keeps_a_local_flag_only_for_languages_spoken_there() {
    let jamaica = Country::from_alpha2("JM");
    assert_eq!(
        Country::for_language(Language::English, jamaica).code(),
        "JM"
    );
    assert_eq!(
        Country::for_language(Language::Norwegian, jamaica).code(),
        "NO"
    );
    assert_eq!(Country::for_language(Language::English, None).code(), "GB");
    let canada = Country::from_alpha2("CA");
    assert_eq!(Country::for_language(Language::French, canada).code(), "CA");
}
