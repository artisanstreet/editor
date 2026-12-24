use super::{Digests, TrustError, protected, verify};
use ring::digest::{SHA256, digest};
use std::{os::unix::fs::symlink, path::Path};

#[test]
fn a_folder_someone_else_can_write_to_is_refused_even_behind_links() {
    assert!(
        protected(Path::new("/usr")).is_ok(),
        "a system folder is protected"
    );
    assert!(matches!(
        protected(Path::new("/tmp/../usr")),
        Err(TrustError::Writable { path }) if path == Path::new("/tmp")
    ));
    let folder = tempfile::tempdir().unwrap();
    let link = folder.path().join("usr");
    symlink("/usr", &link).unwrap();
    assert!(protected(&link).is_err(), "the link itself can be replaced");
    assert!(matches!(
        protected(Path::new("usr")),
        Err(TrustError::Relative { .. })
    ));
}

#[test]
fn only_exactly_the_approved_files_are_installed() {
    let folder = tempfile::tempdir().unwrap();
    let write = |name: &str, text: &str| std::fs::write(folder.path().join(name), text).unwrap();
    std::fs::create_dir(folder.path().join("lib")).unwrap();
    write("forge", "a");
    write("lib/part", "b");
    let hash = |text: &str| -> [u8; 32] {
        digest(&SHA256, text.as_bytes())
            .as_ref()
            .try_into()
            .unwrap()
    };
    let mut digests = Digests::from([("forge".into(), hash("a")), ("lib/part".into(), hash("b"))]);
    verify(folder.path(), &digests).unwrap();
    write("lib/part", "c");
    assert!(matches!(
        verify(folder.path(), &digests),
        Err(TrustError::Different { name }) if name == Path::new("lib/part")
    ));
    write("extra", "d");
    assert!(matches!(
        verify(folder.path(), &digests),
        Err(TrustError::Extra { name }) if name == Path::new("extra")
    ));
    digests.insert("../extra".into(), hash("d"));
    assert!(matches!(
        verify(folder.path(), &digests),
        Err(TrustError::Name { .. })
    ));
}
