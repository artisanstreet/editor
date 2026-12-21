use super::*;

#[test]
fn only_a_unit_running_this_forge_is_ours() {
    let forge = Path::new("/home/a/.local/share/artisan-street/forge/forge");
    assert!(unit_runs(
        &unit_text(forge, StopMode::Gateway, Some("/usr/bin")),
        forge
    ));
    let quoted = Path::new("/tmp/quoted \"percent%h\" forge");
    assert!(unit_runs(
        &unit_text(quoted, StopMode::Gateway, Some("/usr/bin")),
        quoted
    ));
    assert!(!unit_runs(
        "[Service]\nExecStart=\"/home/a/.local/share/artisan/bin/ae\" forge serve\n",
        forge
    ));
}

#[cfg(unix)]
#[test]
fn the_service_keeps_lasting_tools_and_drops_a_shells_temporary_ones() {
    let installer = "/nix/store/abc-git/bin:/home/a/.nix-profile/bin:/tmp/nix-shell.x/bin::/usr/bin:/home/a/.nix-profile/bin:/bin";

    let path = service_path(std::ffi::OsStr::new(installer), Path::new("/tmp"));

    assert_eq!(
        path.kept.as_deref(),
        Some("/home/a/.nix-profile/bin:/usr/bin:/bin")
    );
    assert_eq!(path.unrepresentable, <[PathBuf; 0]>::default());
}

#[cfg(unix)]
#[test]
fn a_path_folder_that_is_not_unicode_is_left_out_and_named_instead_of_emptying_the_path() {
    use std::os::unix::ffi::OsStrExt as _;
    let installer = std::ffi::OsStr::from_bytes(b"/usr/local/bin:/home/a/caf\xe9/bin:/usr/bin");

    let path = service_path(installer, Path::new("/tmp"));

    assert_eq!(path.kept.as_deref(), Some("/usr/local/bin:/usr/bin"));
    assert_eq!(
        path.unrepresentable,
        [PathBuf::from(std::ffi::OsStr::from_bytes(
            b"/home/a/caf\xe9/bin"
        ))]
    );
}

#[test]
fn a_path_of_only_temporary_tools_leaves_the_service_on_systemds_own_path() {
    let installer = "/nix/store/abc-git/bin:/tmp/nix-shell.x/bin:";

    let path = service_path(std::ffi::OsStr::new(installer), Path::new("/tmp"));

    assert_eq!(path.kept, None);
    let unit = unit_text(
        Path::new("/home/a/.local/share/artisan-street/forge/forge"),
        StopMode::Gateway,
        path.kept.as_deref(),
    );
    assert!(!unit.contains("PATH="), "{unit}");
}

#[test]
fn a_start_that_keeps_logging_waits_and_a_silent_one_stalls() {
    let start = Instant::now();
    let mut watch = StartWatch::new(0, start);
    let later = |seconds| start + Duration::from_secs(seconds);

    assert_eq!(
        watch.observe(Startup::Starting, 100, later(50)),
        Verdict::Waiting
    );
    assert_eq!(
        watch.observe(Startup::Starting, 200, later(100)),
        Verdict::Waiting
    );
    assert_eq!(
        watch.observe(Startup::Starting, 200, later(159)),
        Verdict::Waiting
    );
    assert_eq!(
        watch.observe(Startup::Starting, 200, later(160)),
        Verdict::Stalled
    );
    assert_eq!(
        watch.observe(Startup::Ready, 200, later(500)),
        Verdict::Ready
    );
    assert_eq!(
        watch.observe(Startup::Exited, 200, later(1)),
        Verdict::Exited
    );
}

#[test]
fn an_open_port_counts_as_ready_only_when_restoring_a_forge_that_records_nothing() {
    let open_port = || true;

    assert_eq!(
        judge(Readiness::Recorded, false, true, open_port),
        Startup::Starting,
        "a gateway that bound its port before its backend answered is still starting"
    );
    assert_eq!(
        judge(Readiness::Listening, false, true, open_port),
        Startup::Serving
    );
    assert_eq!(
        judge(Readiness::Recorded, true, true, || unreachable!(
            "a recorded Forge needs no port check"
        )),
        Startup::Ready
    );
    assert_eq!(
        judge(Readiness::Listening, false, false, open_port),
        Startup::Exited
    );
}

#[cfg(unix)]
const fn patience(asked: Duration) -> Patience {
    Patience {
        asked,
        forced: test_support::wait::LIVENESS,
    }
}

#[cfg(unix)]
fn stand_in_forge(script: &str, ready: &Path) -> std::process::Child {
    use std::os::unix::process::CommandExt as _;
    let child = Command::new("sh")
        .args(["-c", script, "forge"])
        .arg(ready)
        .process_group(0)
        .spawn()
        .expect("start the stand-in Forge");
    test_support::wait::wait_until(
        "the stand-in Forge is ready",
        test_support::wait::LIVENESS,
        || ready.exists(),
    );
    child
}

#[cfg(unix)]
#[test]
fn a_forge_that_ignores_the_request_to_stop_is_forced_together_with_its_workers() {
    use std::os::unix::process::ExitStatusExt as _;
    let data = tempfile::tempdir().expect("create the data folder");
    let worker = data.path().join("worker");
    let mut stubborn = stand_in_forge(
        "trap '' TERM; sleep 600 & echo $! > \"$1.worker\"; mv \"$1.worker\" \"$1\"; while :; do wait; done",
        &worker,
    );
    let worker: u32 = std::fs::read_to_string(&worker)
        .expect("read the worker's pid")
        .trim()
        .parse()
        .expect("the worker's pid is a number");

    let ended = end_process(
        stubborn.id(),
        data.path(),
        patience(Duration::from_millis(300)),
    )
    .expect("stop the stand-in Forge");

    assert_eq!(ended, Ended::Forced);
    assert_eq!(
        stubborn.wait().expect("reap the stand-in Forge").signal(),
        Some(9)
    );
    test_support::wait::wait_until(
        "the worker of the forced Forge is gone",
        test_support::wait::LIVENESS,
        || !process_exists(worker),
    );
}

#[cfg(unix)]
#[test]
fn a_forge_that_stops_when_asked_is_not_forced() {
    use std::os::unix::process::ExitStatusExt as _;
    let data = tempfile::tempdir().expect("create the data folder");
    let mut obliging = stand_in_forge(": > \"$1\"; exec sleep 600", &data.path().join("ready"));

    let ended = end_process(
        obliging.id(),
        data.path(),
        patience(test_support::wait::LIVENESS),
    )
    .expect("stop the stand-in Forge");

    assert_eq!(ended, Ended::WhenAsked);
    assert_eq!(
        obliging.wait().expect("reap the stand-in Forge").signal(),
        Some(15)
    );
}
