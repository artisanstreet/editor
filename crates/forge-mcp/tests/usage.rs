use artisan_api::{
    CreateProject, CreateThread, EngineConfig, EngineId, ProjectId, Run, RunId, RunState, Seat,
    ThreadId, Usage,
};
use forge_engines::Engines;
use forge_mcp::{ArtisanMcp, server};
use forge_runs::Hub;
use forge_store::Store;
use serde_json::{Value, json};

async fn get_usage(mcp: &ArtisanMcp, thread: &ThreadId, arguments: Value) -> Value {
    server::handle(
        mcp,
        &forge_runs::GatewayCaller {
            thread: thread.clone(),
            ended: tokio_util::sync::CancellationToken::new(),
            acting: forge_runs::Acting::Run {
                stopped: tokio_util::sync::CancellationToken::new(),
            },
        },
        json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"get_usage","arguments":arguments}}),
    )
    .await
    .expect("a tool call is answered")
}

#[tokio::test]
async fn usage_reports_the_tokens_this_machines_runs_used_for_the_asked_harness() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(&directory.path().join("store")).unwrap();
    let project = store
        .create_project(CreateProject {
            id: ProjectId::new(),
            path: "/repo".into(),
            name: Some("editor".into()),
        })
        .await
        .unwrap();
    let thread = store
        .create_thread(CreateThread {
            id: ThreadId::new(),
            project_id: project.id,
            config: EngineConfig::new(EngineId::Codex),
            title: Some("Usage".into()),
            parent_thread_id: None,
            spawned_by: None,
        })
        .await
        .unwrap();
    let mut run = store
        .begin_run_for_account(
            Run {
                config: None,
                id: RunId::new(),
                thread_id: thread.id.clone(),
                engine: EngineId::Codex,
                model: Some("gpt-test".into()),
                input_cutoff: thread.activity_seq,
                state: RunState::Running,
                usage: Usage::default(),
                session_id: None,
                seq: 0,
                started_at: store.now() - 3_600_000,
                continuation: None,
                seat: Seat::Primary,
            },
            Some("one@example.com".into()),
        )
        .await
        .unwrap();
    run.usage.input = 71;
    run.usage.cache_read = 100;
    run.usage.output = 29;
    store.upsert_run(run).await.unwrap();
    let hub = Hub::new(
        store,
        Engines::new(directory.path()),
        directory.path().to_path_buf(),
    );
    let mcp = ArtisanMcp::new(hub.clone(), forge_mcp::machines::Machines::Unenrolled);

    let all = get_usage(&mcp, &thread.id, json!({"days": 2})).await;
    let claude = get_usage(&mcp, &thread.id, json!({"days": 2, "harness": "claude"})).await;
    let unknown = get_usage(&mcp, &thread.id, json!({"harness": "nope"})).await;
    hub.shutdown();

    let text = all["result"]["content"][0]["text"].as_str().unwrap();
    assert!(
        text.contains("Total: 200 tokens in 1 run. 58.5% of the input came from cache."),
        "{text}"
    );
    assert!(
        text.contains("- ChatGPT, one@example.com: 200 tokens in 1 run"),
        "{text}"
    );
    assert!(
        text.contains("- ChatGPT, gpt-test: 200 tokens in 1 run"),
        "{text}"
    );
    let text = claude["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.ends_with("No tokens used."), "{text}");
    assert_eq!(unknown["result"]["isError"], json!(true), "{unknown}");
}
