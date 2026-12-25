use super::mru_group;

#[test]
fn the_latest_gnome_source_names_the_group() {
    let sources = "[('xkb', 'us'), ('xkb', 'no'), ('xkb', 'de')]";
    assert_eq!(
        mru_group(sources, "[('xkb', 'no'), ('xkb', 'us')]\n"),
        Some(1)
    );
    assert_eq!(mru_group(sources, "@a(ss) []"), None);
    assert_eq!(mru_group(sources, "[('xkb', 'fr')]"), None);
}
