use artisan_api::ThreadId;
use editor_core::{
    Core, HostConfig, HostId, Screen, SetSettingError, SettingsPage, SettingsSave,
    ThreadUnavailable,
};
use serde_json::json;
use std::time::Duration;

fn settle(core: &mut Core) {
    test_support::wait::wait_until(
        "the settings save to finish",
        Duration::from_secs(10),
        || {
            core.drain();
            !matches!(core.settings_save(), SettingsSave::Saving)
        },
    );
}

#[test]
fn unreadable_settings_are_kept_and_block_saves_until_recovered() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let path = directory.path().join("settings.json");
    let original = b"{\"dark_mode\": false, \"font_set\": \"system\",".to_vec();
    std::fs::write(&path, &original).expect("seed settings.json");
    let mut core = test_support::editor::core::test_core(directory.path());
    assert!(core.settings().unreadable().is_some());
    assert!(matches!(
        core.set_setting("dark_mode", json!(true)),
        Err(SetSettingError::Unreadable { .. })
    ));
    assert_eq!(std::fs::read(&path).expect("settings.json kept"), original);

    std::fs::write(&path, b"{\"dark_mode\": false, \"font_set\": \"system\"}")
        .expect("user repairs settings.json");
    assert!(matches!(
        core.set_setting("dark_mode", json!(true)),
        Err(SetSettingError::Unreadable { .. })
    ));
    core.reload_settings();
    assert!(core.settings().unreadable().is_none());
    core.set_setting("dark_mode", json!(true))
        .expect("saves resume after recovery");
    settle(&mut core);
    let saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).expect("settings.json")).expect("json");
    assert_eq!(saved, json!({"dark_mode": true, "font_set": "system"}));
}

#[test]
fn a_settings_file_that_breaks_later_is_not_overwritten() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let path = directory.path().join("settings.json");
    let mut core = test_support::editor::core::test_core(directory.path());
    core.set_setting("dark_mode", json!(true))
        .expect("first save");
    settle(&mut core);
    std::fs::write(&path, b"not json").expect("another program breaks the file");
    core.set_setting("font_set", json!("system"))
        .expect("the value is taken while the file is read in the background");
    settle(&mut core);
    assert!(matches!(
        core.settings_save(),
        SettingsSave::Failed(failure) if matches!(**failure, SetSettingError::Unreadable { .. })
    ));
    assert_eq!(
        std::fs::read(&path).expect("settings.json kept"),
        b"not json"
    );
    assert!(core.settings().unreadable().is_some());
}

#[cfg(unix)]
#[derive(Debug, PartialEq, Eq)]
enum SettingsRelease {
    WhileWaiting,
    AfterGivingUp,
}

#[cfg(unix)]
#[test]
fn changing_a_setting_does_not_wait_for_a_slow_disk() {
    use std::io::Write as _;
    let directory = tempfile::tempdir().expect("temporary directory");
    let path = directory.path().join("settings.json");
    let mut core = test_support::editor::core::test_core(directory.path());
    assert!(
        std::process::Command::new("mkfifo")
            .arg(&path)
            .status()
            .expect("mkfifo")
            .success()
    );
    let (opened_tx, opened) = std::sync::mpsc::channel::<()>();
    let (release_tx, release) = std::sync::mpsc::channel::<()>();
    let slow_disk = std::thread::spawn({
        let path = path.clone();
        move || {
            let mut fifo = std::fs::OpenOptions::new()
                .write(true)
                .open(&path)
                .expect("open the slow settings.json");
            opened_tx.send(()).expect("the test waits for the open");
            let released = match release.recv_timeout(Duration::from_secs(10)) {
                Ok(()) => SettingsRelease::WhileWaiting,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => SettingsRelease::AfterGivingUp,
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    unreachable!("the test holds the release sender until it releases")
                }
            };
            fifo.write_all(b"{\"font_set\": \"system\"}")
                .expect("write the slow settings.json");
            released
        }
    });

    core.set_setting("dark_mode", json!(true))
        .expect("the change is taken at once");
    assert_eq!(core.settings().get("dark_mode"), Some(&json!(true)));
    assert!(matches!(core.settings_save(), SettingsSave::Saving));
    opened
        .recv_timeout(Duration::from_secs(10))
        .expect("the save reads settings.json in the background");
    release_tx.send(()).expect("the slow disk is still waiting");
    settle(&mut core);

    assert_eq!(
        slow_disk.join().expect("the slow disk finishes"),
        SettingsRelease::WhileWaiting
    );
    assert!(matches!(core.settings_save(), SettingsSave::Saved));
    let saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).expect("settings.json")).expect("json");
    assert_eq!(saved, json!({"dark_mode": true, "font_set": "system"}));
    assert_eq!(core.settings().get("font_set"), Some(&json!("system")));
}

#[cfg(unix)]
#[test]
fn a_setting_that_cannot_be_saved_says_why_and_goes_back() {
    use std::os::unix::fs::PermissionsExt as _;
    let directory = tempfile::tempdir().expect("temporary directory");
    let path = directory.path().join("settings.json");
    std::fs::write(&path, b"{\"dark_mode\": false}").expect("seed settings.json");
    let mut core = test_support::editor::core::test_core(directory.path());
    let writable = std::fs::metadata(directory.path())
        .expect("folder metadata")
        .permissions();
    std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o555))
        .expect("make the settings folder read-only");

    core.set_setting("dark_mode", json!(true))
        .expect("the change is taken at once");
    settle(&mut core);
    std::fs::set_permissions(directory.path(), writable).expect("restore the settings folder");

    assert!(matches!(
        core.settings_save(),
        SettingsSave::Failed(failure)
            if matches!(&**failure, SetSettingError::Save { key, .. } if key == "dark_mode")
    ));
    assert_eq!(core.settings().get("dark_mode"), Some(&json!(false)));
    let saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).expect("settings.json")).expect("json");
    assert_eq!(saved, json!({"dark_mode": false}));
}

#[test]
fn two_editors_changing_different_settings_keep_both() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let mut first = test_support::editor::core::test_core(directory.path());
    let mut second = test_support::editor::core::test_core(directory.path());
    first
        .set_setting("dark_mode", json!(false))
        .expect("first save");
    settle(&mut first);
    second
        .set_setting("font_set", json!("system"))
        .expect("second save");
    settle(&mut second);
    let saved: serde_json::Value = serde_json::from_slice(
        &std::fs::read(directory.path().join("settings.json")).expect("settings.json"),
    )
    .expect("json");
    assert_eq!(saved, json!({"dark_mode": false, "font_set": "system"}));
}

fn forge(core: &mut Core, id: &str) -> HostId {
    forge_at(core, id, "127.0.0.1:1")
}

fn forge_at(core: &mut Core, id: &str, address: &str) -> HostId {
    let config = HostConfig {
        name: id.to_owned(),
        address: address.to_owned(),
        ..test_support::editor::core::remote_host(id)
    };
    test_support::editor::core::connect(core, &config);
    config.id
}

fn new_thread(host: &HostId) -> Screen {
    Screen::NewThread {
        host: host.clone(),
        project: None,
    }
}

#[test]
fn settings_opened_after_going_back_edit_the_forge_on_screen() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let mut core = test_support::editor::core::test_core(directory.path());
    let first = forge(&mut core, "first-forge");
    let second = forge(&mut core, "second-forge");

    core.navigate(new_thread(&first));
    core.navigate(new_thread(&second));
    core.go_back();
    assert_eq!(core.screen(), &new_thread(&first));
    core.navigate(Screen::Settings(SettingsPage::GlobalPrompt));

    assert_eq!(
        core.active_host().map(|host| host.id.clone()),
        Some(first),
        "Settings must edit the Forge whose workspace the user went back to"
    );
}

#[test]
fn removing_a_forge_drops_it_from_back_navigation() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let mut core = test_support::editor::core::test_core(directory.path());
    let kept = forge(&mut core, "kept-forge");
    let removed = forge(&mut core, "removed-forge");

    core.navigate(new_thread(&kept));
    core.navigate(Screen::Thread {
        host: removed.clone(),
        thread: ThreadId("removed-thread".into()),
    });
    core.navigate(Screen::Settings(SettingsPage::Hosts));
    core.remove_host(&removed)
        .expect("the pairing is forgotten");

    for _ in 0..4 {
        assert_ne!(
            core.screen().host(),
            Some(&removed),
            "Back reopened a screen of the removed Forge"
        );
        core.go_back();
    }
    assert_eq!(core.screen(), &new_thread(&kept));
}

#[test]
fn stored_settings_that_break_their_declaration_are_ignored_everywhere() {
    let directory = tempfile::tempdir().expect("temporary directory");
    std::fs::write(
        directory.path().join("settings.json"),
        br#"{"dark_mode": "false", "streaming_mode": "fast", "graphics_vsync": false, "font_set": "system"}"#,
    )
    .expect("seed settings.json");
    let mut core = test_support::editor::core::test_core(directory.path());

    assert_eq!(
        core.settings().get("dark_mode"),
        None,
        "a string where the theme takes a boolean is not the stored theme"
    );
    assert!(core.settings().rejected("dark_mode").is_some());
    assert_eq!(core.settings().get("streaming_mode"), None);
    assert!(core.settings().rejected("streaming_mode").is_some());
    assert_eq!(core.settings().get("graphics_vsync"), Some(&json!(false)));
    assert_eq!(core.settings().get("font_set"), Some(&json!("system")));

    assert!(matches!(
        core.set_setting("streaming_mode", json!("fast")),
        Err(SetSettingError::Invalid { .. })
    ));
    core.set_setting("dark_mode", json!(false))
        .expect("a valid value replaces the broken one");
    assert_eq!(core.settings().get("dark_mode"), Some(&json!(false)));
    assert!(core.settings().rejected("dark_mode").is_none());
}

#[test]
fn opening_a_thread_its_forge_cannot_send_says_why() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let mut core = test_support::editor::core::test_core(directory.path());
    let refusing = test_support::net::ClosingListener::bind();
    let host = forge_at(&mut core, "refusing-forge", &refusing.address().to_string());
    let thread = ThreadId("unknown-thread".into());
    core.navigate(Screen::Thread {
        host: host.clone(),
        thread: thread.clone(),
    });

    let unavailable = test_support::wait::wait_for(
        "the failed thread lookup reaches the screen",
        Duration::from_secs(20),
        || {
            core.drain_with(|_, _| {});
            core.host(&host)
                .and_then(|forge| forge.thread_unavailable(&thread))
                .cloned()
        },
    );
    let ThreadUnavailable::Failed(error) = &unavailable else {
        panic!("the lookup failed rather than finding the thread deleted: {unavailable:?}");
    };
    assert!(
        error.to_string().contains("unknown-thread"),
        "the logged error names the thread: {error}"
    );
    let shown = unavailable.problem().headline().to_owned();
    assert!(
        shown.starts_with("Couldn't load this thread. ") && !shown.contains("unknown-thread"),
        "the message says why in words, without the error chain: {shown}"
    );
}

#[cfg(unix)]
#[test]
fn settings_edit_the_forge_on_screen_when_the_last_forge_cannot_be_saved() {
    use std::os::unix::fs::PermissionsExt as _;
    let directory = tempfile::tempdir().expect("temporary directory");
    let mut core = test_support::editor::core::test_core(directory.path());
    let first = forge(&mut core, "first-forge");
    let _second = forge(&mut core, "second-forge");
    std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o500))
        .expect("make the data directory read-only");

    core.navigate(new_thread(&first));
    core.navigate(Screen::Settings(SettingsPage::GlobalPrompt));
    let active = core.active_host().map(|host| host.id.clone());

    std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700))
        .expect("restore the data directory");
    assert_eq!(
        active,
        Some(first),
        "a failed save of the last Forge must not move Settings to another Forge"
    );
}

#[test]
fn turning_the_relay_off_disconnects_relayed_forges_until_it_is_turned_back_on() {
    let mut stubbed = test_support::editor::core::StubbedHost::start(
        test_support::editor::forge::empty_state(),
        axum::Router::new(),
    );

    stubbed.core.account_mut().set_relay_enabled(false);
    stubbed.settle("the relayed Forge to disconnect", |core, host| {
        core.host(host).is_none() && !core.machine_connecting(&host.0)
    });

    stubbed.core.account_mut().set_relay_enabled(true);
    stubbed.settle("the Forge to reconnect through the Relay", |core, host| {
        core.host(host).is_some_and(editor_core::HostData::is_live)
    });
}

#[test]
fn a_relayed_forge_whose_key_changed_is_refused_instead_of_reconnected() {
    let mut stubbed = test_support::editor::core::StubbedHost::start(
        test_support::editor::forge::empty_state(),
        axum::Router::new(),
    );
    test_support::editor::core::change_machine_key(
        &stubbed.core,
        &stubbed.host,
        "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB",
    );
    stubbed.core.account_mut().set_relay_enabled(false);
    stubbed.settle("the relayed Forge to disconnect", |core, host| {
        core.host(host).is_none()
    });
    stubbed.core.account_mut().refresh();
    stubbed.settle("the account to list the new key", |core, host| {
        core.account().profile().is_some_and(|profile| {
            profile.machines.iter().any(|machine| {
                machine.id == host.0
                    && machine.public_key.x == "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB"
            })
        })
    });
    stubbed.core.account_mut().set_relay_enabled(true);
    stubbed.settle("the changed key to be refused", |core, _| {
        core.account()
            .last_error()
            .is_some_and(|problem| problem.headline().contains("key changed"))
    });
    assert!(
        stubbed.core.host(&stubbed.host).is_none()
            && !stubbed.core.machine_connecting(&stubbed.host.0),
        "the Editor dialed a Forge whose key no longer matches the one it pinned"
    );
}

#[test]
fn a_relayed_forge_that_failed_to_open_is_dialled_again_without_a_click() {
    let mut stubbed = test_support::editor::core::StubbedHost::start(
        test_support::editor::forge::empty_state(),
        axum::Router::new(),
    );
    let account = stubbed
        .core
        .account()
        .profile()
        .expect("invariant: a component-test Core is signed in")
        .account_id
        .clone();
    stubbed.core.account_mut().set_relay_enabled(false);
    stubbed.settle("the relayed Forge to disconnect", |core, host| {
        core.host(host).is_none()
    });
    test_support::editor::account::refuse_relay_dials(&account, &stubbed.host.0, 1);
    stubbed.core.account_mut().set_relay_enabled(true);
    stubbed.settle("the refused dial to be reported", |core, _| {
        core.account().last_error().is_some_and(|problem| {
            problem
                .headline()
                .contains("Couldn't connect to Forge on Stub")
        })
    });
    stubbed.settle("the Forge to be dialled again", |core, host| {
        core.host(host).is_some()
    });
}

#[test]
fn focus_and_sync_leave_a_refused_relay_alone_until_a_manual_retry() {
    use test_support::editor::account::{TicketRefusal, refuse_next_ticket};
    for (refusal, reason) in [
        (TicketRefusal::Quota, "remote data"),
        (TicketRefusal::Forbidden, "removed"),
    ] {
        let mut stubbed = test_support::editor::core::StubbedHost::start(
            test_support::editor::forge::empty_state(),
            axum::Router::new(),
        );
        stubbed.core.account_mut().set_relay_enabled(false);
        stubbed.settle("the Forge to disconnect", |core, host| {
            core.host(host).is_none()
        });
        let account = &stubbed.core.account().profile().unwrap().account_id;
        refuse_next_ticket(account, refusal);
        stubbed.core.account_mut().set_relay_enabled(true);
        stubbed.settle("the refused ticket to be reported", |core, _| {
            core.account().last_error().is_some()
        });
        let headline = stubbed
            .core
            .account()
            .last_error()
            .unwrap()
            .headline()
            .to_owned();
        stubbed.core.reconnect_now();
        assert!(
            !stubbed.core.machine_connecting(&stubbed.host.0),
            "focus retried {refusal:?}"
        );
        stubbed.core.account_mut().refresh();
        test_support::wait::wait_until("the account to refresh", Duration::from_secs(10), || {
            stubbed.core.drain().iter().any(|event| {
                matches!(
                    event,
                    editor_core::CoreEvent::Account(editor_core::AccountEvent::Synced)
                )
            })
        });
        assert!(
            !stubbed.core.machine_connecting(&stubbed.host.0)
                && stubbed.core.host(&stubbed.host).is_none(),
            "sync retried {refusal:?}"
        );
        assert!(headline.contains(reason), "{headline}");
        stubbed.core.connect_machine(&stubbed.host.0);
        stubbed.settle("the requested reconnection", |core, host| {
            core.host(host).is_some_and(editor_core::HostData::is_live)
        });
    }
}

fn joins_while_the_editor_is_open(notice: impl FnOnce(&mut Core)) {
    let mut stubbed = test_support::editor::core::StubbedHost::start(
        test_support::editor::forge::empty_state(),
        axum::Router::new(),
    );
    let server = test_support::editor::core::stub_host("server", "Server", &stubbed.forge);
    test_support::editor::core::join_account(&stubbed.core, &server);

    notice(&mut stubbed.core);

    stubbed.settle("the new computer to connect", |core, host| {
        core.host(&server.id).is_some() && core.host(host).is_some()
    });
}

#[test]
fn a_computer_that_joined_the_account_connects_when_the_editor_gets_focus() {
    joins_while_the_editor_is_open(Core::reconnect_now);
}

#[test]
fn a_computer_that_joined_the_account_connects_when_computers_opens() {
    joins_while_the_editor_is_open(|core| {
        core.navigate(Screen::Settings(SettingsPage::Hosts));
    });
}

fn account_id(core: &Core) -> String {
    core.account()
        .profile()
        .expect("invariant: a component-test Core is signed in")
        .account_id
        .clone()
}

fn shown_names(core: &Core, host: &HostId) -> [Option<String>; 3] {
    [
        core.account()
            .machines()
            .into_iter()
            .find(|machine| machine.id == host.0)
            .map(|machine| machine.label),
        core.hosts()
            .find(|(config, _)| config.id == *host)
            .map(|(config, _)| config.name.clone()),
        core.host(host).map(|host| host.name.clone()),
    ]
}

fn label(text: &str) -> artisan_account::network::machine_label::MachineLabel {
    artisan_account::network::machine_label::MachineLabel::parse(text).expect("a usable name")
}

#[test]
fn renaming_a_computer_changes_its_name_everywhere_without_reconnecting() {
    let mut stubbed = test_support::editor::core::StubbedHost::start(
        test_support::editor::forge::empty_state(),
        axum::Router::new(),
    );
    let instance = stubbed.host().instance();
    let machine = stubbed.host.0.clone();
    stubbed
        .core
        .account_mut()
        .rename_machine(machine, label("  Studio Mac "));
    stubbed.settle("the new name", |core, host| {
        shown_names(core, host) == [const { "Studio Mac" }; 3].map(|name| Some(name.to_owned()))
    });
    assert_eq!(stubbed.host().instance(), instance);
    assert!(stubbed.host().is_live());
}

#[test]
fn renaming_this_computer_keeps_the_new_name_in_its_saved_pairing() {
    let mut stubbed = test_support::editor::core::StubbedHost::start_on_this_computer(
        test_support::editor::forge::empty_state(),
        axum::Router::new(),
        editor_core::Clock::system(),
    );
    let machine = stubbed.host.0.clone();
    stubbed
        .core
        .account_mut()
        .rename_machine(machine, label("Workbench"));
    stubbed.settle("the new name", |core, host| {
        shown_names(core, host) == [const { "Workbench" }; 3].map(|name| Some(name.to_owned()))
    });
    let saved = editor_core::EditorFiles {
        dir: stubbed.directory.path().to_owned(),
    }
    .hosts()
    .expect("read the saved pairings");
    assert_eq!(saved.hosts[0].name, "Workbench");
}

#[test]
fn a_name_changed_on_another_device_appears_while_computers_is_open() {
    let mut stubbed = test_support::editor::core::StubbedHost::start(
        test_support::editor::forge::empty_state(),
        axum::Router::new(),
    );
    assert!(test_support::editor::account::rename_machine(
        &account_id(&stubbed.core),
        &stubbed.host.0,
        "Studio Mac",
    ));
    stubbed.core.navigate(Screen::Settings(SettingsPage::Hosts));
    stubbed.settle("the name from the other device", |core, host| {
        shown_names(core, host) == [const { "Studio Mac" }; 3].map(|name| Some(name.to_owned()))
    });
}

#[test]
fn a_refused_rename_says_so_and_keeps_the_name() {
    let mut stubbed = test_support::editor::core::StubbedHost::start(
        test_support::editor::forge::empty_state(),
        axum::Router::new(),
    );
    test_support::editor::account::forget_machine(&account_id(&stubbed.core), &stubbed.host.0);
    let machine = stubbed.host.0.clone();
    stubbed
        .core
        .account_mut()
        .rename_machine(machine, label("Studio Mac"));
    stubbed.settle("the refusal", |core, _| {
        core.account()
            .last_error()
            .is_some_and(|problem| problem.headline() == "Couldn't rename this computer.")
    });
    assert_eq!(
        shown_names(&stubbed.core, &stubbed.host),
        [const { "Stub" }; 3].map(|name| Some(name.to_owned()))
    );
}

#[test]
fn a_group_opened_in_the_model_picker_stays_open_after_the_editor_restarts() {
    use artisan_api::EngineId;
    let directory = tempfile::tempdir().unwrap();
    let mut core = test_support::editor::core::test_core(directory.path());
    core.remember_model_group(EngineId::OpenCode, "Anthropic".into(), true);
    core.remember_model_group(EngineId::OpenCode, "OpenAI".into(), true);
    core.remember_model_group(EngineId::OpenCode, "Anthropic".into(), false);
    let chosen = core.model_groups().clone();
    drop(core);
    let core = test_support::editor::core::reopen_core(directory.path());
    assert_eq!(core.model_groups(), &chosen);
    assert_eq!(
        chosen[&EngineId::OpenCode],
        [("Anthropic".to_owned(), false), ("OpenAI".to_owned(), true)].into()
    );
}
