use artisan_api::{
    CreateProject, CreateThread, EngineConfig, EngineId, Item, ItemKind, ItemsQuery, Permissions,
    ProjectId, ThreadId,
};
use forge_engines::Engines;
use forge_mcp::machines::Machines;
use forge_mcp::{ArtisanMcp, server};
use forge_runs::{Acting, GatewayCaller, Hub};
use forge_store::Store;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use tokio_util::sync::CancellationToken;

const PNG: [u8; 70] = [
    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0,
    0, 0, 31, 21, 196, 137, 0, 0, 0, 13, 73, 68, 65, 84, 120, 156, 99, 224, 100, 98, 254, 15, 0, 1,
    52, 1, 14, 6, 42, 97, 150, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
];

struct Forge {
    directory: tempfile::TempDir,
    store: Store,
    hub: Hub,
    project: ProjectId,
    caller: ThreadId,
}

fn install(data: &Path, engine: EngineId) {
    let engine_dir = data.join("engines").join(engine.to_string());
    let entry = engine_dir
        .join("versions")
        .join("1.0.0")
        .join(forge_engines::host_entry(engine).expect("an engine entry on this platform"));
    std::fs::create_dir_all(entry.parent().expect("the entry's folder")).expect("engine folder");
    std::fs::write(entry, "").expect("engine entry");
    std::fs::write(engine_dir.join("current"), "1.0.0").expect("current version");
}

async fn forge(caller_permissions: Permissions) -> Forge {
    let directory = tempfile::tempdir().expect("temp directory");
    install(directory.path(), EngineId::Claude);
    let store = Store::open(&directory.path().join("store")).expect("open the store");
    let project = ProjectId::new();
    store
        .create_project(CreateProject {
            id: project.clone(),
            path: directory.path().display().to_string(),
            name: Some("editor".into()),
        })
        .await
        .expect("create the project");
    let hub = Hub::new(
        store.clone(),
        Engines::new(directory.path()),
        directory.path().to_path_buf(),
    );
    let mut forge = Forge {
        directory,
        store,
        hub,
        project,
        caller: ThreadId::new(),
    };
    forge.caller = forge
        .thread(
            "Caller",
            EngineConfig {
                permissions: caller_permissions,
                ..EngineConfig::new(EngineId::Claude)
            },
        )
        .await;
    forge
}

impl Forge {
    async fn thread(&self, title: &str, config: EngineConfig) -> ThreadId {
        self.store
            .create_thread(CreateThread {
                id: ThreadId::new(),
                project_id: self.project.clone(),
                config,
                title: Some(title.into()),
                parent_thread_id: None,
                spawned_by: None,
            })
            .await
            .expect("create the thread")
            .id
    }

    fn file(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.directory.path().join(name);
        std::fs::write(&path, bytes).expect("write the file");
        path
    }

    async fn call(&self, name: &str, arguments: Value) -> Value {
        let mcp = ArtisanMcp::new(self.hub.clone(), Machines::Unenrolled);
        let caller = GatewayCaller {
            thread: self.caller.clone(),
            ended: CancellationToken::new(),
            acting: Acting::Run {
                stopped: CancellationToken::new(),
            },
        };
        server::handle(
            &mcp,
            &caller,
            json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":arguments}}),
        )
        .await
        .expect("a reply")["result"]
            .clone()
    }

    async fn user_messages(&self, thread: &ThreadId) -> Vec<Item> {
        self.store
            .items_page(
                thread,
                ItemsQuery {
                    before: None,
                    after: None,
                    limit: Some(100),
                },
            )
            .await
            .expect("the thread's items")
            .items
            .into_iter()
            .filter(|item| matches!(item.kind, ItemKind::UserMessage { .. }))
            .collect()
    }

    async fn config(&self, thread: &ThreadId) -> EngineConfig {
        self.store
            .thread(thread)
            .await
            .expect("read the thread")
            .expect("the thread")
            .config
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_starts_with_the_images_its_prompt_came_with() {
    let forge = forge(Permissions::Auto).await;
    let image = forge.file("diagram.png", &PNG);

    let result = forge
        .call(
            "spawn_agent",
            json!({"host": "here", "task": "Describe", "prompt": "Describe the diagram", "images": [image]}),
        )
        .await;
    let children = forge
        .store
        .agent_threads(&forge.caller)
        .await
        .expect("the agent threads");
    let [child] = children.as_slice() else {
        panic!("one agent, got {children:?} after {result}");
    };
    let messages = forge.user_messages(&child.id).await;
    forge.hub.shutdown();

    let [message] = messages.as_slice() else {
        panic!("one prompt in the agent's thread, got {messages:?}");
    };
    let ItemKind::UserMessage { images, .. } = &message.kind else {
        unreachable!("filtered to user messages");
    };
    assert_eq!(images.len(), 1, "{message:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_is_not_started_when_an_attachment_cannot_be_sent() {
    let forge = forge(Permissions::Auto).await;
    let notes = forge.file("notes.png", b"these are not pixels");

    let not_an_image = forge
        .call(
            "spawn_agent",
            json!({"host": "here", "task": "Describe", "prompt": "Describe it", "images": [notes]}),
        )
        .await;
    let relative = forge
        .call(
            "spawn_agent",
            json!({"host": "here", "task": "Describe", "prompt": "Describe it", "images": ["shot.png"]}),
        )
        .await;
    let children = forge
        .store
        .agent_threads(&forge.caller)
        .await
        .expect("the agent threads");
    forge.hub.shutdown();

    assert_eq!(not_an_image["isError"], json!(true), "{not_an_image}");
    assert_eq!(relative["isError"], json!(true), "{relative}");
    assert!(
        relative.to_string().contains("not an absolute path"),
        "{relative}"
    );
    assert!(children.is_empty(), "{children:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn changing_a_threads_settings_keeps_the_rest_and_never_raises_access_past_the_callers() {
    let forge = forge(Permissions::Auto).await;
    let target = forge
        .thread(
            "Other work",
            EngineConfig {
                model: Some("opus".into()),
                effort: Some("high".into()),
                ..EngineConfig::new(EngineId::Claude)
            },
        )
        .await;

    let changed = forge
        .call(
            "update_thread",
            json!({"thread": target, "model": "sonnet", "permissions": "full"}),
        )
        .await;
    let after_change = forge.config(&target).await;
    let missing_harness = forge
        .call(
            "update_thread",
            json!({"thread": target, "harness": "codex"}),
        )
        .await;
    let after_refusal = forge.config(&target).await;
    forge.hub.shutdown();

    assert_ne!(changed["isError"], json!(true), "{changed}");
    assert_eq!(
        after_change,
        EngineConfig {
            model: Some("sonnet".into()),
            effort: Some("high".into()),
            ..EngineConfig::new(EngineId::Claude)
        }
    );
    assert!(
        changed.to_string().contains("Permissions stay auto"),
        "{changed}"
    );
    assert_eq!(missing_harness["isError"], json!(true), "{missing_harness}");
    assert_eq!(after_refusal, after_change);
}
