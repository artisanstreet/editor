use super::{
    super::task::{Answer, BeforeSignIn, Order, Outcome, Task},
    ElevateError, Finished, Method, command, hear,
};
use desktop_service::ipc::Access;
use std::{ffi::OsStr, io::Write as _, net::TcpListener, path::Path, time::Duration};

const REASON: &str = "Artisan's \"service\" needs 100% approval.";

fn arguments(method: Method, ae: &str) -> Vec<String> {
    let command = command(method, Path::new(ae), "b3JkZXI", REASON);
    std::iter::once(command.get_program())
        .chain(command.get_args())
        .map(|argument| OsStr::to_string_lossy(argument).into_owned())
        .collect()
}

#[test]
fn a_terminal_is_told_why_before_it_asks_for_the_password() {
    assert_eq!(
        arguments(Method::Terminal, "/home/a b/ae"),
        [
            "sudo",
            "-p",
            "Artisan's \"service\" needs 100%% approval.\nPassword for %u: ",
            "--",
            "/home/a b/ae",
            "desktop-task",
            "b3JkZXI",
        ]
    );
}

#[test]
fn the_mac_dialog_keeps_quotes_in_the_path_and_the_reason_as_text() {
    let arguments = arguments(Method::MacDialog, "/Users/o'neil/a\"b/ae");
    assert_eq!(
        arguments.last().map(String::as_str),
        Some(
            r#"do shell script "'/Users/o'\\''neil/a\"b/ae' desktop-task b3JkZXI" with prompt "Artisan's \"service\" needs 100% approval." with administrator privileges"#
        )
    );
}

#[test]
fn windows_runs_the_path_as_one_quoted_name() {
    let arguments = arguments(Method::WindowsPrompt, r"C:\Users\O'Neil\ae.exe");
    let script = arguments.last().expect("a script");
    assert!(script.contains(r"-FilePath 'C:\Users\O''Neil\ae.exe' -Verb RunAs"));
    assert!(script.contains("-ArgumentList 'desktop-task','b3JkZXI'"));
}

fn heard(token: &str) -> Result<Option<Outcome>, ElevateError> {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let mut stream = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    stream
        .set_write_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let answer = Answer {
        token: token.to_owned(),
        outcome: Outcome::Finished(Finished {
            before_sign_in: BeforeSignIn::Ready,
        }),
    };
    stream
        .write_all(&serde_json::to_vec(&answer).unwrap())
        .unwrap();
    drop(stream);
    hear(&listener, "expected")
}

#[test]
fn only_the_approved_step_can_report_a_result() {
    assert!(matches!(heard("expected"), Ok(Some(Outcome::Finished(_)))));
    assert!(matches!(heard("guessed"), Ok(None)));
}

#[cfg(unix)]
#[test]
fn a_declined_request_is_told_apart_from_a_failed_step() {
    use std::os::unix::fs::PermissionsExt as _;
    let folder = tempfile::tempdir().unwrap();
    let ae = folder.path().join("ae");
    std::fs::write(&ae, "#!/bin/sh\necho dismissed >&2\nexit 126\n").unwrap();
    std::fs::set_permissions(&ae, std::fs::Permissions::from_mode(0o755)).unwrap();
    let error = super::run_with(
        Method::AlreadyAdministrator,
        &ae,
        &Task::Access(Access::Unattended),
        REASON,
    )
    .unwrap_err();
    let ElevateError::Unfinished { status, detail } = error else {
        panic!("expected a declined request, got {error}");
    };
    assert_eq!(status.code(), Some(126));
    assert_eq!(detail, ": dismissed");
}

#[test]
fn an_order_survives_the_command_line() {
    let order = Order {
        task: Task::Access(Access::Unattended),
        answer: 4711,
        token: "t".to_owned(),
    };
    let argument = order.argument();
    assert!(
        argument
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte))
    );
    assert_eq!(Order::parse(Some(argument.into())).unwrap(), order);
    Order::parse(None).unwrap_err();
}
