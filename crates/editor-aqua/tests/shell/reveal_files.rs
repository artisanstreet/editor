use super::{RevealError, existing, reveal};

#[test]
fn a_deleted_file_is_reported_instead_of_opening_another_folder() {
    let folder = tempfile::tempdir().expect("create a folder");
    let error = reveal("notes/gone.html".into(), &folder.path().join("gone.html"))
        .expect_err("the file was never written");
    assert!(matches!(error, RevealError::Missing { .. }));
    assert_eq!(error.to_string(), "notes/gone.html doesn't exist anymore");
}

#[test]
fn an_encoded_link_finds_its_file_and_a_literal_percent_name_comes_first() {
    let folder = tempfile::tempdir().expect("create a folder");
    let spaced = folder.path().join("my draft.html");
    let literal = folder.path().join("my%20draft.html");
    std::fs::write(&spaced, "").expect("write the spaced file");
    assert_eq!(existing("my%20draft.html", &literal).unwrap(), spaced);
    std::fs::write(&literal, "").expect("write the literal file");
    assert_eq!(existing("my%20draft.html", &literal).unwrap(), literal);
}

#[cfg(windows)]
#[test]
fn explorer_gets_backslashes_because_it_opens_the_desktop_for_forward_ones() {
    use super::with_native_separators;
    use std::path::Path;

    for (linked, native) in [
        (
            "C:/Users/user/my drafts/a.html",
            r"C:\Users\user\my drafts\a.html",
        ),
        (
            r"\\wsl.localhost\Ubuntu\home\user\a.html",
            r"\\wsl.localhost\Ubuntu\home\user\a.html",
        ),
    ] {
        assert_eq!(
            with_native_separators(Path::new(linked)).to_str(),
            Some(native)
        );
    }
}
