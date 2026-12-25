use super::*;
use std::os::unix::fs::PermissionsExt as _;

#[test]
fn an_approval_is_private_and_replaced_after_each_use() {
    let home = tempfile::tempdir().unwrap();
    let directory = home.path().join("state/remote-desktop");
    let store = Store::new(&directory);
    assert_eq!(store.load().unwrap(), None);
    for token in ["first", "second"] {
        let token = RestoreToken::new(token).unwrap();
        store.save(&token).unwrap();
        assert_eq!(store.load().unwrap(), Some(token));
    }
    let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&directory), 0o700);
    assert_eq!(mode(&store.path), 0o600);
    assert_eq!(std::fs::read_dir(&directory).unwrap().count(), 1);
    store.forget().unwrap();
    assert_eq!(store.load().unwrap(), None);
}

#[test]
fn a_damaged_approval_asks_again() {
    let home = tempfile::tempdir().unwrap();
    let store = Store::new(home.path());
    std::fs::write(&store.path, " \n").unwrap();
    assert_eq!(store.load().unwrap(), None);
    std::fs::write(&store.path, vec![b'a'; 70_000]).unwrap();
    assert!(matches!(store.load(), Err(StoreError::Read { .. })));
}
