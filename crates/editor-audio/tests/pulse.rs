use super::{ConnectError, Cookie, open_socket, read_cookie};
use std::fs;
use std::os::unix::net::UnixListener;

#[test]
fn a_session_prefers_an_explicit_cookie_then_the_custom_directory_then_home() {
    let workspace = tempfile::tempdir().unwrap();
    let home = workspace.path().join("home");
    let config = workspace.path().join("config");
    let explicit = workspace.path().join("selected");
    fs::create_dir_all(home.join(".config/pulse")).unwrap();
    fs::create_dir_all(config.join("pulse")).unwrap();
    let read = || {
        read_cookie(
            Some(explicit.clone()),
            Some(config.clone()),
            Some(home.clone()),
        )
    };

    assert!(matches!(read(), Cookie::Missing));
    fs::write(home.join(".pulse-cookie"), [1; 256]).unwrap();
    assert!(matches!(read(), Cookie::Read(bytes) if bytes == [1; 256]));
    fs::write(home.join(".config/pulse/cookie"), [2; 256]).unwrap();
    assert!(matches!(read(), Cookie::Read(bytes) if bytes == [2; 256]));
    fs::write(config.join("pulse/cookie"), [3; 256]).unwrap();
    assert!(matches!(read(), Cookie::Read(bytes) if bytes == [3; 256]));
    fs::write(&explicit, [4; 256]).unwrap();
    assert!(matches!(read(), Cookie::Read(bytes) if bytes == [4; 256]));
}

#[test]
fn an_unreadable_session_cookie_retains_its_path_instead_of_using_another_session() {
    let workspace = tempfile::tempdir().unwrap();
    let home = workspace.path();
    let cookie = home.join("pulse/cookie");
    fs::create_dir_all(&cookie).unwrap();
    fs::write(home.join(".pulse-cookie"), [1; 256]).unwrap();
    let result = read_cookie(None, Some(home.to_owned()), Some(home.to_owned()));
    assert!(
        matches!(result, Cookie::Unreadable(path, error) if path == cookie && error.kind() == std::io::ErrorKind::IsADirectory)
    );
}

#[test]
fn the_pulse_runtime_directory_wins_over_the_desktop_socket_and_respects_explicit_servers() {
    let workspace = tempfile::tempdir().unwrap();
    let runtime = workspace.path().join("sound");
    let session = workspace.path().join("desktop");
    let selected = workspace.path().join("selected");
    let native = runtime.join("native");
    let desktop = session.join("pulse/native");
    fs::create_dir_all(&runtime).unwrap();
    fs::create_dir_all(session.join("pulse")).unwrap();
    let path = |server| {
        let client = open_socket(server, Some(runtime.clone()), Some(session.clone()), []).unwrap();
        client
            .peer_addr()
            .unwrap()
            .as_pathname()
            .unwrap()
            .to_owned()
    };
    let _desktop = UnixListener::bind(&desktop).unwrap();
    assert_eq!(path(None), desktop);
    let _runtime = UnixListener::bind(&native).unwrap();
    assert_eq!(path(None), native);
    let _selected = UnixListener::bind(&selected).unwrap();
    assert_eq!(path(Some(selected.as_os_str())), selected);
    let named = format!("unix:{}", selected.display());
    assert_eq!(path(Some(named.as_ref())), selected);
}

#[test]
fn a_broken_socket_reports_the_failed_endpoint_instead_of_switching_sessions() {
    let workspace = tempfile::tempdir().unwrap();
    let broken = workspace.path().join("native");
    let other = workspace.path().join("fallback");
    fs::write(&broken, []).unwrap();
    let _other = UnixListener::bind(&other).unwrap();
    let result = open_socket(None, Some(workspace.path().to_owned()), None, [other]);
    assert!(matches!(result, Err(ConnectError::Socket { socket, .. }) if socket == broken));
}
