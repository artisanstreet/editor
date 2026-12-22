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
fn recorded_gateway(at_stop: Option<&str>) -> forge_http::upgrade::Gateway {
    let mut record = serde_json::json!({
        "id": "gateway-1",
        "pid": 4100,
        "control": "http://127.0.0.1:9",
        "token": "gateway-token",
        "address": "127.0.0.1:9",
        "binary": "/home/a/.local/share/artisan-street/forge/forge",
        "protocol": 1,
        "backend": {
            "id": "generation-1",
            "control": "http://127.0.0.1:9",
            "token": "backend-token",
            "address": "127.0.0.1:9",
            "pid": 4101,
            "protocol": 1,
            "schema": 40,
        },
    });
    if let Some(at_stop) = at_stop {
        record["at_stop"] = at_stop.into();
    }
    serde_json::from_value(record).expect("read the gateway record")
}

#[cfg(unix)]
#[test]
fn only_a_gateway_that_says_it_ends_its_processes_is_trusted_to_do_so() {
    let of_0_0_4 = recorded_gateway(None);
    let current = recorded_gateway(Some("ends_processes"));

    assert_eq!(stop_mode_of(Some(&of_0_0_4)), StopMode::ProcessGroup);
    assert_eq!(stop_mode_of(Some(&current)), StopMode::Gateway);
    assert_eq!(stop_mode_of(None), StopMode::ProcessGroup);
}

#[test]
fn an_automatic_update_makes_systemd_end_what_0_0_4_leaves_and_keeps_the_rest_of_its_unit() {
    let forge = Path::new("/home/a/.local/share/artisan-street/forge/forge");
    let current = unit_text(forge, StopMode::Gateway, Some("/home/a/tools/bin:/usr/bin"));
    let of_0_0_4 = current.replace("KillMode=mixed\n", "KillMode=mixed\nSendSIGKILL=no\n");
    assert_ne!(of_0_0_4, current);

    let stopping = stopping_by(&of_0_0_4, StopMode::ProcessGroup);

    assert_eq!(
        stopping,
        unit_text(
            forge,
            StopMode::ProcessGroup,
            Some("/home/a/tools/bin:/usr/bin")
        )
    );
    assert_eq!(stopping_by(&stopping, StopMode::Gateway), current);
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

#[cfg(target_os = "linux")]
struct UserService {
    name: String,
    unit: PathBuf,
}

#[cfg(target_os = "linux")]
impl UserService {
    fn install(&self, text: &str) {
        std::fs::write(&self.unit, text).unwrap();
        sys::run("systemctl", &["--user", "daemon-reload"]).unwrap();
    }

    fn run(&self, action: &str) -> Result<(), RunError> {
        sys::run("systemctl", &["--user", action, &self.name])
    }
}

#[cfg(target_os = "linux")]
impl Drop for UserService {
    fn drop(&mut self) {
        for arguments in [
            &["--user", "stop", &self.name][..],
            &["--user", "kill", "--signal=SIGKILL", &self.name],
            &["--user", "reset-failed", &self.name],
        ] {
            let _cleaned = sys::output("systemctl", arguments);
        }
        let _removed = std::fs::remove_file(&self.unit);
        let _reloaded = sys::output("systemctl", &["--user", "daemon-reload"]);
    }
}

#[cfg(target_os = "linux")]
#[test]
fn forge_starts_over_a_daemon_an_engine_left_and_the_next_stop_ends_it() {
    use std::os::unix::fs::PermissionsExt as _;

    let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR").filter(|_| systemd_available()) else {
        test_support::skipped(format_args!("no systemd user manager runs here"));
        return;
    };
    let root = tempfile::tempdir().unwrap();
    let daemon = root.path().join("daemon");
    let forge = root.path().join("forge");
    std::fs::write(
        &forge,
        format!(
            "#!/bin/sh\n[ -e '{0}' ] || {{ setsid sleep 600 & echo $! > '{0}'; }}\nsystemd-notify --ready\nexec sleep 600\n",
            daemon.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&forge, std::fs::Permissions::from_mode(0o755)).unwrap();
    let name = format!("artisan-forge-test-{}.service", std::process::id());
    let units = PathBuf::from(runtime).join("systemd/user");
    std::fs::create_dir_all(&units).unwrap();
    let unit = units.join(&name);
    let service = UserService { name, unit };
    let path = std::env::var("PATH").unwrap();
    let current = unit_text(&forge, StopMode::Gateway, Some(&path));
    let released = current.replace("KillMode=mixed\n", "KillMode=mixed\nSendSIGKILL=no\n");
    assert_ne!(released, current);

    service.install(&released);
    service.run("start").unwrap();
    let daemon: u32 = std::fs::read_to_string(&daemon)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    service.run("stop").unwrap();
    assert!(
        process_exists(daemon),
        "the daemon should outlive a 0.0.4 stop"
    );

    service.install(&without_kill_refusal(&released).expect("a released unit needs the repair"));
    service
        .run("start")
        .expect("Forge starts over what an engine left");
    service.run("stop").unwrap();

    assert!(!process_exists(daemon), "the stop left the daemon behind");
    assert_eq!(without_kill_refusal(&current), None);
}
