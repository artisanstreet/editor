use super::{Connection, inode, product};
use std::path::Path;

#[test]
fn only_the_browser_end_of_the_exact_established_connection_matches() {
    let table = "0: 0100007F:BB25 0100007F:C001 01 0 0 0 1000 0 11
                 1: 0100007F:C001 0100007F:BB26 01 0 0 0 1000 0 22
                 2: 0100007F:C001 0100007F:BB25 06 0 0 0 1000 0 33
                 3: 0100007F:C001 0100007F:BB25 01 0 0 0 1000 0 44";
    let connection = Connection {
        client: 0xc001,
        server: 0xbb25,
    };
    assert_eq!(
        inode(table, "0100007F", connection).as_deref(),
        Some("socket:[44]")
    );
    assert_eq!(inode(table, "0200007F", connection), None);
}

#[test]
fn a_chrome_binary_is_named_for_the_browser_that_ships_it() {
    assert_eq!(product(Path::new("/opt/helium/chrome")), Some("Helium"));
    assert_eq!(
        product(Path::new("/opt/google/chrome/chrome")),
        Some("Google Chrome")
    );
    assert_eq!(
        product(Path::new("/usr/lib/chromium/chrome")),
        Some("Chromium")
    );
    assert_eq!(product(Path::new("/opt/helium/update")), None);
}

#[tokio::test]
#[ignore = "requires WSL with a Windows interop registration and Windows PowerShell"]
async fn a_windows_only_connection_is_identified_on_the_windows_host() {
    use std::process::Stdio;
    use tokio::io::{AsyncBufReadExt as _, BufReader};
    use tokio::time::{Duration, timeout};

    let mut host = crate::presentation::windows::powershell()
        .args(["-NoProfile", "-NonInteractive", "-Command", r#"
            $ErrorActionPreference = "Stop"
            $server = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback, 0)
            $server.Start()
            $client = [Net.Sockets.TcpClient]::new("127.0.0.1", $server.LocalEndpoint.Port)
            $peer = $server.AcceptTcpClient()
            ConvertTo-Json -Compress -InputObject @($client.Client.LocalEndPoint.Port, $server.LocalEndpoint.Port, $env:COMPUTERNAME)
            [Console]::ReadLine()
        "#])
        .kill_on_drop(true)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut output = BufReader::new(host.stdout.take().unwrap()).lines();
    let line = timeout(Duration::from_secs(10), output.next_line())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let (client, server, computer): (u16, u16, String) = serde_json::from_str(&line).unwrap();
    let lookup = crate::presentation::identify(Connection { client, server }).await;
    drop(host.stdin.take());
    let exit = timeout(Duration::from_secs(10), host.wait())
        .await
        .unwrap()
        .unwrap();
    assert!(exit.success());
    assert!(lookup.unwrap().name.ends_with(&format!(" on {computer}")));
}
