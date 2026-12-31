use artisan_api::{
    CreateProject, CreateThread, EditorReply, EngineConfig, EngineId, Event, ProjectId, ThreadId,
};
use forge_engines::Engines;
use forge_mcp::machines::Machines;
use forge_mcp::{ArtisanMcp, server};
use forge_runs::{Acting, GatewayCaller, Hub};
use forge_store::Store;
use serde_json::{Value, json};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

struct Forge {
    _directory: tempfile::TempDir,
    store: Store,
    hub: Hub,
    caller: ThreadId,
}

async fn unenrolled_forge() -> Forge {
    let directory = tempfile::tempdir().expect("temp directory");
    let store = Store::open(&directory.path().join("store")).expect("open the store");
    let project = ProjectId::new();
    store
        .create_project(CreateProject {
            id: project.clone(),
            path: "/repo".into(),
            name: Some("editor".into()),
        })
        .await
        .expect("create the project");
    let caller = ThreadId::new();
    store
        .create_thread(CreateThread {
            id: caller.clone(),
            project_id: project,
            config: EngineConfig::new(EngineId::Claude),
            title: Some("Caller".into()),
            parent_thread_id: None,
            spawned_by: None,
        })
        .await
        .expect("create the calling thread");
    let hub = Hub::new(
        store.clone(),
        Engines::new(directory.path()),
        directory.path().to_path_buf(),
    );
    Forge {
        _directory: directory,
        store,
        hub,
        caller,
    }
}

fn paired_hosts() -> Value {
    json!([
        { "id": "wsl", "name": "WSL", "address": "127.0.0.1:7341", "connected": true, "is_caller": true },
        { "id": "mini", "name": "Mac mini", "address": "10.0.0.9:7341", "connected": true, "is_caller": false },
    ])
}

async fn create_thread_on(forge: &Forge, host: &str) -> Value {
    let mcp = ArtisanMcp::new(forge.hub.clone(), Machines::Unenrolled);
    let caller = GatewayCaller {
        thread: forge.caller.clone(),
        ended: CancellationToken::new(),
        acting: Acting::Run {
            stopped: CancellationToken::new(),
        },
    };
    let request = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {
            "name": "create_thread",
            "arguments": { "host": host, "title": "Port the parser" },
        },
    });
    let calling = tokio::spawn(async move { server::handle(&mcp, &caller, request).await });
    let call = std::sync::Arc::new(std::sync::Mutex::new(None));
    test_support::wait::eventually(
        "the host list to reach the Editor",
        Duration::from_secs(10),
        || {
            let hub = forge.hub.clone();
            let call = std::sync::Arc::clone(&call);
            async move {
                let found = hub
                    .distributed_live_snapshot()
                    .await
                    .expect("live snapshot")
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
                *call.lock().expect("call lock") = found;
                reached
            }
        },
    )
    .await;
    let call = call
        .lock()
        .expect("call lock")
        .take()
        .expect("the Editor call");
    forge
        .hub
        .answer_distributed_editor_call(&call, EditorReply::Ok(paired_hosts()))
        .await
        .expect("answer the Editor call");
    calling
        .await
        .expect("the tool call task")
        .expect("the tool call")
}

async fn titles(forge: &Forge) -> Vec<String> {
    forge
        .store
        .thread_titles(None)
        .await
        .expect("thread titles")
        .into_iter()
        .map(|(_, title)| title)
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_forge_without_an_account_refuses_a_thread_on_another_machine_instead_of_running_it_here()
{
    let forge = unenrolled_forge().await;

    let reply = create_thread_on(&forge, "mac mini").await;
    forge.hub.shutdown();

    let result = &reply["result"];
    assert_eq!(result["isError"], json!(true), "{reply}");
    assert!(result.to_string().contains("ae account login"), "{reply}");
    assert_eq!(titles(&forge).await, vec!["Caller".to_owned()]);
}
