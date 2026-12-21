use super::*;

const PRIVILEGE_NOT_HELD_ON_WINDOWS: i32 = 1314;

fn refuse_without_privilege(_: &Path, _: &Path, _: Shared) -> io::Result<()> {
    Err(io::Error::from_raw_os_error(PRIVILEGE_NOT_HELD_ON_WINDOWS))
}

fn never_a_junction(_: &Path, _: &Path) -> io::Result<()> {
    panic!("a junction was made where none belongs");
}

#[test]
fn a_refused_symlink_becomes_a_junction_for_folders_and_a_hard_link_for_files() {
    let unprivileged = io::Error::from_raw_os_error(PRIVILEGE_NOT_HELD_ON_WINDOWS);
    let denied = io::Error::from(io::ErrorKind::PermissionDenied);
    assert_eq!(
        substitute(Shared::Directory, &unprivileged),
        Some(Substitute::Junction)
    );
    assert_eq!(
        substitute(Shared::File, &unprivileged),
        Some(Substitute::HardLink)
    );
    assert_eq!(
        substitute(Shared::File, &denied),
        Some(Substitute::HardLink)
    );
    for unrelated in [io::ErrorKind::NotFound, io::ErrorKind::StorageFull] {
        assert_eq!(
            substitute(Shared::Directory, &io::Error::from(unrelated)),
            None
        );
        assert_eq!(substitute(Shared::File, &io::Error::from(unrelated)), None);
    }
}

#[test]
fn a_file_shared_without_symlinks_is_written_through_to_the_shared_copy() {
    let root = tempfile::tempdir().unwrap();
    let target = root.path().join("history.jsonl");
    let link = root.path().join("linked.jsonl");
    std::fs::write(&target, "one\n").unwrap();
    link_with(
        &target,
        &link,
        Shared::File,
        refuse_without_privilege,
        never_a_junction,
    )
    .unwrap();
    std::fs::OpenOptions::new()
        .append(true)
        .open(&link)
        .and_then(|mut file| io::Write::write_all(&mut file, b"two\n"))
        .unwrap();
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "one\ntwo\n");
}

#[test]
fn a_folder_shared_without_symlinks_is_joined_and_other_failures_are_reported() {
    let root = tempfile::tempdir().unwrap();
    let target = root.path().join("projects");
    let link = root.path().join("linked");
    let joined = std::cell::Cell::new(false);
    link_with(
        &target,
        &link,
        Shared::Directory,
        refuse_without_privilege,
        |_, _| {
            joined.set(true);
            Ok(())
        },
    )
    .unwrap();
    assert!(joined.get());
    let full = link_with(
        &target,
        &link,
        Shared::Directory,
        |_, _, _| Err(io::ErrorKind::StorageFull.into()),
        never_a_junction,
    )
    .unwrap_err();
    assert_eq!(full.kind(), io::ErrorKind::StorageFull);
}

#[cfg(windows)]
#[test]
fn a_joined_folder_shows_what_the_shared_folder_holds_and_writes_into_it() {
    let root = tempfile::tempdir().unwrap();
    let target = root.path().join("shared projects");
    let link = root.path().join("linked projects");
    std::fs::create_dir_all(&target).unwrap();
    std::fs::write(target.join("session.jsonl"), "{}\n").unwrap();
    link_with(
        &target,
        &link,
        Shared::Directory,
        refuse_without_privilege,
        junction,
    )
    .unwrap();
    assert_eq!(
        std::fs::read_to_string(link.join("session.jsonl")).unwrap(),
        "{}\n"
    );
    std::fs::write(link.join("later.jsonl"), "[]\n").unwrap();
    assert_eq!(
        std::fs::read_to_string(target.join("later.jsonl")).unwrap(),
        "[]\n"
    );
    std::fs::remove_dir_all(&link).unwrap();
    assert!(target.join("session.jsonl").is_file());
}
