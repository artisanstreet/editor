use super::*;
use crate::wsl::Host;

const INHERITED_SERVER: &str = "/run/WSL/1_interop";

async fn interop_server_seen_by_a_child(windows: WindowsPrograms) -> String {
    let mut command = Command::new("/bin/sh");
    command
        .args(["-c", "printf %s \"$WSL_INTEROP\""])
        .env("WSL_INTEROP", INHERITED_SERVER)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = owned_command(command, forge_isolation::Containment::Shared, windows).unwrap();
    let mut seen = String::new();
    child
        .stdout()
        .take()
        .unwrap()
        .read_to_string(&mut seen)
        .await
        .unwrap();
    child.wait().await.unwrap();
    child.end().await;
    seen
}

#[tokio::test]
async fn checks_inside_wsl_cannot_reach_the_server_that_starts_windows_programs() {
    let windows = WindowsPrograms::for_checks_on(Host::Wsl);
    let server = interop_server_seen_by_a_child(windows).await;
    assert_ne!(server, INHERITED_SERVER);
    assert!(
        std::path::Path::new(&server).exists(),
        "WSL looks for another server when {server:?} is missing"
    );
    assert!(
        tokio::net::UnixStream::connect(&server).await.is_err(),
        "{server} accepts interop requests"
    );
}

#[tokio::test]
async fn checks_outside_wsl_keep_their_environment() {
    let windows = WindowsPrograms::for_checks_on(Host::Native);
    assert_eq!(
        interop_server_seen_by_a_child(windows).await,
        INHERITED_SERVER
    );
}

#[tokio::test]
async fn turns_keep_starting_windows_programs() {
    assert_eq!(
        interop_server_seen_by_a_child(WindowsPrograms::Reachable).await,
        INHERITED_SERVER
    );
}
