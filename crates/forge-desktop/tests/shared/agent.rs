use super::{AgentError, NATIVE_WAYLAND, environment, open};
use desktop_service::ipc::{Account, ScreenSession, SessionId, SessionScene};
use std::ffi::OsString;

fn session(scene: SessionScene) -> ScreenSession {
    ScreenSession {
        id: SessionId::new("1"),
        scene,
    }
}

#[test]
fn agents_get_no_helper_on_the_sign_in_or_lock_screen() {
    let account = Account::new("ada");
    open(&session(SessionScene::Active {
        account: account.clone(),
    }))
    .expect("an open session has a helper for agents");
    for scene in [SessionScene::SignIn, SessionScene::Locked { account }] {
        assert!(matches!(open(&session(scene)), Err(AgentError::Closed)));
    }
}

#[test]
fn variables_that_change_how_programs_load_are_withheld() {
    let given = [
        ("DISPLAY", ":0"),
        ("LD_PRELOAD", "/tmp/a.so"),
        ("dyld_insert_libraries", "/tmp/a.dylib"),
        ("CUA_DRIVER_RS_ENABLE_WAYLAND", "0"),
        ("ARTISAN_DESKTOP_DIRECTORY", "/run/x"),
    ]
    .map(|(name, value)| (OsString::from(name), OsString::from(value)));
    assert_eq!(
        environment(given),
        [("DISPLAY", ":0"), (NATIVE_WAYLAND, "1")]
            .map(|(name, value)| (OsString::from(name), OsString::from(value)))
    );
}

#[cfg(target_os = "linux")]
mod unix {
    use super::super::{PROGRAM, beside, carry};
    use crate::shared::agent::AgentError;
    use std::{os::unix::fs::PermissionsExt as _, process::Stdio, time::Duration};
    use tokio::{
        io::{AsyncReadExt as _, AsyncWriteExt as _},
        process::Command,
        time::timeout,
    };

    #[test]
    fn a_program_the_user_can_replace_is_not_started() {
        let folder = tempfile::tempdir().expect("a folder");
        let program = folder.path().join(PROGRAM);
        std::fs::write(&program, "").expect("a program");
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o777))
            .expect("permissions");
        assert!(matches!(
            beside(&folder.path().join("artisan-desktop-helper")),
            Err(AgentError::Untrusted { .. })
        ));
    }

    #[tokio::test]
    async fn messages_pass_both_ways_and_the_program_ends_with_its_forge() {
        let (mut forge, helper) = tokio::io::duplex(1024);
        let child = Command::new("cat")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .expect("cat starts");
        let carrying = tokio::spawn(carry(helper, child));
        forge.write_all(b"hello\n").await.expect("writes");
        let mut back = [0; 6];
        forge.read_exact(&mut back).await.expect("reads");
        assert_eq!(&back, b"hello\n");
        drop(forge);
        timeout(Duration::from_secs(10), carrying)
            .await
            .expect("the program ended")
            .expect("carrying does not panic")
            .expect("it ended well");
    }
}
