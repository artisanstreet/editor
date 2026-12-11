use editor_speech::{Country, Language};

#[test]
fn system_locale_tags_resolve_to_spoken_languages() {
    let cases = [
        ("nb-NO", Some(Language::Norwegian)),
        ("nb_NO.UTF-8", Some(Language::Norwegian)),
        ("no", Some(Language::Norwegian)),
        ("nn-NO", Some(Language::Nynorsk)),
        ("en-US", Some(Language::English)),
        ("de_CH.utf8@euro", Some(Language::German)),
        ("zh-Hans-CN", Some(Language::Chinese)),
        ("zh-Hant-HK", Some(Language::Cantonese)),
        ("sr-Latn-RS", Some(Language::Serbian)),
        ("fil-PH", Some(Language::Tagalog)),
        ("iw-IL", Some(Language::Hebrew)),
        ("C", None),
        ("POSIX", None),
        ("", None),
        ("tlh", None),
    ];
    for (tag, expected) in cases {
        assert_eq!(Language::from_tag(tag), expected, "{tag}");
    }
}

#[test]
fn every_language_code_round_trips() {
    for &language in Language::ALL {
        assert_eq!(Language::from_code(language.code()), Some(language));
    }
}

#[test]
fn country_codes_are_validated() {
    assert_eq!(
        Country::from_alpha2(" no ").map(Country::code),
        Some("NO".to_owned())
    );
    assert_eq!(Country::from_alpha2("XX"), None);
    assert_eq!(Country::from_alpha2("NOR"), None);
    assert_eq!(Country::from_alpha2("1A"), None);
}
