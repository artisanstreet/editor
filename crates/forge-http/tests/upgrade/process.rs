use super::stage_signed_release;

#[test]
fn a_replacement_runs_beside_the_signed_release_it_came_with() {
    let from = tempfile::tempdir().expect("a folder");
    let to = tempfile::tempdir().expect("a folder");
    stage_signed_release(from.path(), to.path()).expect("a local build has no signed release");
    assert_eq!(std::fs::read_dir(to.path()).expect("list").count(), 0);
    for name in ["release.json", "release.json.sig"] {
        std::fs::write(from.path().join(name), name).expect("write");
    }
    stage_signed_release(from.path(), to.path()).expect("staged");
    for name in ["release.json", "release.json.sig"] {
        assert_eq!(
            std::fs::read_to_string(to.path().join(name)).expect("read"),
            name
        );
    }
}
