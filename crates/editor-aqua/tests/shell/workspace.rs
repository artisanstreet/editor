use artisan_api::tls::{Identity, fingerprint};
use editor_aqua::core::{ForgeClient, HostConfig, HostId, HostKind, Screen};
use editor_aqua::shell::{
    host::ShellResources, selection::SelectionAllocator, workspace::Workspace,
};

fn host_config(fingerprint: &str) -> HostConfig {
    HostConfig {
        id: HostId("late-host".into()),
        name: "Late Forge".into(),
        address: "127.0.0.1:1".into(),
        fingerprint: fingerprint.to_owned(),
        kind: HostKind::Local,
    }
}

#[test]
fn start_waits_for_a_host_that_connects_after_the_workspace_mounts() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = test_support::editor::core::test_core(dir.path());
    let mut ui = ShellResources::new(1.0).unwrap().ui;
    let (mut workspace, _) = Workspace::new(
        &core,
        None,
        SelectionAllocator::default().workspace(),
        editor_aqua::composer::persistence::DraftSessions::open(
            &core.files().dir,
            editor_aqua::composer::shelf::DraftKeeper::ThisComputer,
        ),
    );

    workspace.finish_events(&mut core, &mut ui);
    assert_eq!(core.screen(), &Screen::Home);

    let identity = Identity::generate("workspace-test").unwrap();
    let fingerprint = fingerprint(identity.certificate_der().unwrap().as_ref());
    let config = host_config(&fingerprint);
    let client = ForgeClient::new(&config.address, &fingerprint, &identity).unwrap();
    test_support::editor::core::connect_client(&mut core, &config, client);
    workspace.finish_events(&mut core, &mut ui);
    assert_eq!(
        core.screen(),
        &Screen::NewThread {
            host: config.id.clone(),
            project: None
        }
    );
}

#[test]
fn sidebar_theme_changes_request_the_snapshot_sweep() {
    let directory = tempfile::tempdir().unwrap();
    let mut core = test_support::editor::core::test_core(directory.path());
    let (mut workspace, _) = Workspace::new(
        &core,
        None,
        SelectionAllocator::default().workspace(),
        editor_aqua::composer::persistence::DraftSessions::open(
            &core.files().dir,
            editor_aqua::composer::shelf::DraftKeeper::ThisComputer,
        ),
    );
    let emit = workspace.sidebar_emit();

    for dark in [false, true] {
        emit(editor_aqua::sidebar::view::ViewAction::SetDarkMode(dark));
        workspace.dispatch_actions(&mut core);

        assert_eq!(
            core.settings().get("dark_mode"),
            Some(&serde_json::Value::Bool(dark))
        );
        assert_eq!(workspace.take_theme_transition(), Some(dark));
        assert_eq!(workspace.take_theme_transition(), None);
    }
}

#[test]
fn a_sent_new_thread_only_takes_over_while_the_user_is_still_composing_it() {
    use artisan_api::ThreadId;
    use editor_aqua::core::SettingsPage;
    use editor_aqua::shell::workspace::Followed;

    let dir = tempfile::tempdir().unwrap();
    let mut core = test_support::editor::core::test_core(dir.path());
    let identity = Identity::generate("accepted-send").unwrap();
    let fingerprint = fingerprint(identity.certificate_der().unwrap().as_ref());
    let config = host_config(&fingerprint);
    let client = ForgeClient::new(&config.address, &fingerprint, &identity).unwrap();
    test_support::editor::core::connect_client(&mut core, &config, client);
    let composing = Screen::NewThread {
        host: config.id.clone(),
        project: None,
    };
    let sent = ThreadId::from("sent-thread");
    let opened = Screen::Thread {
        host: config.id.clone(),
        thread: sent.clone(),
    };

    core.navigate(composing.clone());
    assert_eq!(
        Workspace::follow_sent(&mut core, &config.id, &sent, &[]),
        Followed::Navigated
    );
    assert_eq!(core.screen(), &opened);

    core.navigate(composing.clone());
    core.navigate(Screen::Settings(SettingsPage::General));
    assert_eq!(
        Workspace::follow_sent(&mut core, &config.id, &sent, &[]),
        Followed::BehindSettings
    );
    assert_eq!(core.screen(), &Screen::Settings(SettingsPage::General));
    core.close_settings();
    assert_eq!(core.screen(), &opened);

    core.navigate(composing);
    core.navigate(Screen::Marketplace);
    assert_eq!(
        Workspace::follow_sent(&mut core, &config.id, &sent, &[]),
        Followed::Stayed
    );
    assert_eq!(core.screen(), &Screen::Marketplace);
    let failed = ThreadId::from("failed-thread");
    core.navigate(Screen::Thread {
        host: config.id.clone(),
        thread: failed.clone(),
    });
    assert_eq!(
        Workspace::follow_sent(&mut core, &config.id, &sent, std::slice::from_ref(&failed)),
        Followed::Navigated,
        "a retry under a new thread id moves off the failed thread it replaces"
    );
    assert_eq!(core.screen(), &opened);
    let other = Screen::Thread {
        host: config.id.clone(),
        thread: ThreadId::from("unrelated"),
    };
    core.navigate(other.clone());
    assert_eq!(
        Workspace::follow_sent(&mut core, &config.id, &sent, std::slice::from_ref(&failed)),
        Followed::Stayed
    );
    assert_eq!(core.screen(), &other);
}
