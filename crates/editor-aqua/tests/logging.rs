use std::path::Path;
use std::process::Command;

#[expect(
    clippy::unwrap_used,
    reason = "an Editor that cannot be started fails the test"
)]
fn launch_without_fixture(data: &Path, temporary: &Path) -> std::process::Output {
    Command::new(test_support::built_binary!("editor-aqua"))
        .arg("--source-encoded")
        .env("ARTISAN_EDITOR_DATA", data)
        .env_remove("ARTISAN_AQUA_FIXTURE_DIR")
        .env_remove("RUST_LOG")
        .env("TMPDIR", temporary)
        .env("TMP", temporary)
        .env("TEMP", temporary)
        .output()
        .unwrap()
}

#[test]
fn a_launch_that_fails_before_the_window_opens_is_in_the_editor_log() {
    let root = tempfile::tempdir().unwrap();
    let data = root.path().join("data");
    let output = launch_without_fixture(&data, root.path());
    assert!(!output.status.success(), "the launch must fail");
    let log = std::fs::read_to_string(data.join("logs").join("editor.log")).unwrap();
    assert!(
        log.contains(
            "the Editor could not launch error=ARTISAN_AQUA_FIXTURE_DIR names no fixture directory"
        ),
        "{log}"
    );
}

#[test]
fn an_unusable_log_folder_falls_back_to_a_temporary_log_that_names_the_cause() {
    let root = tempfile::tempdir().unwrap();
    let data = root.path().join("data");
    std::fs::write(&data, b"").unwrap();
    let output = launch_without_fixture(&data, root.path());
    assert!(!output.status.success(), "the launch must fail");
    let fallback = root
        .path()
        .join("artisan-editor")
        .join("logs")
        .join("editor.log");
    let log = std::fs::read_to_string(&fallback).unwrap();
    assert!(
        log.contains("the Editor logs to a temporary folder"),
        "{log}"
    );
    assert!(
        log.contains(&format!(
            "create the log folder {}",
            data.join("logs").display()
        )),
        "{log}"
    );
    assert!(log.contains("the Editor could not launch"), "{log}");
}

#[test]
fn a_launch_without_a_data_folder_says_why_in_the_temporary_log() {
    let root = tempfile::tempdir().unwrap();
    let output = Command::new(test_support::built_binary!("editor-aqua"))
        .env_remove("ARTISAN_EDITOR_DATA")
        .env_remove("RUST_LOG")
        .env("XDG_DATA_HOME", "relative/data")
        .env("LOCALAPPDATA", "relative/data")
        .env("HOME", "relative/data")
        .env("TMPDIR", root.path())
        .env("TMP", root.path())
        .env("TEMP", root.path())
        .output()
        .unwrap();
    assert!(!output.status.success(), "the launch must fail");
    let fallback = root
        .path()
        .join("artisan-editor")
        .join("logs")
        .join("editor.log");
    let log = std::fs::read_to_string(&fallback).unwrap();
    assert!(
        log.contains("the Editor could not launch error=find the Editor's data folder"),
        "{log}"
    );
    assert!(log.contains("relative/data"), "{log}");
}
