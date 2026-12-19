use artisan_paths::App;
use diagnostics::RunMarker;
use std::io::{BufRead as _, BufReader};
use std::path::Path;
use std::process::{Command, Stdio};

const DATA: &str = "DIAGNOSTICS_RUN_DATA";
const TEST: &str = "run_marker::a_killed_run_is_reported_once_and_a_running_or_finished_one_never";

#[expect(
    clippy::print_stdout,
    reason = "the child tells its parent it marked the run"
)]
fn run_until_killed(data: &Path) -> ! {
    let _run = RunMarker::begin(data, App::Editor, "9.9.9", 7).expect("mark the child run");
    println!("started");
    loop {
        std::thread::park();
    }
}

#[test]
fn a_killed_run_is_reported_once_and_a_running_or_finished_one_never() {
    if let Some(data) = std::env::var_os(DATA) {
        run_until_killed(Path::new(&data));
    }
    let directory = tempfile::tempdir().unwrap();
    let ended = || RunMarker::take_ended(directory.path(), App::Editor).unwrap();
    let finished = RunMarker::begin(directory.path(), App::Editor, "9.9.9", 1).unwrap();
    drop(finished);
    assert!(ended().is_empty(), "a finished run leaves nothing");

    let mut child = Command::new(std::env::current_exe().unwrap())
        .args([TEST, "--exact", "--nocapture", "--test-threads=1"])
        .env(DATA, directory.path())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let output = BufReader::new(child.stdout.take().unwrap());
    assert!(
        output.lines().any(|line| line.unwrap().contains("started")),
        "the child marks its run"
    );
    assert!(ended().is_empty(), "a running Editor has not ended");
    child.kill().unwrap();
    child.wait().unwrap();

    let killed = ended();
    assert_eq!(killed.len(), 1, "{killed:?}");
    assert_eq!(killed[0].pid, child.id());
    assert_eq!(killed[0].version, "9.9.9");
    assert!(ended().is_empty(), "it is reported once");
}
