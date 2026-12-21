use std::process::Command;

#[test]
fn a_second_forge_on_the_same_data_exits_and_logs_why() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    let _lock = forge_http::lock_data_dir(&data).unwrap();
    let log = dir.path().join("forge.log");
    let status = Command::new(test_support::built_binary!("forge"))
        .arg("--data")
        .arg(&data)
        .args(["--listen", "127.0.0.1:0", "--log"])
        .arg(&log)
        .status()
        .unwrap();
    assert!(!status.success());
    let text = std::fs::read_to_string(&log).unwrap();
    assert!(text.contains("another Forge is using"), "{text}");
}

#[test]
fn forge_rotates_a_full_log_into_an_archive() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    let _lock = forge_http::lock_data_dir(&data).unwrap();
    let log = dir.path().join("forge.log");
    let full = vec![b'x'; 16 * 1024 * 1024];
    std::fs::write(&log, &full).unwrap();
    let status = Command::new(test_support::built_binary!("forge"))
        .arg("--data")
        .arg(&data)
        .args(["--listen", "127.0.0.1:0", "--log"])
        .arg(&log)
        .status()
        .unwrap();
    assert!(!status.success());
    let text = std::fs::read_to_string(&log).unwrap();
    assert!(text.contains("another Forge is using"), "{text}");
    assert!(text.len() < 64 * 1024, "the old log moved out of forge.log");
    assert_eq!(
        std::fs::read(dir.path().join("forge.log.1")).unwrap().len(),
        full.len(),
        "the full log is kept as the first archive"
    );
}

#[cfg(windows)]
struct Running(std::process::Child);

#[cfg(windows)]
impl Drop for Running {
    fn drop(&mut self) {
        self.0.kill().expect("stop the Forge under test");
    }
}

#[cfg(windows)]
#[test]
fn a_stop_asked_for_while_forge_starts_stops_it() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    let mut command = Command::new(test_support::built_binary!("forge"));
    command
        .arg("--data")
        .arg(&data)
        .args(["--listen", "127.0.0.1:0"]);
    for (variable, folder) in [
        ("USERPROFILE", "home"),
        ("LOCALAPPDATA", "local"),
        ("APPDATA", "roaming"),
    ] {
        let folder = dir.path().join(folder);
        std::fs::create_dir_all(&folder).unwrap();
        command.env(variable, folder);
    }
    let mut forge = Running(command.spawn().unwrap());

    std::fs::write(data.join("forge.stop"), forge.0.id().to_string()).unwrap();

    let status = test_support::wait::wait_for(
        "Forge to honour the stop request",
        test_support::wait::LIVENESS,
        || forge.0.try_wait().unwrap(),
    );
    let log = std::fs::read_to_string(data.join("forge.log")).unwrap();
    assert!(status.success(), "{log}");
    assert!(log.contains("asked to stop by"), "{log}");
    assert!(!data.join("forge.pid").exists(), "{log}");
}

#[cfg(windows)]
fn sandboxed(dir: &std::path::Path, data: &std::path::Path) -> Command {
    let mut command = Command::new(test_support::built_binary!("forge"));
    command.arg("--data").arg(data);
    for (variable, folder) in [
        ("USERPROFILE", "home"),
        ("LOCALAPPDATA", "local"),
        ("APPDATA", "roaming"),
    ] {
        let folder = dir.join(folder);
        std::fs::create_dir_all(&folder).expect("create the sandboxed profile folder");
        command.env(variable, folder);
    }
    command
}

#[cfg(windows)]
fn serving(data: &std::path::Path, other_than: Option<u32>) -> u32 {
    test_support::wait::wait_for(
        "Forge to record that it serves",
        test_support::wait::LIVENESS,
        || match std::fs::read_to_string(data.join("forge.pid")) {
            Ok(text) if text.trim().is_empty() => None,
            Ok(text) => {
                let pid = text.trim().parse::<u32>().expect("read a Forge process ID");
                (Some(pid) != other_than).then_some(pid)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => panic!("read the serving Forge in {}: {error}", data.display()),
        },
    )
}

#[cfg(windows)]
#[test]
fn a_forge_that_is_killed_while_serving_comes_back_and_then_stops_when_asked() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    let mut first = sandboxed(dir.path(), &data)
        .args(["--listen", "127.0.0.1:0"])
        .spawn()
        .unwrap();
    let crashed = serving(&data, None);
    assert_eq!(crashed, first.id());

    first.kill().unwrap();
    first.wait().unwrap();

    let restarted = serving(&data, Some(crashed));
    std::fs::write(data.join("forge.stop"), restarted.to_string()).unwrap();
    test_support::wait::wait_until(
        "the restarted Forge to honour the stop request",
        test_support::wait::LIVENESS,
        || !data.join("forge.pid").exists(),
    );
    let log = std::fs::read_to_string(data.join("forge.log")).unwrap();
    assert!(log.contains("Forge stopped unexpectedly"), "{log}");
}

#[cfg(windows)]
fn watch_exit(dir: &std::path::Path, data: &std::path::Path) -> std::process::ExitStatus {
    let mut watching = sandboxed(dir, data)
        .args(["--restart-after", "4242"])
        .stdin(std::process::Stdio::piped())
        .spawn()
        .expect("start the Forge watcher");
    drop(watching.stdin.take());
    test_support::wait::wait_for(
        "the watching process to decide",
        test_support::wait::LIVENESS,
        || watching.try_wait().expect("check the Forge watcher"),
    )
}

#[cfg(windows)]
#[test]
fn the_watcher_reports_damaged_process_records_instead_of_guessing_whether_to_restart() {
    for damaged in ["forge.pid", "forge.stop"] {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(data.join("forge.pid"), "4242").unwrap();
        std::fs::write(data.join(damaged), "partial").unwrap();

        let status = watch_exit(dir.path(), &data);
        assert!(!status.success(), "{damaged}");
        let log = std::fs::read_to_string(data.join("forge.log")).unwrap();
        assert!(log.contains(damaged), "{log}");
        assert!(!log.contains("Forge stopped unexpectedly"), "{log}");
    }
}

#[cfg(windows)]
#[test]
fn a_forge_that_stopped_on_purpose_is_not_started_again() {
    for (served, asked_to_stop) in [(None, None), (Some(4242), Some(4242))] {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        std::fs::create_dir_all(&data).unwrap();
        if let Some(pid) = served {
            std::fs::write(data.join("forge.pid"), pid.to_string()).unwrap();
        }
        if let Some(pid) = asked_to_stop {
            std::fs::write(data.join("forge.stop"), pid.to_string()).unwrap();
        }
        let status = watch_exit(dir.path(), &data);
        assert!(status.success(), "{served:?} {asked_to_stop:?}");
        assert!(
            !data.join("forge.log").exists(),
            "nothing was started again for {served:?} {asked_to_stop:?}"
        );
    }
}
