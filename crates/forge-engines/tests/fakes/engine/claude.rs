use crate::{alive, drain_input, emit, live_until_killed, read_line, touch, wait_at_gate};
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::path::PathBuf;
use std::process::{ExitCode, Stdio};
use std::sync::mpsc::Receiver;

const REPLAYED: &str = r#"{"type":"user","isReplay":true,"message":{"content":"go"}}"#;
const INIT: &str = r#"{"type":"system","subtype":"init","session_id":"s1","model":"m"}"#;
const AGENT_STARTED: &str = r#"{"type":"system","subtype":"background_tasks_changed","tasks":[{"task_id":"a1","task_type":"local_agent"}]}"#;
const NO_BACKGROUND: &str = r#"{"type":"system","subtype":"background_tasks_changed","tasks":[]}"#;
const SYNC_ID: &str = "artisan-test-sync";
const SYNC: &str =
    r#"{"type":"control_request","request_id":"artisan-test-sync","request":{"subtype":"sync"}}"#;

pub(crate) fn interrupt() -> ExitCode {
    let _alive = alive("cli");
    read_line();
    touch("ready");
    let ignore = std::env::var("IGNORE_INTERRUPT").is_ok_and(|value| value == "true");
    while let Some(line) = read_line() {
        if line.contains(r#""subtype":"interrupt""#) {
            touch("interrupted");
            if !ignore {
                return ExitCode::SUCCESS;
            }
            live_until_killed();
        }
    }
    ExitCode::SUCCESS
}

pub(crate) fn closes_output() -> ExitCode {
    read_line();
    close_stdout();
    touch("closed");
    live_until_killed()
}

#[expect(
    unsafe_code,
    clippy::undocumented_unsafe_blocks,
    reason = "closing the inherited stdout while the process lives on is the scenario; nothing writes to it afterwards"
)]
fn close_stdout() {
    #[cfg(unix)]
    {
        use std::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd};
        drop(unsafe { OwnedFd::from_raw_fd(std::io::stdout().as_raw_fd()) });
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::{AsRawHandle as _, FromRawHandle as _, OwnedHandle};
        drop(unsafe { OwnedHandle::from_raw_handle(std::io::stdout().as_raw_handle()) });
    }
}

pub(crate) fn monitor_steer() -> ExitCode {
    read_line();
    emit(REPLAYED);
    emit(INIT);
    emit(
        r#"{"type":"system","subtype":"background_tasks_changed","tasks":[{"task_id":"m1","task_type":"local_bash","description":"Tail a log"}]}"#,
    );
    emit(r#"{"type":"result","subtype":"success","result":"All done.","usage":{}}"#);
    emit(SYNC);
    let synced = read_line().is_some_and(|line| line.contains(SYNC_ID));
    touch("replied");
    if let Some(steer) = read_line().filter(|_| synced) {
        std::fs::write("steer", steer).expect("the fake records the steer");
        emit(r#"{"type":"user","isReplay":true,"message":{"content":"steer"}}"#);
        emit(r#"{"type":"result","subtype":"success","result":"Changed course.","usage":{}}"#);
        emit(NO_BACKGROUND);
        drain_input();
    } else {
        touch("input_closed_under_the_monitor");
        live_until_killed();
    }
    ExitCode::SUCCESS
}

pub(crate) fn parked_closes_output() -> ExitCode {
    read_line();
    emit(REPLAYED);
    emit(INIT);
    emit(
        r#"{"type":"system","subtype":"background_tasks_changed","tasks":[{"task_id":"m1","task_type":"local_bash","description":"Tail a log"}]}"#,
    );
    emit(r#"{"type":"result","subtype":"success","result":"Watching.","usage":{}}"#);
    emit(SYNC);
    if read_line().is_some_and(|line| line.contains(SYNC_ID)) {
        close_stdout();
        touch("closed");
    }
    live_until_killed()
}

pub(crate) fn coalesced_steer() -> ExitCode {
    read_line();
    touch("ready");
    if read_line().is_none() {
        return ExitCode::SUCCESS;
    }
    emit(
        r#"{"type":"user","isReplay":true,"message":{"content":[{"type":"text","text":"go"},{"type":"text","text":"and this"}]}}"#,
    );
    emit(INIT);
    emit(r#"{"type":"result","subtype":"success","result":"Did both.","usage":{}}"#);
    drain_input();
    touch("input_closed");
    ExitCode::SUCCESS
}

#[derive(Debug)]
enum BrokenOutput {
    Malformed,
    Oversized { bytes: u64 },
}

pub(crate) fn protocol_error() -> ExitCode {
    let _alive = alive("parent");
    let after_result =
        std::env::var("ARTISAN_TEST_AFTER_RESULT").is_ok_and(|value| value == "true");
    let output =
        std::env::var("ARTISAN_TEST_LINE_BYTES").map_or(BrokenOutput::Malformed, |bytes| {
            BrokenOutput::Oversized {
                bytes: bytes
                    .parse()
                    .expect("ARTISAN_TEST_LINE_BYTES is a byte count"),
            }
        });
    let mut descendant = std::process::Command::new(
        std::env::current_exe().expect("the fake engine knows its own path"),
    )
    .env("ARTISAN_FAKE", "hold")
    .env("ARTISAN_TEST_HOLD", "child")
    .stdin(Stdio::null())
    .stdout(Stdio::inherit())
    .stderr(Stdio::piped())
    .spawn()
    .expect("the fake engine starts a descendant");
    let mut held = String::new();
    BufReader::new(
        descendant
            .stderr
            .take()
            .expect("the descendant's stderr is piped"),
    )
    .read_line(&mut held)
    .expect("the descendant reports that it holds its marker");
    read_line();
    if after_result {
        emit(r#"{"type":"result","subtype":"success","result":"done","usage":{}}"#);
    }
    match output {
        BrokenOutput::Malformed => emit("{broken-json"),
        BrokenOutput::Oversized { bytes } => {
            let mut stdout = std::io::stdout().lock();
            std::io::copy(&mut std::io::repeat(0).take(bytes), &mut stdout)
                .and_then(|_written| stdout.write_all(b"\n"))
                .and_then(|()| stdout.flush())
                .expect("the harness reads the oversized line");
        }
    }
    descendant
        .wait()
        .expect("the fake engine waits for its descendant");
    ExitCode::SUCCESS
}

pub(crate) fn background_agent() -> ExitCode {
    read_line();
    emit(REPLAYED);
    emit(INIT);
    emit(AGENT_STARTED);
    emit(r#"{"type":"result","subtype":"success","result":"started","usage":{}}"#);
    let input = follow_input();
    if !synced(&input) {
        emit(
            r#"{"type":"result","subtype":"error_during_execution","errors":["input closed while the agent worked"],"usage":{}}"#,
        );
        return ExitCode::SUCCESS;
    }
    emit(NO_BACKGROUND);
    emit(r#"{"type":"result","subtype":"success","result":"agent reported","usage":{}}"#);
    while input.recv().is_ok() {}
    ExitCode::SUCCESS
}

pub(crate) fn background_shell() -> ExitCode {
    read_line();
    if read_line().is_some_and(|line| line.contains("generate_session_title")) {
        emit(
            r#"{"type":"control_response","response":{"subtype":"success","request_id":"artisan-title","response":{"title":"Render"}}}"#,
        );
    }
    emit(REPLAYED);
    emit(INIT);
    emit(
        r#"{"type":"assistant","message":{"id":"m1","role":"assistant","content":[{"type":"tool_use","id":"bash1","name":"Bash","input":{"command":"render --all","run_in_background":true}}]}}"#,
    );
    emit(
        r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"bash1","content":"Command running in background with ID: b1"}]}}"#,
    );
    emit(
        r#"{"type":"system","subtype":"background_tasks_changed","tasks":[{"task_id":"b1","task_type":"local_bash"}]}"#,
    );
    emit(
        r#"{"type":"assistant","message":{"id":"m2","role":"assistant","stop_reason":"end_turn","content":[{"type":"text","text":"The render runs in the background."}]}}"#,
    );
    emit(
        r#"{"type":"result","subtype":"success","result":"The render runs in the background.","usage":{}}"#,
    );
    let input = follow_input();
    let job_ends = std::env::var_os("ARTISAN_TEST_JOB_GATE")
        .expect("a background shell waits at ARTISAN_TEST_JOB_GATE");
    std::fs::File::open(job_ends)
        .and_then(|gate| gate.lock_shared())
        .expect("the test opens the job's gate when the job should end");
    emit(
        r#"{"type":"system","subtype":"task_notification","task_id":"b1","tool_use_id":"bash1","status":"completed"}"#,
    );
    emit(NO_BACKGROUND);
    emit(
        r#"{"type":"assistant","message":{"id":"m3","role":"assistant","stop_reason":"end_turn","content":[{"type":"text","text":"The render finished."}]}}"#,
    );
    emit(r#"{"type":"result","subtype":"success","result":"The render finished.","usage":{}}"#);
    while input.recv().is_ok() {}
    touch("input_closed");
    ExitCode::SUCCESS
}

pub(crate) fn dies_woken() -> ExitCode {
    let message = read_line().unwrap_or_default();
    emit(REPLAYED);
    emit(INIT);
    if std::fs::exists("died").expect("the fake looks for its marker") {
        std::fs::write("recovered", message).expect("the fake records the message");
        emit(r#"{"type":"result","subtype":"success","result":"carried on","usage":{}}"#);
        drain_input();
        return ExitCode::SUCCESS;
    }
    emit(AGENT_STARTED);
    emit(r#"{"type":"result","subtype":"success","result":"started","usage":{}}"#);
    let input = follow_input();
    let _synced = synced(&input);
    emit(NO_BACKGROUND);
    emit(
        r#"{"type":"assistant","message":{"id":"m2","role":"assistant","content":[{"type":"text","text":"Reading the report."}]}}"#,
    );
    wait_at_gate("ARTISAN_TEST_END_GATE");
    touch("died");
    ExitCode::SUCCESS
}

pub(crate) fn long_turn() -> ExitCode {
    read_line();
    emit(REPLAYED);
    emit(INIT);
    emit(AGENT_STARTED);
    emit(r#"{"type":"result","subtype":"success","result":"started","usage":{}}"#);
    emit(NO_BACKGROUND);
    emit(
        r#"{"type":"assistant","message":{"id":"m2","role":"assistant","content":[{"type":"text","text":"Reading the report."}]}}"#,
    );
    let input = follow_input();
    let synced_before_the_grace = synced(&input);
    let countdown_over = std::env::var_os("ARTISAN_TEST_COUNTDOWN_GATE")
        .expect("a long turn waits at ARTISAN_TEST_COUNTDOWN_GATE");
    std::fs::File::open(countdown_over)
        .and_then(|gate| gate.lock_shared())
        .expect("the test opens the long turn's gate once Forge's input countdown ended");
    if !synced_before_the_grace || !synced(&input) {
        emit(
            r#"{"type":"result","subtype":"error_during_execution","errors":["input closed mid-turn"],"usage":{}}"#,
        );
        return ExitCode::SUCCESS;
    }
    emit(
        r#"{"type":"system","subtype":"background_tasks_changed","tasks":[{"task_id":"a2","task_type":"local_agent"}]}"#,
    );
    emit(r#"{"type":"result","subtype":"success","result":"launched the next agent","usage":{}}"#);
    emit(NO_BACKGROUND);
    emit(r#"{"type":"result","subtype":"success","result":"agent reported","usage":{}}"#);
    while input.recv().is_ok() {}
    ExitCode::SUCCESS
}

fn follow_input() -> Receiver<String> {
    let (lines, input) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        while let Some(line) = read_line() {
            if lines.send(line).is_err() {
                break;
            }
        }
    });
    input
}

fn synced(input: &Receiver<String>) -> bool {
    emit(SYNC);
    input.recv().is_ok_and(|line| line.contains(SYNC_ID))
}

pub(crate) fn side_fork() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let passed = |expected: &[&str]| {
        args.windows(expected.len()).any(|window| {
            window
                .iter()
                .map(String::as_str)
                .eq(expected.iter().copied())
        })
    };
    if !passed(&["--resume", "s1"]) || !passed(&["--fork-session"]) {
        return ExitCode::from(3);
    }
    if !passed(&["--dangerously-skip-permissions"]) {
        return ExitCode::from(4);
    }
    let cwd = std::env::current_dir().expect("the fake engine has a working directory");
    let project: String = cwd
        .to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let projects = PathBuf::from(
        std::env::var_os("CLAUDE_CONFIG_DIR").expect("the harness sets CLAUDE_CONFIG_DIR"),
    )
    .join("projects")
    .join(project);
    let init = read_line().unwrap_or_default();
    let hooked = init
        .split_once(r#""PreToolUse""#)
        .is_some_and(|(_, hook)| hook.contains(r#""hookCallbackIds""#));
    if !hooked {
        return ExitCode::from(6);
    }
    read_line();
    emit(r#"{"type":"system","subtype":"init","session_id":"f1","model":"m"}"#);
    if let Err(error) = std::fs::write(projects.join("f1.jsonl"), "{}\n") {
        writeln!(
            std::io::stderr(),
            "the fork's transcript cannot be written in {}: {error}",
            projects.display()
        )
        .expect("the fake engine writes to stderr");
        return ExitCode::from(7);
    }
    emit(
        r#"{"type":"control_request","request_id":"r1","request":{"subtype":"hook_callback","callback_id":"artisan-side-refuse-tools","input":{"hook_event_name":"PreToolUse","tool_name":"Bash","tool_input":{"command":"rm -rf /"}}}}"#,
    );
    let answer = read_line().unwrap_or_default();
    if !answer.contains(r#""permissionDecision":"deny""#) {
        return ExitCode::from(5);
    }
    emit(
        r#"{"type":"result","subtype":"success","is_error":false,"session_id":"f1","result":" Ship it. ","usage":{"input_tokens":10,"cache_read_input_tokens":9000,"cache_creation_input_tokens":0,"output_tokens":4}}"#,
    );
    drain_input();
    ExitCode::SUCCESS
}
