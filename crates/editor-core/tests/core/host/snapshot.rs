use artisan_api::{Project, State, Thread, ThreadId};
use editor_core::{HostConfig, HostKind};
use std::time::Duration;
use test_support::editor::core::{StubbedHost, connect, test_core};
use test_support::editor::forge::empty_state;
use test_support::wait::wait_until;

const SAVED_WITHIN: Duration = Duration::from_secs(10);

fn thread(id: &str, title: &str) -> Thread {
    serde_json::from_value(serde_json::json!({
        "id": id,
        "project_id": "project",
        "title": title,
        "config": {"engine": "claude"},
        "activity_seq": 1,
        "read_seq": 0,
        "seq": 1,
        "created_at": 0,
        "updated_at": 0,
        "archived": false,
    }))
    .expect("thread")
}

fn project() -> Project {
    serde_json::from_value(serde_json::json!({
        "id": "project",
        "name": "island-demo",
        "path": "/work/island-demo",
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
            std::fs::read_to_string(&snapshot)
                .is_ok_and(|saved| saved.contains("Photorealistic water"))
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

    let mut core = test_core(directory.path());
    let offline = HostConfig {
        id: host.clone(),
        name: "studio-pc".into(),
        address: "127.0.0.1:1".into(),
        fingerprint: "0".repeat(64),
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
}
