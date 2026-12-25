use super::*;
#[tokio::test]
async fn native_job_drop_closes_pipes_held_by_its_own_descendants() {
    let mut command = Command::new("cmd.exe");
    command
        .raw_arg("/d /s /c \"echo ready& ping -n 30 127.0.0.1 >NUL\"")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = owned_command(
        command,
        forge_isolation::Containment::Shared,
        WindowsPrograms::Reachable,
    )
    .unwrap();
    let mut pipe = BufReader::new(child.stdout().take().unwrap());
    let mut ready = String::new();
    tokio::time::timeout(
        std::time::Duration::from_secs(10),
        pipe.read_line(&mut ready),
    )
    .await
    .expect("owned native parent must start its descendant")
    .unwrap();
    assert_eq!(ready.trim(), "ready");
    drop(child);
    let mut rest = Vec::new();
    tokio::time::timeout(
        std::time::Duration::from_secs(5),
        pipe.read_to_end(&mut rest),
    )
    .await
    .expect("native JobObject drop must close descendant stdout")
    .unwrap();
}

#[tokio::test]
async fn background_probe_has_no_visible_or_inherited_console() {
    const CHILD: &str = "ARTISAN_TEST_PROBE_CONSOLE";
    if std::env::var_os(CHILD).is_some() {
        use windows::Win32::System::Console::{GetConsoleProcessList, GetConsoleWindow};
        use windows::Win32::UI::WindowsAndMessaging::IsWindowVisible;

        #[expect(
            unsafe_code,
            reason = "inspect the current process console using Win32 and a writable PID buffer"
        )]
        unsafe {
            assert!(!IsWindowVisible(GetConsoleWindow()).as_bool());
            assert!(GetConsoleProcessList(&mut [0; 2]) <= 1);
        }
        return;
    }
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .arg("background_probe_has_no_visible_or_inherited_console")
        .env(CHILD, "1");
    let output = probe(command, std::time::Duration::from_secs(15), 4096)
        .await
        .unwrap();
    let report = String::from_utf8(output.stdout).unwrap();
    assert!(output.status.success(), "{report}");
    assert!(report.contains("1 passed"), "{report}");
}
