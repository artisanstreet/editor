use super::*;
use std::time::Duration;

const STAND_IN: &str = "FORGE_ENGINES_STAND_IN_FOR_FORGE";
const TEST: &str = "process::containment_tests::an_engine_tree_dies_with_a_killed_forge";
const ENGINE_STARTED: &str = "engine child started";

#[tokio::test]
async fn an_engine_tree_dies_with_a_killed_forge() {
    if std::env::var_os(STAND_IN).is_some() {
        stand_in_for_forge().await;
    }
    let mut forge = Command::new(std::env::current_exe().unwrap())
        .args([TEST, "--exact", "--nocapture", "--test-threads=1"])
        .env(STAND_IN, "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut engine_stderr = forge.stderr.take().unwrap();
    let mut announcements = BufReader::new(forge.stdout.take().unwrap()).lines();
    tokio::time::timeout(Duration::from_secs(20), async {
        while let Some(line) = announcements.next_line().await.unwrap() {
            if line.ends_with(ENGINE_STARTED) {
                return;
            }
        }
        panic!("the stand-in Forge ended before starting its engine");
    })
    .await
    .expect("the stand-in Forge starts its engine");
    forge.start_kill().unwrap();
    forge.wait().await.unwrap();
    let mut rest = Vec::new();
    tokio::time::timeout(
        Duration::from_secs(10),
        engine_stderr.read_to_end(&mut rest),
    )
    .await
    .expect("the engine and its tools must die with Forge, closing the stderr they inherited")
    .unwrap();
}

async fn stand_in_for_forge() -> ! {
    let mut engine = Command::new("sh");
    engine
        .args([
            "-c",
            r#"(echo "$1"; exec sleep 600) & wait"#,
            "engine",
            ENGINE_STARTED,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());
    let _engine = owned_command(
        engine,
        forge_isolation::Containment::Shared,
        WindowsPrograms::Reachable,
    )
    .unwrap();
    std::future::pending().await
}

#[test]
fn engine_teardown_finishes_after_the_async_runtime_stops() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut child = runtime.block_on(async {
        let mut child = owned_command(
            Command::new("/bin/true"),
            forge_isolation::Containment::Shared,
            WindowsPrograms::for_checks(),
        )
        .unwrap();
        child.wait().await.unwrap();
        child
    });
    drop(runtime);
    futures::executor::block_on(child.end());
    assert!(child.teardown.is_none());
}

#[test]
fn an_engine_ended_while_forge_shuts_down_still_dies_with_its_tools() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let mut command = Command::new("sh");
    command
        .args(["-c", "sleep 600 & sleep 600"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    let inside = runtime.enter();
    let mut engine = owned_command(
        command,
        forge_isolation::Containment::Shared,
        WindowsPrograms::Reachable,
    )
    .unwrap();
    let engine_stderr = engine.stderr().take().unwrap().into_owned_fd().unwrap();
    let forge = runtime.handle().clone();
    drop(inside);
    runtime.shutdown_background();
    let _stopped = forge.enter();
    futures::executor::block_on(engine.end());
    let (closed, tools_died) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut rest = Vec::new();
        std::io::Read::read_to_end(&mut std::fs::File::from(engine_stderr), &mut rest).unwrap();
        closed.send(()).unwrap();
    });
    tools_died
        .recv_timeout(test_support::wait::LIVENESS)
        .expect("the engine and its tools must die, closing the stderr they inherited");
}
