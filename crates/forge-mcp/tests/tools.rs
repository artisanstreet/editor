use artisan_api::{
    CreateProject, CreateThread, EditorReply, EngineConfig, EngineId, Event, ProjectId, ThreadId,
};
use forge_engines::Engines;
use forge_mcp::{ArtisanMcp, server};
use forge_runs::Hub;
use forge_store::Store;
use serde_json::json;
use std::time::Duration;

fn listed_servers() -> serde_json::Value {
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
async fn installing_a_new_skill_or_adding_a_project_requires_user_approval_in_auto_mode() {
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

    for (name, arguments) in [
        (
            "install_skill",
            json!({"path": skill_dir.to_string_lossy()}),
        ),
        (
            "add_project",
            json!({"path": project_dir.to_string_lossy()}),
        ),
    ] {
        let mcp = mcp.clone();
        let thread = thread.clone();
        let calling = tokio::spawn(async move {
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
        });
        decline_next_approval(&hub, &store).await;
        let reply = calling.await.unwrap().unwrap();
        assert_eq!(reply["result"]["isError"], json!(true), "{name}: {reply}");
    }
    hub.shutdown();
}

async fn settings_caller() -> (
    tempfile::TempDir,
    Hub,
    impl Fn(&'static str, serde_json::Value) -> tokio::task::JoinHandle<serde_json::Value>,
) {
    let directory = tempfile::tempdir().expect("settings directory");
    let store = Store::open(&directory.path().join("store")).expect("settings store");
    let project = ProjectId::new();
    store
        .create_project(CreateProject {
            id: project.clone(),
            path: "/repo".into(),
            name: Some("editor".into()),
        })
        .await
        .expect("settings project");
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
        .expect("settings thread");
    let hub = Hub::new(
        store,
        Engines::new(directory.path()),
        directory.path().to_path_buf(),
    );
    let mcp = ArtisanMcp::new(hub.clone(), forge_mcp::machines::Machines::Unenrolled);
    let call = move |name: &'static str, arguments: serde_json::Value| {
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
            .expect("settings reply")["result"]
                .take()
        })
    };

    (directory, hub, call)
}

#[tokio::test(flavor = "multi_thread")]
async fn older_editors_can_answer_the_settings_list_one_key_at_a_time() {
    let (_directory, hub, call) = settings_caller().await;
    let mut asks = hub
        .store()
        .subscribe_only(|event| matches!(event, Event::EditorCall { .. }));
    let listing = call("list_settings", json!({}));
    for (key, reply) in [
        ("hide_bad_model_options", EditorReply::Ok(json!(false))),
        ("curated_models", EditorReply::Ok(json!(true))),
        ("show_all_models", EditorReply::Error("closed".into())),
    ] {
        let question =
            test_support::wait::within("the next setting", Duration::from_secs(10), asks.recv())
                .await
                .unwrap();
        let Event::EditorCall {
            id,
            call: artisan_api::EditorCall::SettingGet { key: requested, .. },
        } = &question.event
        else {
            panic!("expected an Editor setting request");
        };
        assert_eq!(requested, key);
        hub.answer_distributed_editor_call(id, reply).await.unwrap();
    }
    let listed = test_support::wait::within(
        "the settings after the Editor closed",
        Duration::from_secs(10),
        listing,
    )
    .await
    .unwrap()
    .to_string();
    assert!(
        listed.contains("`hide_bad_model_options` | `false`"),
        "{listed}"
    );
    assert!(listed.contains("`curated_models` | `true`"), "{listed}");
    assert!(
        listed.contains("`show_all_models` | the Editor isn't open"),
        "{listed}"
    );
    hub.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn the_replaced_dark_mode_setting_is_not_listed_and_points_to_theme_when_set() {
    let (_directory, hub, call) = settings_caller().await;
    hub.store()
        .set_setting("suggestions".into(), json!(false))
        .await
        .unwrap();
    hub.store()
        .set_setting(artisan_api::THREAD_RETENTION_DAYS_KEY.into(), json!(null))
        .await
        .unwrap();
    let mut asks = hub
        .store()
        .subscribe_only(|event| matches!(event, Event::EditorCall { .. }));
    let listing = call("list_settings", json!({}));
    let question = test_support::wait::within(
        "the listing to reach the Editor",
        Duration::from_secs(10),
        asks.recv(),
    )
    .await
    .unwrap();
    let Event::EditorCall { id: asked, .. } = &question.event else {
        panic!("expected an Editor call");
    };
    hub.store()
        .set_setting("suggestions".into(), json!(true))
        .await
        .unwrap();
    let replies = [
        EditorReply::Ok(json!(false)),
        EditorReply::Error("closed".into()),
    ];
    hub.answer_distributed_editor_call(asked, EditorReply::Ok(json!(replies)))
        .await
        .unwrap();
    let listed = listing.await.unwrap().to_string();
    assert!(listed.contains("`suggestions` | `false`"), "{listed}");
    assert!(
        listed.contains("`hide_bad_model_options` | `false`"),
        "{listed}"
    );
    let retention = artisan_api::THREAD_RETENTION_DAYS_KEY;
    assert!(
        listed.contains(&format!("`{retention}` | `null`")),
        "{listed}"
    );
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
