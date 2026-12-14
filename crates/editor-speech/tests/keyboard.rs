use editor_speech::{Language, keyboard};

#[test]
fn windows_layout_ids_resolve_by_their_language_id() {
    let cases = [
        ("00000414", Some(Language::Norwegian)),
        ("00000814", Some(Language::Nynorsk)),
        ("00000409", Some(Language::English)),
        ("00000809", Some(Language::English)),
        ("0000041a", Some(Language::Croatian)),
        ("0000141A", Some(Language::Bosnian)),
        ("00000c1a", Some(Language::Serbian)),
        ("d0010414", Some(Language::Norwegian)),
        ("00000000", None),
        ("not hex", None),
    ];
    for (klid, expected) in cases {
        assert_eq!(keyboard::from_windows_layout(klid), expected, "{klid}");
    }
}

#[test]
fn xkb_layouts_resolve_with_variants() {
    assert_eq!(keyboard::from_xkb_layout("no"), Some(Language::Norwegian));
    assert_eq!(
        keyboard::from_xkb_layout("us(intl)"),
        Some(Language::English)
    );
    assert_eq!(keyboard::from_xkb_layout(" DE "), Some(Language::German));
    assert_eq!(keyboard::from_xkb_layout("ch(fr)"), Some(Language::German));
    assert_eq!(keyboard::from_xkb_layout("dvorak"), None);
}

#[test]
fn layouts_are_read_from_every_linux_config_format() {
    let debian = "XKBMODEL=\"pc105\"\nXKBLAYOUT=\"no,us\"\nXKBVARIANT=\"\"\n";
    assert_eq!(
        keyboard::layouts_from_default_keyboard(debian),
        ["no", "us"]
    );

    let kde = "[Layout]\nDisplayNames=,\nLayoutList=de,us\nUse=true\n";
    assert_eq!(keyboard::layouts_from_kxkbrc(kde), ["de", "us"]);

    let xorg = "Section \"InputClass\"\n        Identifier \"system-keyboard\"\n        MatchIsKeyboard \"on\"\n        Option \"XkbLayout\" \"se\"\nEndSection\n";
    assert_eq!(keyboard::layouts_from_xorg(xorg), ["se"]);

    assert_eq!(
        keyboard::layouts_from_kxkbrc("[Layout]\nUse=false\n"),
        Vec::<&str>::new()
    );
}
