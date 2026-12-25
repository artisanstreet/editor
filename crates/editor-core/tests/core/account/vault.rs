use editor_core::{AccountPhase, Core, EditorFiles};
use std::fs;

#[cfg(windows)]
fn opener() -> impl Fn(EditorFiles) -> Core {
    |files| {
        let (core, errors) = Core::init_with_prefetch(files, editor_core::StartupPrefetch::empty());
        assert!(errors.is_empty(), "{errors:?}");
        core
    }
}

#[cfg(not(windows))]
fn opener() -> impl Fn(EditorFiles) -> Core {
    use editor_core::{Ae, AeError, Clock, RelayRoute, Services, Wsl};
    use test_support::editor::{account::ScriptedAe, wsl::RecordedWsl};

    let services = Services::new(
        "http://127.0.0.1:1",
        Ae::new(ScriptedAe::new(|args: &[&str]| {
            Err(AeError::Failed {
                command: args.join(" "),
                detail: "no local Forge".to_owned(),
            })
        })),
        RelayRoute::Off,
        Clock::system(),
        Wsl::new(RecordedWsl),
    );
    move |files| Core::with_services(files, services.clone()).expect("open Editor")
}

#[test]
fn migrating_a_session_keeps_it_across_restarts_until_sign_out() {
    let dir = tempfile::tempdir().expect("Editor directory");
    let files = EditorFiles {
        dir: dir.path().to_owned(),
    };
    let path = dir.path().join("account.json");
    let open = opener();
    fs::write(&path, r#"{"base_url":"http://127.0.0.1:1","session_token":"legacy-secret","relay_enabled":false}"#).expect("legacy sign-in");
    let mut core = open(files.clone());
    assert!(matches!(core.account().phase(), AccountPhase::Restoring));
    assert!(!core.account().relay_enabled());
    assert!(!fs::read_to_string(&path).unwrap().contains("legacy-secret"));
    core.account_mut().set_relay_enabled(true);
    drop(core);

    let migrated = fs::read_to_string(&path).unwrap();
    assert!(!migrated.contains("legacy-secret"));
    let mut restored = open(files.clone());
    assert!(matches!(
        restored.account().phase(),
        AccountPhase::Restoring
    ));
    assert!(restored.account().relay_enabled());
    restored.account_mut().sign_out();
    assert!(restored.account().last_error().is_none());
    drop(restored);

    fs::write(&path, migrated).expect("restore an old copy of the metadata");
    assert!(matches!(
        open(files).account().phase(),
        AccountPhase::SignedOut { .. }
    ));
}

#[cfg(windows)]
#[test]
fn a_copied_configuration_cannot_forward_credentials_to_another_server_or_profile() {
    let original = tempfile::tempdir().unwrap();
    let copy = tempfile::tempdir().unwrap();
    let files = EditorFiles {
        dir: original.path().to_owned(),
    };
    let path = original.path().join("account.json");
    fs::write(
        &path,
        r#"{"base_url":"http://127.0.0.1:1","session_token":"isolated-secret"}"#,
    )
    .unwrap();
    let open = opener();
    let mut signed_in = open(files.clone());
    assert!(matches!(
        signed_in.account().phase(),
        AccountPhase::Restoring
    ));
    let metadata = fs::read_to_string(&path).unwrap();
    fs::write(copy.path().join("account.json"), &metadata).unwrap();
    assert!(matches!(
        open(EditorFiles {
            dir: copy.path().to_owned()
        })
        .account()
        .phase(),
        AccountPhase::SignedOut { .. }
    ));
    fs::write(&path, metadata.replace("127.0.0.1:1", "127.0.0.1:2")).unwrap();
    assert!(matches!(
        open(files).account().phase(),
        AccountPhase::SignedOut { .. }
    ));
    signed_in.account_mut().sign_out();
    assert!(signed_in.account().last_error().is_none());
}

#[cfg(windows)]
#[test]
fn a_rejected_credential_leaves_the_legacy_file_intact_for_retry_without_signing_in() {
    let directory = tempfile::tempdir().unwrap();
    let files = EditorFiles {
        dir: directory.path().to_owned(),
    };
    let path = files.dir.join("account.json");
    let legacy = serde_json::json!({
        "base_url": "http://127.0.0.1:1",
        "session_token": "x".repeat(8192),
        "relay_enabled": false,
    })
    .to_string();
    fs::write(&path, &legacy).unwrap();
    let core = opener()(files);
    assert!(matches!(core.account().phase(), AccountPhase::Error { .. }));
    assert_eq!(fs::read_to_string(path).unwrap(), legacy);
}
