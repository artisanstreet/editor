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
    let (workspace, _) = Workspace::new(
        &core,
        None,
        SelectionAllocator::default().workspace(),
        editor_aqua::composer::persistence::DraftSessions::open(
            &core.files().dir,
            editor_aqua::composer::shelf::DraftKeeper::ThisComputer,
        ),
    );
    (
        dir,
        core,
        config.id,
        workspace,
        resources.ui,
        resources.images,
    )
}

fn renamed(host: &HostId, thread: &str) -> CoreEvent {
    CoreEvent::Host {
        host: host.clone(),
        event: HostEvent::ThreadChanged {
            thread_id: ThreadId::from(thread),
            change: ThreadChange::Title,
        },
    }
}

#[test]
fn a_burst_of_renames_syncs_the_list_once_and_looks_only_at_the_renamed_threads() {
    let (_dir, mut core, host_id, mut workspace, mut ui, images) = seeded_workspace(500);
    workspace.finish_events(&mut core, &mut ui);
    workspace.drain_domains(&mut core, &images);
    let titles = workspace.titles.observe_calls();
    let syncs = workspace.sidebar.sync_count();

    for index in (0..40).chain(0..40) {
        let event = renamed(&host_id, &format!("thread-{index:04}"));
        workspace.handle_domain_event(&mut core, &event, true, &mut ui);
    }
    assert_eq!(workspace.titles.observe_calls(), titles);
    assert_eq!(workspace.sidebar.sync_count(), syncs);

    workspace.finish_events(&mut core, &mut ui);
    workspace.drain_domains(&mut core, &images);
    assert_eq!(
        workspace.titles.observe_calls() - titles,
        40,
        "each renamed thread is looked at once, the other 460 not at all"
    );
    assert_eq!(workspace.sidebar.sync_count() - syncs, 1);
}

#[test]
fn events_that_leave_the_list_alone_never_sync_it() {
    let (_dir, mut core, host_id, mut workspace, mut ui, images) = seeded_workspace(50);
    workspace.finish_events(&mut core, &mut ui);
    workspace.drain_domains(&mut core, &images);
    let syncs = workspace.sidebar.sync_count();
    let titles = workspace.titles.observe_calls();

    let thread_id = ThreadId::from("thread-0001");
    let events = [
        HostEvent::ImagesChanged,
        HostEvent::Changed(HostChange::EngineUsage),
        HostEvent::Changed(HostChange::Settings),
        HostEvent::Changed(HostChange::Activity),
        HostEvent::ThreadSummaryChanged {
            thread_id: thread_id.clone(),
            change: crate::core::SummaryChange::Work,
        },
        HostEvent::ThreadChanged {
            thread_id: thread_id.clone(),
            change: ThreadChange::Usage,
        },
        HostEvent::ThreadChanged {
            thread_id,
            change: ThreadChange::Tools,
        },
    ];
    for event in events {
        let event = CoreEvent::Host {
            host: host_id.clone(),
            event,
        };
        workspace.handle_domain_event(&mut core, &event, true, &mut ui);
    }
    workspace.finish_events(&mut core, &mut ui);
    let causes = workspace.drain_domains(&mut core, &images);
    assert_eq!(workspace.sidebar.sync_count(), syncs);
    assert_eq!(workspace.titles.observe_calls(), titles);
    assert!(
        !causes.labels().contains(&Cause::SidebarState.label()),
        "{:?}",
        causes.labels()
    );
}

#[test]
fn a_changed_host_list_syncs_the_sidebar_once_however_often_it_is_reported() {
    let (_dir, mut core, _host_id, mut workspace, mut ui, images) = seeded_workspace(10);
    workspace.finish_events(&mut core, &mut ui);
    workspace.drain_domains(&mut core, &images);
    let syncs = workspace.sidebar.sync_count();
    for _ in 0..8 {
        workspace.handle_event(&core, &CoreEvent::HostsChanged, true);
        workspace.handle_domain_event(&mut core, &CoreEvent::HostsChanged, true, &mut ui);
    }
    workspace.finish_events(&mut core, &mut ui);
    assert_eq!(workspace.sidebar.sync_count(), syncs);
    workspace.drain_domains(&mut core, &images);
    assert_eq!(workspace.sidebar.sync_count(), syncs + 1);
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
    }
    workspace.finish_events(&mut core, &mut ui);
    workspace.drain_domains(&mut core, &images);

    let due = workspace
        .sidebar
        .next_tick()
        .expect("a recently active thread should schedule the moment it leaves the list");
    let before = workspace.sidebar.sync_count();
    assert!(
        !workspace.sidebar.drain(&mut core, due - 1),
        "drain before next_tick must skip sync"
    );
    assert_eq!(workspace.sidebar.sync_count(), before);

    assert!(
        workspace.sidebar.drain(&mut core, due),
        "drain at next_tick must take the aged thread off the list"
    );
    assert_eq!(workspace.sidebar.sync_count(), before + 1);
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
                change: ThreadChange::Title,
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
