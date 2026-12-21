use super::*;
use crate::core::{ForgeClient, HostConfig, HostId, HostKind};
use crate::shell::{host::ShellResources, selection::SelectionAllocator};
use artisan_api::tls::{Identity, fingerprint};
use artisan_api::{EngineConfig, EngineId, Project, ProjectId, Thread, ThreadId};

fn seeded_workspace(
    thread_count: usize,
) -> (
    tempfile::TempDir,
    Core,
    HostId,
    Workspace,
    aqua::UiApp,
    aqua::images::ImageAssets,
) {
    let dir = tempfile::tempdir().unwrap();
    let mut core = test_support::editor::core::test_core(dir.path());
    let identity = Identity::generate("drain-bench").unwrap();
    let fp = fingerprint(identity.certificate_der().unwrap().as_ref());
    let config = HostConfig {
        id: HostId("bench-host".into()),
        name: "Bench Forge".into(),
        address: "127.0.0.1:1".into(),
        fingerprint: fp.clone(),
        kind: HostKind::Local,
    };
    let client = ForgeClient::new(&config.address, &fp, &identity).unwrap();
    test_support::editor::core::connect_client(&mut core, &config, client);
    let project_id = ProjectId::new();
    {
        let host = core.host_mut(&config.id).unwrap();
        host.projects.insert(
            project_id.clone(),
            Project {
                id: project_id.clone(),
                path: "/work/bench".into(),
                name: "bench".into(),
                seq: 1,
                created_at: 0,
                removed: false,
            },
        );
        for i in 0..thread_count {
            let seq = (i + 1) as u64;
            let id = ThreadId::from(format!("thread-{i:04}"));
            let offset = i64::try_from(i).unwrap() * 1_000;
            host.threads.insert(
                id.clone(),
                Thread {
                    id,
                    project_id: project_id.clone(),
                    title: Some(format!("Refactor subsystem component {i}")),
                    config: EngineConfig::new(EngineId::Claude),
                    activity_seq: seq,
                    activity_at: 1_000_000_000 - offset,
                    read_seq: seq,
                    marked_unread: false,
                    settled_seq: 0,
                    seq,
                    created_at: 0,
                    updated_at: 0,
                    archived: false,
                    parent_thread_id: None,
                    spawned_by: None,
                    parked_until: None,
                    background_work: false,
                },
            );
        }
    }
    core.navigate(Screen::NewThread {
        host: config.id.clone(),
        project: Some(project_id),
    });
    core.set_sidebar_visible(true);
    let resources = ShellResources::new(1.0).unwrap();
    let (workspace, _) = Workspace::new(&core, None, SelectionAllocator::default().workspace());
    (
        dir,
        core,
        config.id,
        workspace,
        resources.ui,
        resources.images,
    )
}

#[test]
fn burst_of_256_non_live_events_coalesces_titles_and_sidebar_sync() {
    let (_dir, mut core, host_id, mut workspace, mut ui, images) = seeded_workspace(500);
    workspace.finish_events(&mut core, &mut ui);
    workspace.drain_domains(&mut core, &images);

    let before_titles = workspace.titles.observe_calls();
    let before_sidebar = workspace.sidebar.sync_count();
    let before_settings = workspace.settings_sidebar.sync_count();
    assert_eq!(
        before_settings, 0,
        "hidden settings_sidebar must not sync on initial non-settings tick"
    );

    let events: Vec<CoreEvent> = (0..256)
        .map(|i| CoreEvent::Host {
            host: host_id.clone(),
            event: HostEvent::ThreadChanged {
                thread_id: ThreadId::from(format!("thread-{i:04}")),
            },
        })
        .collect();

    for event in &events {
        workspace.handle_domain_event(&mut core, event, true, &mut ui);
    }
    assert_eq!(
        workspace.titles.observe_calls(),
        before_titles,
        "handle_domain_event must defer Titles::observe until drain_domains"
    );
    assert_eq!(
        workspace.sidebar.sync_count(),
        before_sidebar,
        "handle_domain_event must defer sidebar.sync until drain_domains"
    );
    assert_eq!(
        workspace.settings_sidebar.sync_count(),
        before_settings,
        "handle_domain_event must not sync hidden settings_sidebar"
    );

    workspace.finish_events(&mut core, &mut ui);
    workspace.drain_domains(&mut core, &images);

    assert_eq!(
        workspace.titles.observe_calls() - before_titles,
        500,
        "Titles::observe must scan active host threads once per drain tick"
    );
    assert_eq!(
        workspace.sidebar.sync_count() - before_sidebar,
        1,
        "sidebar.sync must run at most once per drain tick"
    );
    assert_eq!(
        workspace.settings_sidebar.sync_count(),
        0,
        "settings_sidebar.sync must not run while outside Screen::Settings"
    );
}

#[test]
fn hidden_settings_sidebar_syncs_immediately_on_entering_settings() {
    let (_dir, mut core, host_id, mut workspace, mut ui, images) = seeded_workspace(25);
    workspace.finish_events(&mut core, &mut ui);
    workspace.drain_domains(&mut core, &images);
    assert_eq!(workspace.settings_sidebar.sync_count(), 0);

    let event = CoreEvent::Host {
        host: host_id,
        event: HostEvent::ThreadChanged {
            thread_id: ThreadId::from("thread-0001"),
        },
    };
    workspace.handle_domain_event(&mut core, &event, true, &mut ui);
    workspace.finish_events(&mut core, &mut ui);
    workspace.drain_domains(&mut core, &images);
    assert_eq!(workspace.settings_sidebar.sync_count(), 0);

    core.navigate(Screen::Settings(SettingsPage::General));
    workspace.handle_domain_event(&mut core, &CoreEvent::ScreenChanged, true, &mut ui);
    workspace.finish_events(&mut core, &mut ui);
    let causes = workspace.drain_domains(&mut core, &images);

    assert_eq!(
        workspace.settings_sidebar.sync_count(),
        1,
        "entering Screen::Settings must sync settings_sidebar before rendering"
    );
    assert_eq!(
        workspace.settings_sidebar.lists, workspace.sidebar.lists,
        "settings_sidebar lists must match the main sidebar on entry"
    );
    assert!(
        !causes.is_empty(),
        "entering settings and syncing settings_sidebar must report invalidation"
    );
}

#[test]
fn idle_frames_skip_sidebar_and_settings_sidebar_sync() {
    let (_dir, mut core, _host_id, mut workspace, mut ui, images) = seeded_workspace(50);
    workspace.finish_events(&mut core, &mut ui);
    workspace.drain_domains(&mut core, &images);

    let sidebar_syncs = workspace.sidebar.sync_count();
    let settings_syncs = workspace.settings_sidebar.sync_count();
    let causes = workspace.drain_domains(&mut core, &images);
    assert_eq!(
        workspace.sidebar.sync_count(),
        sidebar_syncs,
        "idle frame must not rebuild sidebar lists"
    );
    assert_eq!(
        workspace.settings_sidebar.sync_count(),
        settings_syncs,
        "idle frame must not rebuild hidden settings_sidebar lists"
    );
    assert!(
        !causes
            .labels()
            .contains(&crate::shell::refresh::Cause::SidebarState.label()),
        "idle frame must not report SidebarState: {:?}",
        causes.labels()
    );
    let now = workspace.clock.timestamp();
    assert!(!workspace.sidebar.drain(&mut core, now));
    assert!(!workspace.settings_sidebar.drain_hidden(&mut core));
    assert_eq!(workspace.sidebar.sync_count(), sidebar_syncs);
    assert_eq!(workspace.settings_sidebar.sync_count(), settings_syncs);

    core.navigate(Screen::Settings(SettingsPage::General));
    workspace.handle_domain_event(&mut core, &CoreEvent::ScreenChanged, true, &mut ui);
    workspace.finish_events(&mut core, &mut ui);
    workspace.drain_domains(&mut core, &images);

    let sidebar_syncs = workspace.sidebar.sync_count();
    let settings_syncs = workspace.settings_sidebar.sync_count();
    let causes = workspace.drain_domains(&mut core, &images);
    assert_eq!(workspace.sidebar.sync_count(), sidebar_syncs);
    assert_eq!(
        workspace.settings_sidebar.sync_count(),
        settings_syncs,
        "idle frame on settings screen must not rebuild settings_sidebar lists"
    );
    assert!(
        !causes
            .labels()
            .contains(&crate::shell::refresh::Cause::SidebarState.label()),
        "idle frame on settings screen must not report SidebarState: {:?}",
        causes.labels()
    );
    let now = workspace.clock.timestamp();
    assert!(!workspace.sidebar.drain(&mut core, now));
    assert!(!workspace.settings_sidebar.drain(&mut core, now));
    assert_eq!(workspace.sidebar.sync_count(), sidebar_syncs);
    assert_eq!(workspace.settings_sidebar.sync_count(), settings_syncs);
}

#[test]
fn repository_pending_coalesces_into_drain_domains() {
    let (_dir, mut core, _host_id, mut workspace, mut ui, images) = seeded_workspace(10);
    workspace.finish_events(&mut core, &mut ui);
    workspace.drain_domains(&mut core, &images);

    let before_sidebar = workspace.sidebar.sync_count();
    workspace.handle_event(&core, &CoreEvent::HostsChanged, true);
    workspace.finish_events(&mut core, &mut ui);
    assert_eq!(
        workspace.sidebar.sync_count(),
        before_sidebar,
        "finish_events must mark sidebar dirty instead of running a duplicate sync"
    );
    assert_eq!(workspace.settings_sidebar.sync_count(), 0);

    workspace.drain_domains(&mut core, &images);
    assert_eq!(workspace.sidebar.sync_count(), before_sidebar + 1);
    assert_eq!(workspace.settings_sidebar.sync_count(), 0);
}

#[test]
fn next_tick_rollover_triggers_sidebar_drain_sync() {
    let (_dir, mut core, host_id, mut workspace, mut ui, images) = seeded_workspace(5);
    let now = core.clock().timestamp();
    {
        let host = core.host_mut(&host_id).unwrap();
        let thread = host
            .threads
            .get_mut(&ThreadId::from("thread-0000"))
            .unwrap();
        thread.activity_at = now - 1_000;
        thread.settled_seq = thread.activity_seq;
    }
    workspace.finish_events(&mut core, &mut ui);
    workspace.drain_domains(&mut core, &images);

    let due = workspace
        .sidebar
        .next_tick()
        .expect("recent settled thread should schedule a next_tick age rollover");
    let before = workspace.sidebar.sync_count();
    assert!(
        !workspace.sidebar.drain(&mut core, due - 1),
        "drain before next_tick must skip sync"
    );
    assert_eq!(workspace.sidebar.sync_count(), before);

    assert!(
        workspace.sidebar.drain(&mut core, due),
        "drain at next_tick must sync and update visible age buckets"
    );
    assert_eq!(workspace.sidebar.sync_count(), before + 1);
}

#[test]
fn hidden_settings_sidebar_drains_async_completions_without_sync() {
    let (_dir, mut core, host_id, mut workspace, mut ui, images) = seeded_workspace(5);
    core.navigate(Screen::Settings(SettingsPage::General));
    workspace.handle_domain_event(&mut core, &CoreEvent::ScreenChanged, true, &mut ui);
    workspace.finish_events(&mut core, &mut ui);
    workspace.drain_domains(&mut core, &images);
    let syncs_after_open = workspace.settings_sidebar.sync_count();
    assert_eq!(syncs_after_open, 1);

    core.navigate(Screen::NewThread {
        host: host_id,
        project: None,
    });
    workspace.handle_domain_event(&mut core, &CoreEvent::ScreenChanged, true, &mut ui);
    workspace.finish_events(&mut core, &mut ui);
    workspace.drain_domains(&mut core, &images);
    assert_eq!(workspace.settings_sidebar.sync_count(), syncs_after_open);

    workspace
        .settings_sidebar
        .settle(&mut core, &ThreadId::from("missing-thread"), 1);

    test_support::wait::wait_until(
        "hidden settings_sidebar drains its pending completion",
        std::time::Duration::from_secs(5),
        || {
            workspace.drain_domains(&mut core, &images);
            workspace.settings_sidebar.error.is_some()
        },
    );
    assert_eq!(
        workspace.settings_sidebar.sync_count(),
        syncs_after_open,
        "draining completions while hidden must not call settings_sidebar.sync"
    );

    core.navigate(Screen::Settings(SettingsPage::General));
    workspace.handle_domain_event(&mut core, &CoreEvent::ScreenChanged, true, &mut ui);
    workspace.finish_events(&mut core, &mut ui);
    workspace.drain_domains(&mut core, &images);
    assert_eq!(
        workspace.settings_sidebar.sync_count(),
        syncs_after_open + 1,
        "re-entering settings must sync settings_sidebar"
    );
    assert!(workspace.settings_sidebar.error.is_some());
}

#[test]
fn benchmark_burst_256_events_500_threads() {
    let (_dir, mut core, host_id, mut workspace, mut ui, images) = seeded_workspace(500);
    workspace.finish_events(&mut core, &mut ui);
    workspace.drain_domains(&mut core, &images);

    let events: Vec<CoreEvent> = (0..256)
        .map(|i| CoreEvent::Host {
            host: host_id.clone(),
            event: HostEvent::ThreadChanged {
                thread_id: ThreadId::from(format!("thread-{i:04}")),
            },
        })
        .collect();

    let run_burst = |workspace: &mut Workspace, core: &mut Core, ui: &mut aqua::UiApp| {
        let start = std::time::Instant::now();
        for event in &events {
            workspace.handle_domain_event(core, event, true, ui);
        }
        workspace.finish_events(core, ui);
        workspace.drain_domains(core, &images);
        start.elapsed()
    };

    let _: std::time::Duration = run_burst(&mut workspace, &mut core, &mut ui);
    let mut no_search_runs: Vec<_> = (0..5)
        .map(|_| run_burst(&mut workspace, &mut core, &mut ui))
        .collect();
    no_search_runs.sort();
    let no_search = no_search_runs[2];

    workspace
        .sidebar
        .search
        .borrow_mut()
        .set_text("subsystem 42");
    workspace.sidebar.sync(&core, core.clock().timestamp());
    let _: std::time::Duration = run_burst(&mut workspace, &mut core, &mut ui);
    let mut with_search_runs: Vec<_> = (0..5)
        .map(|_| run_burst(&mut workspace, &mut core, &mut ui))
        .collect();
    with_search_runs.sort();
    let with_search = with_search_runs[2];

    assert!(
        no_search < std::time::Duration::from_millis(50),
        "256-event burst without search regressed: {no_search:?}"
    );
    assert!(
        with_search < std::time::Duration::from_millis(100),
        "256-event burst with search regressed: {with_search:?}"
    );
}

#[test]
fn the_phone_title_follows_the_new_thread_while_the_sidebar_is_closed() {
    let (_dir, mut core, host, mut workspace, mut ui, images) = seeded_workspace(5);
    workspace.finish_events(&mut core, &mut ui);
    workspace.drain_domains(&mut core, &images);
    let syncs = workspace.sidebar.sync_count();
    core.set_sidebar_visible(false);
    for name in ["thread-0002", "thread-0004"] {
        let thread = ThreadId(name.to_owned());
        core.navigate(Screen::Thread {
            host: host.clone(),
            thread: thread.clone(),
        });
        workspace.handle_domain_event(&mut core, &CoreEvent::ScreenChanged, true, &mut ui);
        workspace.finish_events(&mut core, &mut ui);
        workspace.drain_domains(&mut core, &images);
        assert_eq!(workspace.sidebar.open, Some(thread));
        assert_eq!(workspace.sidebar.sync_count(), syncs);
    }
}
