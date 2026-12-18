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

#[tokio::test(start_paused = true)]
async fn forge_started_before_its_release_source_is_installed_still_checks_for_updates() {
    let root = tempfile::tempdir().unwrap();
    let directory = root.path().join("ae");
    let schedule = root.path().join("state/release-check");
    fs::create_dir_all(&directory).unwrap();
    let (planned, mut plans) = tokio::sync::mpsc::unbounded_channel();
    let (started, mut launches) = tokio::sync::mpsc::unbounded_channel();
    let watching = follow(
        App::Forge,
        || async {
            let step = next(&directory, &schedule, SystemTime::now());
            planned.send(()).unwrap();
            step
        },
        |path| {
            started.send(path).unwrap();
            std::future::ready(Ok(()))
        },
    );
    let install = async {
        plans.recv().await.unwrap();
        assert!(launches.is_empty());
        fs::write(
            directory.join("release-feed"),
            "https://example.com/release.json",
        )
        .unwrap();
        tokio::time::timeout(RETRY * 2, launches.recv()).await
    };
    let outcome = tokio::select! {
        never = watching => never,
        outcome = install => outcome,
    };
    assert_eq!(
        outcome.unwrap().unwrap(),
        directory.join(App::Ae.binary_name())
    );
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn forge_keeps_no_process_waiting_on_the_update_that_will_stop_it() {
    use std::os::unix::fs::PermissionsExt as _;
    let root = tempfile::tempdir().unwrap();
    let systemd_run = root.path().join("systemd-run");
    fs::write(
        &systemd_run,
        "#!/bin/sh\nfor argument; do\n  [ \"$argument\" = --wait ] && exec sleep 30\ndone\nexit 0\n",
    )
    .unwrap();
    fs::set_permissions(&systemd_run, fs::Permissions::from_mode(0o755)).unwrap();
    let ae = root.path().join("ae");
    let launch = run(ae.clone(), maintain(transient_unit(&systemd_run, &ae)));
    tokio::time::timeout(Duration::from_secs(10), launch)
        .await
        .unwrap()
        .unwrap();
}
