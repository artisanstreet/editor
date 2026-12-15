use editor_core::{
    Ae, Clock, Core, EditorFiles, EntryGate, HostConfig, HostId, HostKind, RelayRoute, Screen,
    Services, SettingsPage, Wsl, runtime::runtime,
};
use test_support::editor::{
    account::ScriptedAe,
    forge::{StubForge, empty_state},
    wsl::RecordedWsl,
};
use test_support::wait::{LIVENESS, wait_until};

#[test]
fn a_managed_engine_counts_as_prior_use_even_if_the_editor_was_reinstalled() {
    use artisan_paths::App;

    let root = tempfile::tempdir().unwrap();
    let editor = App::Editor.dir_under(root.path()).join("data");
    let engines = App::Forge
        .dir_under(root.path())
        .join("data")
        .join("engines");
    let engine = engines.join(artisan_api::EngineId::Codex.as_str());
    std::fs::create_dir_all(&engine).unwrap();
    let open = |dir| {
        Core::with_services(
            EditorFiles { dir },
            Services::new(
                "http://127.0.0.1:1",
                Ae::new(ScriptedAe::new(|args| {
                    panic!("unexpected command {args:?}")
                })),
                RelayRoute::Off,
                Clock::system(),
                Wsl::new(RecordedWsl),
            ),
        )
        .unwrap()
    };
    assert!(!open(editor.clone()).previous_activity());
    std::fs::write(engine.join("current"), "1.0.0").unwrap();
    assert!(open(editor).previous_activity());
    assert!(!open(root.path().join("other/data")).previous_activity());
}

#[test]
fn local_reopens_only_the_same_device_and_can_back_out_of_an_upgrade() {
    let directory = tempfile::tempdir().expect("temporary editor directory");
    let files = EditorFiles {
        dir: directory.path().to_owned(),
    };
    let forge = runtime().block_on(StubForge::serve(empty_state(), axum::Router::new()));
    let enrolled = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let bound = std::sync::Arc::clone(&enrolled);
    let services = Services::new(
        "http://127.0.0.1:1",
        Ae::new(ScriptedAe::new(move |args| {
            assert_eq!(args, ["pair", "--local", "--standalone=verify"]);
            if bound.load(std::sync::atomic::Ordering::SeqCst) {
                Err(editor_core::AeError::Failed {
                    command: args.join(" "),
                    detail: "Forge has joined a fleet".to_owned(),
                })
            } else {
                Ok(String::new())
            }
        })),
        RelayRoute::Off,
        Clock::system(),
        Wsl::new(RecordedWsl),
    );
    let open = || Core::with_services(files.clone(), services.clone()).expect("open editor");
    assert!(!open().previous_activity());
    let local = HostConfig {
        id: HostId::local(),
        name: "Studio".to_owned(),
        address: forge.address().to_owned(),
        fingerprint: forge.fingerprint().to_owned(),
        kind: HostKind::Local,
    };
    let other = HostId("another".to_owned());
    files
        .update_hosts(|known| {
            known.hosts.push(local.clone());
            known.hosts.push(HostConfig {
                id: other.clone(),
                ..local.clone()
            });
            known.last = Some(other.clone());
        })
        .expect("save two previous connections");
    let mut core = open();
    assert!(core.previous_activity());
    core.account_mut().use_local();
    core.drain();
    assert_eq!(core.entry_gate(), &EntryGate::Local);
    assert!(!core.account().setup_complete());
    core.connect_machine(&other.0);
    wait_until("verify the standalone Forge", LIVENESS, || {
        core.drain();
        core.host(&local.id).is_some()
    });
    assert_eq!(core.hosts().count(), 1);
    assert!(core.host(&local.id).is_some());
    assert!(core.host(&other).is_none());
    assert!(core.account().profile().is_none());
    core.navigate(Screen::Computers);
    assert_eq!(core.screen(), &Screen::Settings(SettingsPage::Account));
    core.account_mut().finish_setup();
    assert!(!core.account().marketplace_allowed());
    core.account_mut().allow_marketplace(true);
    drop(core);

    let mut core = open();
    assert_eq!(core.entry_gate(), &EntryGate::Local);
    assert!(core.account().setup_complete());
    assert!(core.account().marketplace_allowed());
    core.account_mut().upgrade();
    core.drain();
    assert_eq!(core.entry_gate(), &EntryGate::SignedOut);
    assert!(core.account().upgrading());
    assert!(core.hosts().next().is_none());
    core.account_mut().sign_out();
    core.drain();
    assert_eq!(core.entry_gate(), &EntryGate::Local);
    assert!(core.account().marketplace_allowed());
    wait_until("reopen the standalone Forge", LIVENESS, || {
        core.drain();
        core.host(&local.id).is_some()
    });
    core.account_mut().allow_marketplace(false);
    drop(core);
    enrolled.store(true, std::sync::atomic::Ordering::SeqCst);
    let mut reopened = open();
    assert!(!reopened.account().marketplace_allowed());
    wait_until("reject a saved pairing after enrollment", LIVENESS, || {
        reopened.drain();
        reopened.account().last_error().is_some()
    });
    assert!(reopened.host(&local.id).is_none());
}

#[test]
fn local_rejects_an_off_device_invitation_and_a_changed_saved_address() {
    let directory = tempfile::tempdir().expect("temporary editor directory");
    let files = EditorFiles {
        dir: directory.path().to_owned(),
    };
    let services = Services::new(
        "http://127.0.0.1:1",
        Ae::new(ScriptedAe::new(|args| {
            assert_eq!(args, ["pair", "--local", "--standalone"]);
            Ok(serde_json::json!({
                "code": "test",
                "address": "192.0.2.1:47900",
                "forge_certificate": "untrusted"
            })
            .to_string())
        })),
        RelayRoute::Off,
        Clock::system(),
        Wsl::new(RecordedWsl),
    );
    let mut core = Core::with_services(files.clone(), services.clone()).expect("open editor");
    core.account_mut().use_local();
    wait_until("refuse off-device Forge", LIVENESS, || {
        core.drain();
        core.account().last_error().is_some()
    });
    let issue = core.account().last_error().expect("pairing failure");
    assert!(
        issue
            .detail()
            .is_some_and(|text| text.contains("not on this computer")),
        "{issue:?}"
    );
    assert!(core.hosts().next().is_none());
    drop(core);
    files
        .update_hosts(|hosts| {
            hosts.hosts.push(HostConfig {
                id: HostId::local(),
                kind: HostKind::Local,
                name: "Studio".to_owned(),
                address: "192.0.2.1:47900".to_owned(),
                fingerprint: "untrusted".to_owned(),
            });
        })
        .expect("replace stored endpoint");
    let mut core = Core::with_services(files, services).expect("restore editor");
    core.drain();
    assert!(core.account().last_error().is_some());
    assert!(core.hosts().next().is_none());
    core.account_mut().cancel_local_setup();
    core.drain();
    assert_eq!(core.entry_gate(), &EntryGate::SignedOut);
}
