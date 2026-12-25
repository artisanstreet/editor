use super::*;

#[test]
fn ae_counts_as_on_the_windows_path_however_the_entry_is_cased_or_ended() {
    let dir = Path::new(r"C:\Users\A\AppData\Local\Artisan Street\ae");
    for path in [
        r"C:\Windows;C:\Users\A\AppData\Local\Artisan Street\ae",
        r"c:\users\a\appdata\local\artisan street\AE\;C:\Windows",
        r" C:\Users\A\AppData\Local\Artisan Street\ae ",
    ] {
        assert!(windows_path_lists(path, dir), "{path}");
    }
    for path in [
        r"C:\Windows",
        r"C:\Users\A\AppData\Local\Artisan Street\ae\bin",
        "",
    ] {
        assert!(!windows_path_lists(path, dir), "{path}");
    }
}

#[test]
fn uninstalling_the_editor_stops_it_opening_artisan_links_and_keeps_every_other_handler() {
    let associations = "[Default Applications]\ntext/html=firefox.desktop\nx-scheme-handler/artisan=artisan-editor.desktop\nx-scheme-handler/mailto=thunderbird.desktop;\n\n[Added Associations]\nx-scheme-handler/artisan=other.desktop;artisan-editor.desktop;\n";

    assert_eq!(
        without_link_handler(associations).as_deref(),
        Some(
            "[Default Applications]\ntext/html=firefox.desktop\nx-scheme-handler/mailto=thunderbird.desktop;\n\n[Added Associations]\nx-scheme-handler/artisan=other.desktop;\n"
        )
    );
}

#[test]
fn associations_that_never_named_the_editor_are_left_untouched() {
    for associations in [
        "",
        "[Default Applications]\nx-scheme-handler/artisan=other.desktop\n",
        "[Default Applications]\nx-scheme-handler/artisan-editor.desktop=artisan-editor.desktop\n",
    ] {
        assert_eq!(without_link_handler(associations), None, "{associations:?}");
    }
}

#[test]
fn the_last_line_of_associations_needs_no_line_ending_to_be_reverted() {
    assert_eq!(
        without_link_handler(
            "[Default Applications]\r\nx-scheme-handler/artisan = artisan-editor.desktop"
        )
        .as_deref(),
        Some("[Default Applications]\r\n")
    );
}
