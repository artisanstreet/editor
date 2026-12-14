use super::*;

#[test]
fn the_editor_and_forge_share_checks_and_a_crashed_updater_can_retry() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("state/release-check");
    let now = SystemTime::now();
    let forge = Check::claim(path.clone(), now).unwrap().unwrap();
    assert!(Check::claim(path.clone(), now).unwrap().is_none());
    drop(forge);
    let editor = Check::claim(path.clone(), now).unwrap().unwrap();
    editor.complete().unwrap();
    let checked = path.metadata().unwrap().modified().unwrap();
    assert!(
        Check::claim(path.clone(), checked + Duration::from_mins(59))
            .unwrap()
            .is_none()
    );
    assert!(
        Check::claim(path.clone(), checked + Duration::from_hours(1))
            .unwrap()
            .is_some()
    );
    assert!(
        Check::claim(path, checked - Duration::from_hours(12))
            .unwrap()
            .is_some()
    );
}

#[test]
fn failures_back_off_across_processes_until_a_check_succeeds() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("state/release-check");
    let mut check = Check::claim(path.clone(), SystemTime::now())
        .unwrap()
        .unwrap();
    for minutes in [1, 2, 4, 8, 16, 32, 60, 60] {
        check.failed(Step::Manifest).unwrap();
        let checked = path.metadata().unwrap().modified().unwrap();
        let retry = checked + Duration::from_mins(minutes);
        assert!(
            Check::claim(path.clone(), retry - Duration::from_secs(1))
                .unwrap()
                .is_none()
        );
        check = Check::claim(path.clone(), retry).unwrap().unwrap();
    }
    check.complete().unwrap();
    let checked = path.metadata().unwrap().modified().unwrap();
    let next = Check::claim(path.clone(), checked + Duration::from_hours(1))
        .unwrap()
        .unwrap();
    next.failed(Step::Installer).unwrap();
    let failed = path.metadata().unwrap().modified().unwrap();
    assert!(
        Check::claim(path, failed + Duration::from_mins(1))
            .unwrap()
            .is_some()
    );
}
