use crate::server::handle;
use crate::validation::validate;
use crate::{ArtisanMcp, ToolSet as _};
use artisan_api::{CreateProject, CreateThread, EngineConfig, EngineId, ProjectId, ThreadId};
use forge_engines::Engines;
use forge_runs::Hub;
use forge_store::Store;
use serde_json::{Value, json};
use std::collections::BTreeMap;

async fn call(mcp: &ArtisanMcp, caller: &ThreadId, name: &str, arguments: Value) -> Value {
    let reply = handle(
        mcp,
        &forge_runs::GatewayCaller { thread: caller.clone(), ended: tokio_util::sync::CancellationToken::new(), acting: forge_runs::Acting::Run { stopped: tokio_util::sync::CancellationToken::new() } },
        json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":arguments}}),
    )
    .await
    .unwrap();
    assert_eq!(reply["result"]["isError"], false, "{name}: {reply}");
    reply["result"]["structuredContent"].clone()
}

struct Fixture {
    _directory: tempfile::TempDir,
    hub: Hub,
    mcp: ArtisanMcp,
    threads: Vec<ThreadId>,
    item: artisan_api::ItemId,
}

async fn fixture(root: &str) -> Fixture {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(&directory.path().join("store")).unwrap();
    let project = ProjectId::new();
    store
        .create_project(CreateProject {
            id: project.clone(),
            path: root.into(),
            name: Some("editor".into()),
        })
        .await
        .unwrap();
    let mut threads = Vec::new();
    for title in ["Diagrams", "Gradients"] {
        let id = ThreadId::new();
        store
            .create_thread(CreateThread {
                id: id.clone(),
                project_id: project.clone(),
                config: EngineConfig::new(EngineId::Codex),
                title: Some(title.into()),
                parent_thread_id: None,
                spawned_by: None,
            })
            .await
            .unwrap();
        threads.push(id);
    }
    let item = store
        .upsert_item(forge_store::NewItem {
            id: artisan_api::ItemId::new(),
            thread_id: threads[0].clone(),
            run_id: None,
            parent_id: None,
            native_id: None,
            status: artisan_api::Status::Done,
            kind: artisan_api::ItemKind::AssistantMessage {
                text: "done".into(),
                phase: artisan_api::Phase::Final,
            },
        })
        .await
        .unwrap();
    let hub = Hub::new(
        store,
        Engines::new(directory.path()),
        directory.path().to_path_buf(),
    );
    let mcp = ArtisanMcp::new(hub.clone(), crate::machines::Machines::Unenrolled);
    Fixture {
        _directory: directory,
        hub,
        mcp,
        threads,
        item: item.id,
    }
}

#[tokio::test]
async fn a_long_plan_previews_only_the_first_steps_and_reads_the_full_list_in_order() {
    use artisan_api::{ItemId, ItemKind, PlanStep, Status, StepStatus};

    let fixture = fixture().await;
    fixture.hub.stop(std::time::Duration::from_secs(5)).await;
    let store = fixture.hub.store();
    let steps = (0..257)
        .map(|index| PlanStep {
            text: format!("Step {index} 🦊").into(),
            status: StepStatus::Pending,
        })
        .collect::<Vec<_>>();
    let plan = store
        .upsert_item(forge_store::NewItem {
            id: ItemId::new(),
            thread_id: fixture.threads[0].clone(),
            run_id: None,
            parent_id: None,
            native_id: None,
            status: Status::Done,
            kind: ItemKind::Plan {
                steps: steps.into(),
                proposal: None,
                approval: None,
            },
        })
        .await
        .unwrap();
    let options = crate::transcript::Options {
        whole: false,
        output: true,
    };
    let before = store.read_count();
    let preview =
        crate::transcript::render(store, std::slice::from_ref(&plan), &options, String::new())
            .await
            .unwrap();
    assert!(preview.contains("Step 49 🦊\n_207 more steps"));
    assert!(!preview.contains("Step 50 🦊"));
    assert_eq!(store.read_count() - before, 1);

    let before = store.read_count();
    let full = super::read_item(&fixture.hub, &plan, &json!({}))
        .await
        .unwrap();
    assert_eq!(store.read_count() - before, 2);
    let visible = full["text"].as_str().unwrap();
    assert_eq!(full["total_bytes"], visible.len());
    assert!(full["next_offset"].is_null());
    let actual = visible
        .lines()
        .filter_map(|line| line.strip_prefix("- [Pending] "))
        .collect::<Vec<_>>();
    let expected = (0..257)
        .map(|index| format!("Step {index} 🦊"))
        .collect::<Vec<_>>();
    assert_eq!(actual, expected);
}

#[tokio::test]
async fn discovery_results_keep_the_contract_they_advertise() {
    let Fixture {
        _directory,
        hub,
        mcp,
        threads,
        item,
    } = fixture("/repo").await;
    let listed = handle(
        &mcp,
        &forge_runs::GatewayCaller {
            thread: threads[0].clone(),
            ended: tokio_util::sync::CancellationToken::new(),
            acting: forge_runs::Acting::Run {
                stopped: tokio_util::sync::CancellationToken::new(),
            },
        },
        json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
    )
    .await
    .unwrap();
    let schemas: BTreeMap<String, Value> = listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|tool| tool.get("outputSchema").is_some())
        .map(|tool| {
            (
                tool["name"].as_str().unwrap().to_owned(),
                tool["outputSchema"].clone(),
            )
        })
        .collect();
    let [me, peer] = [&threads[0], &threads[1]];
    let calls = [
        (me, "list_agents", json!({})),
        (me, "list_threads", json!({})),
        (me, "list_active_agents", json!({})),
        (me, "list_active_threads", json!({})),
        (me, "get_agent", json!({"agent":peer})),
        (me, "get_thread", json!({"thread":peer})),
        (
            me,
            "find_threads_touching_files",
            json!({"paths":["/repo/src/diagram.rs"]}),
        ),
        (me, "list_harnesses", json!({})),
        (me, "list_models", json!({"harness":"codex"})),
        (me, "read_thread_item", json!({"item":item})),
    ];
    let mut results = BTreeMap::new();
    for (caller, name, arguments) in calls {
        let result = call(&mcp, caller, name, arguments).await;
        validate(&schemas[name], &result, name, 0)
            .unwrap_or_else(|error| panic!("{name} broke its schema: {error}\n{result}"));
        results.insert(name, result);
    }
    hub.shutdown();

    let mut nameless = results["list_agents"].clone();
    nameless["workers"][0]
        .as_object_mut()
        .unwrap()
        .remove("thread");
    assert!(validate(&schemas["list_agents"], &nameless, "list_agents", 0).is_err());

    let mut unscoped = results["list_threads"].clone();
    unscoped.as_object_mut().unwrap().remove("scope");
    assert!(validate(&schemas["list_threads"], &unscoped, "list_threads", 0).is_err());
}

#[tokio::test]
async fn inspecting_an_agent_keeps_its_worker_when_the_thread_id_is_also_an_agent_id() {
    let fixture = fixture("/repo").await;
    let store = fixture.hub.store();
    let parent = store.thread(&fixture.threads[0]).await.unwrap().unwrap();
    for (agent, thread) in [("first-agent", "shared"), ("shared", "second-thread")] {
        let id = ThreadId::from(thread);
        let agent = store
            .upsert_item(forge_store::NewItem {
                id: artisan_api::ItemId::from(agent),
                thread_id: parent.id.clone(),
                run_id: None,
                parent_id: None,
                native_id: None,
                status: artisan_api::Status::Done,
                kind: artisan_api::ItemKind::Agent {
                    name: None,
                    description: "Review".into(),
                    prompt: None,
                    agent_id: None,
                    context_used: None,
                    model: None,
                    background: true,
                    result: None,
                    label: None,
                    engine: Some(parent.config.engine),
                    thread: Some(id.clone()),
                    machine: None,
                },
            })
            .await
            .unwrap();
        store
            .create_thread(CreateThread {
                id,
                project_id: parent.project_id.clone(),
                config: parent.config.clone(),
                title: None,
                parent_thread_id: Some(parent.id.clone()),
                spawned_by: Some(agent.id),
            })
            .await
            .unwrap();
    }
    let result = call(
        &fixture.mcp,
        &parent.id,
        "get_agent",
        json!({"agent":"first-agent"}),
    )
    .await;
    assert_eq!(result["worker"]["thread"], "shared", "{result}");
    assert!(
        matches!(
            super::resolve_agent(&fixture.hub, "shared", Some(&parent.project_id)).await,
            Err(super::AwarenessError::Worker { found: 2, .. })
        ),
        "a direct lookup of the shared ID must report both matches"
    );
    fixture.hub.shutdown();
}

#[tokio::test]
async fn a_thread_cannot_restart_an_unrelated_conversation() {
    let Fixture {
        _directory,
        hub,
        mcp,
        threads,
        ..
    } = fixture("/repo").await;
    let caller = forge_runs::GatewayCaller {
        thread: threads[0].clone(),
        ended: tokio_util::sync::CancellationToken::new(),
        acting: forge_runs::Acting::Run {
            stopped: tokio_util::sync::CancellationToken::new(),
        },
    };
    let peer = &threads[1];
    for (name, field) in [
        ("thread_send", "thread"),
        ("message_agent", "agent"),
        ("agent_message", "agent"),
        ("send_coordination_message", "recipient"),
    ] {
        let reply = handle(
            &mcp,
            &caller,
            json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":{(field):peer,"text":"Continue"}}}),
        ).await.unwrap();
        assert!(
            reply["error"]["code"] == -32602 || reply["result"]["isError"] == true,
            "{name}: {reply}"
        );
        if matches!(name, "agent_message" | "message_agent") {
            let reason = reply["result"]["content"][0]["text"].as_str().unwrap();
            assert!(reason.contains("list_agents"), "{reason}");
            assert!(
                reason.contains(&format!("parent={}", threads[0])),
                "{reason}"
            );
        }
        assert!(!hub.store().has_runnable_input(peer).await.unwrap());
        assert!(hub.store().latest_run(peer).await.unwrap().is_none());
    }
    hub.shutdown();
}

#[tokio::test]
async fn exact_paths_match_project_files_without_matching_the_same_suffix_in_a_dependency() {
    for (root, original, dependency) in [
        (
            "/work/repo",
            "/work/repo/src/paint.rs",
            "/work/repo/vendor/src/paint.rs",
        ),
        (
            r"C:\Repo",
            r"c:\Repo\Src\paint.rs",
            r"c:\Repo\vendor\src\paint.rs",
        ),
        (
            r"\\Server\Share\Repo",
            r"\\server\share\Repo\src\Paint.rs",
            r"\\server\share\Repo\vendor\src\paint.rs",
        ),
    ] {
        let fixture = fixture(root).await;
        let caller = &fixture.threads[0];
        for path in [original, dependency, "src/paint.rs", "./src/paint.rs"] {
            fixture
                .hub
                .store()
                .upsert_item(forge_store::NewItem {
                    id: artisan_api::ItemId::new(),
                    thread_id: caller.clone(),
                    run_id: None,
                    parent_id: None,
                    native_id: None,
                    status: artisan_api::Status::Done,
                    kind: artisan_api::ItemKind::Tool {
                        tool: artisan_api::ToolKind::Read {
                            path: path.into(),
                            range: None,
                        },
                        title: None,
                        output: None,
                        exit_code: None,
                        approval: None,
                    },
                })
                .await
                .unwrap();
        }
        let tool = "find_threads_touching_files";
        let page = call(
            &fixture.mcp,
            caller,
            tool,
            json!({"paths":[r".\src\lib\..\paint.rs"]}),
        )
        .await;
        let touches = page["activity"].as_array().unwrap();
        assert_eq!(touches.len(), 3, "{root}: {page}");
        assert!(
            touches
                .iter()
                .all(|touch| !touch["path"].as_str().unwrap().contains("vendor"))
        );
        let page = call(
            &fixture.mcp,
            caller,
            tool,
            json!({"scope":"host", "paths":[dependency]}),
        )
        .await;
        assert_eq!(page["activity"].as_array().unwrap().len(), 1, "{page}");
        let page = call(
            &fixture.mcp,
            caller,
            tool,
            json!({"scope":"host","match_mode":"contains","paths":["paint.rs"]}),
        )
        .await;
        assert_eq!(page["activity"].as_array().unwrap().len(), 4, "{page}");
        fixture.hub.shutdown();
    }
}

#[tokio::test]
async fn relative_paths_cannot_escape_their_project_or_guess_a_host_root() {
    let fixture = fixture("/repo").await;
    let caller = &fixture.threads[0];
    for (scope, path) in [
        ("host", "src/lib.rs"),
        ("project", "../src/lib.rs"),
        ("project", "src/../../other/lib.rs"),
        ("project", "C:src/lib.rs"),
    ] {
        let result = fixture
            .mcp
            .call(
                caller,
                "find_threads_touching_files",
                json!({"scope":scope,"paths":[path]}),
            )
            .await
            .unwrap_err();
        assert!(result.to_string().contains("project"), "{path}: {result}");
    }
    fixture.hub.shutdown();
}
