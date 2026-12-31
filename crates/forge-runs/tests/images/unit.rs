#![cfg(unix)]

use super::*;
use std::os::unix::fs::PermissionsExt as _;

fn mode(path: &Path, mode: u32) {
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

#[test]
fn an_unreadable_copy_is_copied_again() {
    let data = tempfile::tempdir().unwrap();
    let thread = ThreadId::new();
    let stored = data.path().join("blob.png");
    std::fs::write(&stored, b"pristine").unwrap();
    let dir = thread_folder(data.path(), &thread);
    std::fs::create_dir_all(&dir).unwrap();
    let copy = dir.join("blob.png");
    std::fs::write(&copy, b"pristine").unwrap();
    mode(&copy, 0o000);

    let copied = copy_one(&thread, data.path(), &stored).unwrap();

    assert_eq!(copied, copy);
    assert_eq!(std::fs::read(&copy).unwrap(), b"pristine");
}
