use artisan_api::{Project, State, Thread, ThreadId};
use editor_core::{HostConfig, HostKind};
use std::time::Duration;
use test_support::editor::core::{StubbedHost, connect, reopen_core, test_core};
use test_support::editor::forge::empty_state;
use test_support::wait::wait_until;

const SAVED_WITHIN: Duration = Duration::from_secs(10);

fn thread(id: &str, title: &str) -> Thread {
    Thread {
        title: Some(title.into()),
        read_seq: 0,
        ..test_support::editor::forge::thread(id, 1, 1)
    }
}

fn project() -> Project {
    serde_json::from_value(serde_json::json!({
        "id": "project",
        "name": "island-demo",
        "path": "/work/island-demo",
        "web_url": "https://github.com/artisanstreet/island-demo",
        "seq": 1,
        "created_at": 0,
    }))
    .expect("project")
}

#[test]
fn a_machine_that_is_offline_after_a_restart_still_lists_its_threads() {
    let state = State {
        projects: vec![project()],
        threads: vec![thread("water", "Photorealistic water")],
        ..empty_state()
    };
    let forge = StubbedHost::start(state, axum::Router::new());
    let host = forge.host.clone();
    let snapshot = forge
        .directory
        .path()
        .join("snapshots")
        .join("stub-forge.json");
    wait_until(
        "the Editor saves the machine's thread list",
        SAVED_WITHIN,
        || {
            std::fs::read_to_string(&snapshot).is_ok_and(|saved| {
                saved.starts_with('"') && !saved.contains("Photorealistic water")
            })
        },
    );
    let StubbedHost {
        core,
        forge,
        directory,
        ..
    } = forge;
    drop(core);
    drop(forge);

    let mut core = reopen_core(directory.path());
    let offline = HostConfig {
        id: host.clone(),
        name: "studio-pc".into(),
        address: "127.0.0.1:1".into(),
        fingerprint: "0".repeat(64).into(),
        kind: HostKind::Remote,
    };
    connect(&mut core, &offline);
    let restarted = core.host(&host).expect("the machine is back in the list");
    assert!(!restarted.is_live(), "the machine's Forge is gone");
    assert_eq!(
        restarted
            .threads
            .get(&ThreadId("water".into()))
            .and_then(|thread| thread.title.as_deref()),
        Some("Photorealistic water"),
        "the saved thread list stands in until the machine answers"
    );
    assert!(
        restarted
            .projects
            .values()
            .any(|project| project.name == "island-demo")
    );
    assert_eq!(
        restarted.repository_url(&artisan_api::ProjectId("project".into())),
        Some("https://github.com/artisanstreet/island-demo"),
        "projects stay grouped by repository before the machine answers"
    );
}

#[test]
fn a_thread_list_saved_before_prompt_times_is_read_again_instead_of_resumed() {
    for (prompted_at, resumes) in [(None, false), (Some(5), true)] {
        let forge = StubbedHost::start(
            State {
                head: 7,
                projects: vec![project()],
                threads: vec![Thread {
                    prompted_at,
                    ..thread("water", "Photorealistic water")
                }],
                ..empty_state()
            },
            axum::Router::new(),
        );
        let saved = forge.directory.path().join("snapshots/stub-forge.json");
        wait_until("the thread list reaches disk", SAVED_WITHIN, || {
            std::fs::read_to_string(&saved).is_ok_and(|text| text.starts_with('"'))
        });
        let StubbedHost {
            core,
            forge,
            directory,
            host,
        } = forge;
        drop(core);
        drop(forge);

        let mut core = reopen_core(directory.path());
        connect(
            &mut core,
            &HostConfig {
                id: host.clone(),
                name: "studio-pc".into(),
                address: "127.0.0.1:1".into(),
                fingerprint: "0".repeat(64).into(),
                kind: HostKind::Remote,
            },
        );
        let restarted = core.host(&host).expect("the machine is back in the list");
        assert_eq!(restarted.threads.len(), 1);
        assert_eq!(restarted.snapshot_head().is_some(), resumes);
    }
}

#[test]
fn machines_whose_ids_differ_only_in_punctuation_keep_their_own_thread_lists() {
    let directory = tempfile::tempdir().expect("create a test data folder");
    let machines = [
        ("studio/pc", "Slash work"),
        ("studio_pc", "Underscore work"),
    ];
    let forges: Vec<_> = machines
        .iter()
        .map(|(id, title)| {
            let state = State {
                projects: vec![project()],
                threads: vec![thread(id, title)],
                ..empty_state()
            };
            editor_core::runtime::runtime().block_on(test_support::editor::forge::StubForge::serve(
                state,
                axum::Router::new(),
            ))
        })
        .collect();
    let mut core = test_core(directory.path());
    for ((id, _), forge) in machines.iter().zip(&forges) {
        connect(
            &mut core,
            &test_support::editor::core::stub_host(id, id, forge),
        );
    }
    let saved = directory.path().join("snapshots");
    wait_until(
        "the Editor saves both machines' thread lists",
        SAVED_WITHIN,
        || {
            core.drain_with(|_, _| {});
            std::fs::read_dir(&saved).is_ok_and(|entries| {
                entries
                    .flatten()
                    .filter(|entry| {
                        std::fs::read_to_string(entry.path())
                            .is_ok_and(|text| text.starts_with('"'))
                    })
                    .count()
                    == machines.len()
            })
        },
    );
    drop(core);
    drop(forges);

    let mut core = reopen_core(directory.path());
    for (id, _) in machines {
        connect(
            &mut core,
            &HostConfig {
                id: editor_core::HostId(id.into()),
                name: id.into(),
                address: "127.0.0.1:1".into(),
                fingerprint: "0".repeat(64).into(),
                kind: HostKind::Remote,
            },
        );
    }
    for (id, title) in machines {
        let host = core
            .host(&editor_core::HostId(id.into()))
            .expect("the machine is back in the list");
        assert_eq!(
            host.threads
                .get(&ThreadId(id.into()))
                .and_then(|thread| thread.title.as_deref()),
            Some(title),
            "{id} lists its own saved threads"
        );
    }
}

#[test]
fn a_different_session_cannot_open_the_previous_users_sidebar() {
    let state = State {
        projects: vec![project()],
        threads: vec![thread("water", "Photorealistic water")],
        ..empty_state()
    };
    let StubbedHost {
        core,
        forge,
        directory,
        host,
    } = StubbedHost::start(state, axum::Router::new());
    let saved = directory.path().join("snapshots/stub-forge.json");
    wait_until("the sidebar reaches disk", SAVED_WITHIN, || {
        std::fs::read_to_string(&saved).is_ok_and(|text| text.starts_with('"'))
    });
    drop(core);
    drop(forge);
    let mut stranger = test_core(directory.path());
    connect(
        &mut stranger,
        &test_support::editor::core::remote_host(&host.0),
    );
    let restarted = stranger.host(&host).expect("same computer ID");
    assert!(restarted.threads.is_empty());
    assert!(restarted.projects.is_empty());
}

#[test]
fn replacing_a_machine_key_drops_the_live_connection_and_its_saved_threads() {
    let state = State {
        head: 1,
        projects: vec![project()],
        threads: vec![thread("water", "Private work")],
        ..empty_state()
    };
    let mut host = StubbedHost::start(state, axum::Router::new());
    let saved = host.directory.path().join("snapshots/stub-forge.json");
    wait_until("save the trusted computer", SAVED_WITHIN, || {
        std::fs::read_to_string(&saved).is_ok_and(|text| text.starts_with('"'))
    });
    test_support::editor::core::change_machine_key(
        &host.core,
        &host.host,
        "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB",
    );
    host.core.account_mut().refresh();
    host.settle("the Editor to revoke the changed computer", |core, id| {
        core.host(id).is_none()
            && core
                .account()
                .last_error()
                .is_some_and(|problem| problem.headline().contains("key changed"))
    });
    wait_until(
        "remove the revoked computer from disk",
        SAVED_WITHIN,
        || std::fs::read_to_string(&saved).is_ok_and(|text| text == "null"),
    );
}
