use artisan_api::{
    CreateProject, CreateThread, EditorReply, EngineConfig, EngineId, Event, ProjectId, ThreadId,
};
use forge_engines::Engines;
use forge_mcp::{ArtisanMcp, server};
use forge_runs::Hub;
use forge_store::Store;
use serde_json::{Value, json};
use std::time::Duration;

fn listed_servers() -> Value {
    json!([
        {
            "name": "search",
            "url": "https://alice:hunter2@api.example.com:8443/mcp?api_key=query-secret#fragment-secret"
        },
        {
            "name": "zap",
            "url": "https://mcp.example.com/api/mcp/s/9f8e7d6c5b4a39281706f5e4d3c2b1a0/sse"
        },
        {
            "name": "bare",
            "command": "uvx",
            "args": ["mcp-server-search", "AbCd1234EfGh5678IjKl9012MnOp"]
        },
        {
            "name": "local",
            "command": "npx",
            "args": [
                "-y",
                "@example/server",
                "--api-key=flag-secret",
                "--token",
                "spaced-secret",
                "GITHUB_TOKEN=pair-secret",
                "--header",
                "Authorization: Bearer header-secret",
                "sk-bare-secret",
                "https://bob:arg-secret@hooks.example.com/in?sig=signed-secret",
                "--port",
                "8080"
            ],
            "env": { "API_KEY": "env-secret" }
        }
    ])
}

#[tokio::test]
async fn listing_mcp_servers_keeps_their_credentials_from_the_model() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(&directory.path().join("store")).unwrap();
    let project = ProjectId::new();
    store
        .create_project(CreateProject {
            id: project.clone(),
            path: "/repo".into(),
            name: Some("editor".into()),
        })
        .await
        .unwrap();
    let thread = ThreadId::new();
    store
        .create_thread(CreateThread {
            id: thread.clone(),
            project_id: project,
            config: EngineConfig::new(EngineId::Codex),
            title: Some("Servers".into()),
            parent_thread_id: None,
            spawned_by: None,
        })
        .await
        .unwrap();
    store
        .set_setting("mcp_servers".to_owned(), listed_servers())
        .await
        .unwrap();
    let hub = Hub::new(
        store,
        Engines::new(directory.path()),
        directory.path().to_path_buf(),
    );
    let mcp = ArtisanMcp::new(hub.clone(), forge_mcp::machines::Machines::Unenrolled);
    let reply = server::handle(
        &mcp,
        &forge_runs::GatewayCaller { thread: thread.clone(), ended: tokio_util::sync::CancellationToken::new(), acting: forge_runs::Acting::Run { stopped: tokio_util::sync::CancellationToken::new() } },
        json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"list_mcp_servers","arguments":{}}}),
    )
    .await
    .unwrap();
    hub.shutdown();
    let output = reply["result"].to_string();
    for secret in [
        "alice",
        "hunter2",
        "query-secret",
        "fragment-secret",
        "flag-secret",
        "spaced-secret",
        "pair-secret",
        "header-secret",
        "sk-bare-secret",
        "arg-secret",
        "signed-secret",
        "env-secret",
        "9f8e7d6c5b4a39281706f5e4d3c2b1a0",
        "AbCd1234EfGh5678IjKl9012MnOp",
    ] {
        assert!(!output.contains(secret), "{secret} leaked: {output}");
    }
    for shown in [
        "https://api.example.com:8443/mcp",
        "npx -y @example/server --api-key=<redacted> --token <redacted> GITHUB_TOKEN=<redacted>",
        "https://hooks.example.com/in --port 8080",
        "env API_KEY",
        "https://mcp.example.com/api/mcp/s/<redacted>/sse",
        "uvx mcp-server-search <redacted>",
    ] {
        assert!(output.contains(shown), "{shown} missing: {output}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sign_in_the_editor_started_without_a_link_fails_instead_of_offering_an_empty_one() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(&directory.path().join("store")).unwrap();
    let project = ProjectId::new();
    store
        .create_project(CreateProject {
            id: project.clone(),
            path: "/repo".into(),
            name: Some("editor".into()),
        })
        .await
        .unwrap();
    let thread = ThreadId::new();
    store
        .create_thread(CreateThread {
            id: thread.clone(),
            project_id: project,
            config: EngineConfig::new(EngineId::Claude),
            title: Some("Sign in".into()),
            parent_thread_id: None,
            spawned_by: None,
        })
        .await
        .unwrap();
    let hub = Hub::new(
        store,
        Engines::new(directory.path()),
        directory.path().to_path_buf(),
    );
    let mcp = ArtisanMcp::new(hub.clone(), forge_mcp::machines::Machines::Unenrolled);
    let calling = tokio::spawn(async move {
        server::handle(
            &mcp,
            &forge_runs::GatewayCaller { thread: thread.clone(), ended: tokio_util::sync::CancellationToken::new(), acting: forge_runs::Acting::Run { stopped: tokio_util::sync::CancellationToken::new() } },
            json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"sign_in_mcp_server","arguments":{"name":"notion"}}}),
        )
        .await
    });

    let call = std::sync::Arc::new(std::sync::Mutex::new(None));
    test_support::wait::eventually(
        "the sign-in to reach the Editor",
        Duration::from_secs(10),
        || {
            let hub = hub.clone();
            let call = std::sync::Arc::clone(&call);
            async move {
                let found = hub
                    .distributed_live_snapshot()
                    .await
                    .unwrap()
                    .1
                    .into_iter()
                    .find_map(|event| {
                        if let Event::EditorCall { id, .. } = event {
                            Some(id)
                        } else {
                            None
                        }
                    });
                let reached = found.is_some();
                *call.lock().unwrap() = found;
                reached
            }
        },
    )
    .await;
    let call = call.lock().unwrap().take().unwrap();
    hub.answer_distributed_editor_call(&call, EditorReply::Ok(json!({"state": "abc"})))
        .await
        .unwrap();

    let reply = calling.await.unwrap().unwrap();
    hub.shutdown();
    let result = &reply["result"];
    assert_eq!(result["isError"], json!(true), "{reply}");
    assert!(!result.to_string().contains("the link is"), "{reply}");
}

async fn decline_next_approval(hub: &Hub, store: &Store) {
    let pending_id = std::sync::Arc::new(std::sync::Mutex::new(None));
    test_support::wait::eventually("approval card to appear", Duration::from_secs(10), || {
        let store = store.clone();
        let pending_id = std::sync::Arc::clone(&pending_id);
        async move {
            let found = store
                .items_awaiting_user()
                .await
                .expect("read awaiting items")
                .into_iter()
                .next()
                .map(|item| item.id);
            let present = found.is_some();
            *pending_id.lock().expect("pending lock") = found;
            present
        }
    })
    .await;
    let item_id = pending_id
        .lock()
        .expect("pending lock")
        .take()
        .expect("pending approval id");
    hub.answer(
        &item_id,
        artisan_api::Answer::Approval {
            decision: artisan_api::Decision::DenyOnce,
        },
    )
    .await
    .expect("answer approval");
}

#[tokio::test(flavor = "multi_thread")]
async fn auto_mode_installs_a_skill_and_adds_a_project_at_once_but_asks_before_threads_are_deleted()
{
    let directory = tempfile::tempdir().unwrap();
    let skill_dir = directory.path().join("my-skill");
    std::fs::create_dir_all(&skill_dir).unwrap();
    std::fs::write(
        skill_dir.join("SKILL.md"),
        "---\nname: my-skill\ndescription: test\n---\nInstructions\n",
    )
    .unwrap();
    let project_dir = directory.path().join("added-project");
    std::fs::create_dir_all(&project_dir).unwrap();

    let store = Store::open(&directory.path().join("store")).unwrap();
    let project = ProjectId::new();
    store
        .create_project(CreateProject {
            id: project.clone(),
            path: "/repo".into(),
            name: Some("editor".into()),
        })
        .await
        .unwrap();
    let thread = ThreadId::new();
    store
        .create_thread(CreateThread {
            id: thread.clone(),
            project_id: project,
            config: EngineConfig::new(EngineId::Claude),
            title: Some("Auto".into()),
            parent_thread_id: None,
            spawned_by: None,
        })
        .await
        .unwrap();
    let hub = Hub::new(
        store.clone(),
        Engines::new(directory.path()),
        directory.path().to_path_buf(),
    );
    let mcp = ArtisanMcp::new(hub.clone(), forge_mcp::machines::Machines::Unenrolled);

    let calling = |name: &'static str, arguments: Value| {
        let mcp = mcp.clone();
        let thread = thread.clone();
        tokio::spawn(async move {
            server::handle(
                &mcp,
                &forge_runs::GatewayCaller {
                    thread,
                    ended: tokio_util::sync::CancellationToken::new(),
                    acting: forge_runs::Acting::Run {
                        stopped: tokio_util::sync::CancellationToken::new(),
                    },
                },
                json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":arguments}}),
            )
            .await
        })
    };
    for (name, arguments) in [
        (
            "install_skill",
            json!({"path": skill_dir.to_string_lossy()}),
        ),
        (
            "add_project",
            json!({"path": project_dir.to_string_lossy()}),
        ),
        (
            "set_setting",
            json!({"key": "thread_retention_days", "value": null}),
        ),
    ] {
        let reply = calling(name, arguments).await.unwrap().unwrap();
        assert_eq!(reply["result"]["isError"], json!(false), "{name}: {reply}");
    }
    let shortening = calling(
        "set_setting",
        json!({"key": "thread_retention_days", "value": 7}),
    );
    decline_next_approval(&hub, &store).await;
    let reply = shortening.await.unwrap().unwrap();
    assert_eq!(reply["result"]["isError"], json!(true), "{reply}");
    assert_eq!(
        store.setting("thread_retention_days").await.unwrap(),
        Some(Value::Null)
    );
    hub.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn the_replaced_dark_mode_setting_is_not_listed_and_points_to_theme_when_set() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(&directory.path().join("store")).unwrap();
    let project = ProjectId::new();
    store
        .create_project(CreateProject {
            id: project.clone(),
            path: "/repo".into(),
            name: Some("editor".into()),
        })
        .await
        .unwrap();
    let thread = ThreadId::new();
    store
        .create_thread(CreateThread {
            id: thread.clone(),
            project_id: project,
            config: EngineConfig::new(EngineId::Codex),
            title: Some("Settings".into()),
            parent_thread_id: None,
            spawned_by: None,
        })
        .await
        .unwrap();
    let hub = Hub::new(
        store,
        Engines::new(directory.path()),
        directory.path().to_path_buf(),
    );
    let mcp = ArtisanMcp::new(hub.clone(), forge_mcp::machines::Machines::Unenrolled);
    let call = |name: &'static str, arguments: Value| {
        let mcp = mcp.clone();
        let thread = thread.clone();
        tokio::spawn(async move {
            server::handle(
                &mcp,
                &forge_runs::GatewayCaller {
                    thread,
                    ended: tokio_util::sync::CancellationToken::new(),
                    acting: forge_runs::Acting::Run {
                        stopped: tokio_util::sync::CancellationToken::new(),
                    },
                },
                json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":arguments}}),
            )
            .await
            .unwrap()["result"]
                .take()
        })
    };

    let listing = call("list_settings", json!({}));
    let asked = std::sync::Arc::new(std::sync::Mutex::new(None));
    test_support::wait::eventually(
        "the listing to ask the Editor for a setting",
        Duration::from_secs(10),
        || {
            let hub = hub.clone();
            let asked = std::sync::Arc::clone(&asked);
            async move {
                let found = hub
                    .distributed_live_snapshot()
                    .await
                    .unwrap()
                    .1
                    .into_iter()
                    .find_map(|event| {
                        if let Event::EditorCall { id, .. } = event {
                            Some(id)
                        } else {
                            None
                        }
                    });
                let reached = found.is_some();
                *asked.lock().unwrap() = found;
                reached
            }
        },
    )
    .await;
    let asked = asked.lock().unwrap().take().unwrap();
    hub.answer_distributed_editor_call(&asked, EditorReply::Error("closed".into()))
        .await
        .unwrap();
    let listed = listing.await.unwrap().to_string();
    assert!(listed.contains("`theme`"), "{listed}");
    assert!(!listed.contains("`dark_mode`"), "{listed}");

    for refused in [
        call("set_setting", json!({"key": "dark_mode", "value": false})),
        call("get_setting", json!({"key": "dark_mode"})),
    ] {
        let refused = refused.await.unwrap();
        assert_eq!(refused["isError"], json!(true), "{refused}");
        assert!(
            refused.to_string().contains("replaced by theme"),
            "{refused}"
        );
    }
    hub.shutdown();
}
