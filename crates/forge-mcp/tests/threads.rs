use artisan_api::{
    Answer, Approval, ApprovalRequest, CreateProject, CreateThread, Decision, EngineConfig,
    EngineId, Item, ItemKind, ItemsQuery, Permissions, ProjectId, Question, Status, TextContent,
    ThreadId, ToolKind,
};
use forge_engines::Engines;
use forge_mcp::machines::Machines;
use forge_mcp::{ArtisanMcp, server};
use forge_runs::{Acting, GatewayCaller, Hub};
use forge_store::{NewItem, Store};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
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

    fn calling(&self, name: &str, arguments: Value) -> tokio::task::JoinHandle<Value> {
        let mcp = ArtisanMcp::new(self.hub.clone(), Machines::Unenrolled);
        let caller = GatewayCaller {
            thread: self.caller.clone(),
            ended: CancellationToken::new(),
            acting: Acting::Run {
                stopped: CancellationToken::new(),
            },
        };
        let params: serde_json::Map<String, Value> = [
            ("name".to_owned(), name.into()),
            ("arguments".to_owned(), arguments),
        ]
        .into_iter()
        .collect();
        let request = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":params});
        tokio::spawn(async move {
            server::handle(&mcp, &caller, request)
                .await
                .expect("a reply")["result"]
                .clone()
        })
    }

    async fn call(&self, name: &str, arguments: Value) -> Value {
        self.calling(name, arguments)
            .await
            .expect("the tool call task")
    }

    async fn answer_the_question(&self, decision: Decision) {
        let asked = Arc::new(Mutex::new(None));
        test_support::wait::eventually(
            "the question to reach the user",
            Duration::from_secs(10),
            || {
                let store = self.store.clone();
                let asked = Arc::clone(&asked);
                async move {
                    let found = store
                        .items_awaiting_user()
                        .await
                        .expect("what waits on the user")
                        .into_iter()
                        .next()
                        .map(|item| item.id);
                    let present = found.is_some();
                    *asked.lock().expect("the asked lock") = found;
                    present
                }
            },
        )
        .await;
        let item = asked
            .lock()
            .expect("the asked lock")
            .take()
            .expect("the question");
        self.hub
            .answer(&item, Answer::Approval { decision })
            .await
            .expect("answer the question");
    }

    async fn asked_nothing(&self) -> bool {
        self.store
            .items_awaiting_user()
            .await
            .expect("what waits on the user")
            .is_empty()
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

#[tokio::test]
async fn reading_a_search_hit_stays_in_its_thread_and_parent_window() {
    let forge = forge(Permissions::Auto).await;
    let target = forge
        .thread("Other conversation", EngineConfig::new(EngineId::Claude))
        .await;
    for (id, parent) in [
        ("distant", Some("agent")),
        ("previous", Some("agent")),
        ("different", None),
        ("anchor", Some("agent")),
        ("next", Some("agent")),
    ] {
        forge
            .store
            .upsert_item(NewItem {
                id: id.into(),
                thread_id: target.clone(),
                parent_id: parent.map(Into::into),
                run_id: None,
                native_id: None,
                status: Status::Done,
                kind: ItemKind::AssistantMessage {
                    text: format!("entry-{id}").into(),
                    phase: artisan_api::Phase::Final,
                },
            })
            .await
            .unwrap();
    }
    let result = forge
        .call("read_thread", json!({"item":"anchor","before":1,"after":1}))
        .await;
    assert_eq!(result["isError"], false, "{result}");
    let text = result["content"][0]["text"].as_str().unwrap();
    let (before, after) = text.split_once("entry-anchor").unwrap();
    assert!(before.contains("entry-previous"));
    assert!(after.contains("entry-next"));
    assert!(!text.contains("entry-different"));
    assert!(!text.contains("entry-distant"));

    let only = forge
        .call(
            "read_thread",
            json!({"item":"anchor","thread": target,"before":0,"after":0}),
        )
        .await;
    let entry = only["content"][0]["text"].as_str().unwrap();
    assert!(entry.contains("entry-anchor"));
    assert!(!entry.contains("entry-previous"));
    assert!(!entry.contains("entry-next"));

    let wrong = forge
        .call(
            "read_thread",
            json!({"thread":forge.caller,"item":"anchor"}),
        )
        .await;
    assert_eq!(wrong["isError"], true, "{wrong}");
    assert!(
        wrong["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("has no item anchor")
    );
    let peer = forge_mcp::read_for_peer(
        &forge.hub,
        &forge.caller,
        json!({"thread":target,"item":"anchor"}),
    )
    .await
    .unwrap_err();
    assert!(peer.to_string().contains("has no item anchor"));
}

#[tokio::test]
async fn list_requests_keeps_questions_and_approvals_in_waiting_order_across_threads() {
    let forge = forge(Permissions::Auto).await;
    let untitled = forge
        .store
        .create_thread(CreateThread {
            id: ThreadId::new(),
            project_id: forge.project.clone(),
            config: EngineConfig::new(EngineId::Claude),
            title: None,
            parent_thread_id: None,
            spawned_by: None,
        })
        .await
        .unwrap();
    let approval = Approval {
        request: ApprovalRequest::Action {
            description: "Continue?".into(),
        },
        reason: None,
        options: vec![Decision::AllowOnce, Decision::DenyOnce],
        decision: None,
    };
    let tool = ItemKind::Tool {
        tool: ToolKind::Read {
            path: "file".into(),
            range: None,
        },
        title: None,
        output: None,
        exit_code: None,
        approval: Some(approval.clone()),
    };
    let question = ItemKind::Question {
        blocking: true,
        questions: vec![Question {
            id: "scope".into(),
            header: None,
            text: "Which file?".into(),
            multi_select: false,
            options: Vec::new().into(),
        }]
        .into(),
        answers: None,
        answer_text: None,
    };
    let plan = ItemKind::Plan {
        steps: Vec::new().into(),
        proposal: Some("Fix the tests".into()),
        approval: Some(approval),
    };
    for (id, thread, kind) in [
        ("tool", &forge.caller, tool),
        ("ask", &untitled.id, question),
        ("plan", &forge.caller, plan),
    ] {
        forge
            .store
            .upsert_item(NewItem {
                id: id.into(),
                thread_id: thread.clone(),
                run_id: None,
                parent_id: None,
                native_id: None,
                status: Status::AwaitingUser,
                kind,
            })
            .await
            .unwrap();
    }

    let result = forge.call("list_requests", json!({})).await;
    for id in ["tool", "ask", "plan"] {
        forge
            .store
            .set_item_status(id.into(), Status::Done)
            .await
            .unwrap();
    }
    let settled = forge.call("list_requests", json!({})).await;
    forge.hub.shutdown();

    assert_eq!(
        result["content"][0]["text"],
        "- A approval in **Caller** `tool`\n- A question in **an untitled thread** `ask`\n- A approval in **Caller** `plan`"
    );
    assert_eq!(settled["content"][0]["text"], "Nothing waits on the user.");
}

#[tokio::test]
async fn a_thread_can_list_projects_when_an_unrelated_setting_cannot_be_decoded() {
    let forge = forge(Permissions::Auto).await;
    let nested = (0..128).fold(Value::Null, |value, _| Value::Array(vec![value]));
    forge
        .store
        .set_setting("nested".into(), nested)
        .await
        .expect("store the deeply nested setting");

    let result = forge.call("list_projects", json!({})).await;
    forge.hub.shutdown();

    assert_eq!(result["isError"], false, "{result}");
    let projects = result["content"][0]["text"].as_str().expect("the list");
    assert!(projects.contains(forge.project.as_str()), "{projects}");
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
async fn updating_a_missing_thread_refuses_the_target_before_applying_any_part_of_the_edit() {
    let forge = forge(Permissions::Auto).await;
    let gone = ThreadId::new();
    for request in [
        json!({"thread":gone,"title":"New name","unread":true}),
        json!({"thread":gone,"archived":false}),
        json!({"thread":gone,"title":"x".repeat(forge_store::MAX_TITLE_BYTES+1)}),
        json!({"thread":gone,"settled":true}),
        json!({"thread":gone,"unread":true}),
        json!({"thread":gone,"model":"sonnet"}),
        json!({"thread":gone,"unread":false}),
    ] {
        let refused = forge.call("update_thread", request).await;
        assert_eq!(refused["isError"], true, "{refused}");
        assert_eq!(
            refused["content"][0]["text"],
            format!("There is no thread {gone}."),
            "{refused}"
        );
    }
    forge.hub.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_combined_thread_update_preserves_the_edits_when_changing_settings() {
    let forge = forge(Permissions::Auto).await;
    let target = forge
        .thread("Other work", EngineConfig::new(EngineId::Claude))
        .await;
    let result = forge.call(
        "update_thread",
        json!({"thread":target,"title":"  Revised  ","archived":true,"settled":true,"unread":true,"model":"sonnet","permissions":"full"}),
    ).await;
    let saved = forge.store.thread(&target).await.unwrap().unwrap();
    forge.hub.shutdown();

    assert_eq!(result["isError"], false, "{result}");
    assert!(
        result.to_string().contains("Permissions stay auto"),
        "{result}"
    );
    assert_eq!(saved.title.as_deref(), Some("Revised"));
    assert!(saved.archived && saved.marked_unread);
    assert_eq!(saved.settled_seq, saved.activity_seq);
    assert_eq!(saved.config.model.as_deref(), Some("sonnet"));
    assert_eq!(saved.config.permissions, Permissions::Auto);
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

#[tokio::test(flavor = "multi_thread")]
async fn a_message_the_user_allowed_reaches_a_thread_the_caller_did_not_start() {
    let forge = forge(Permissions::Auto).await;
    let target = forge
        .thread("Other work", EngineConfig::new(EngineId::Claude))
        .await;
    let image = forge.file("shot.png", &PNG);

    let calling = forge.calling(
        "message_thread",
        json!({"thread": target, "text": "Look at this", "images": [image]}),
    );
    forge.answer_the_question(Decision::AllowOnce).await;
    let result = calling.await.expect("the tool call task");
    let messages = forge.user_messages(&target).await;
    forge.hub.shutdown();

    assert_ne!(result["isError"], json!(true), "{result}");
    let [message] = messages.as_slice() else {
        panic!("one message in the thread, got {messages:?}");
    };
    let ItemKind::UserMessage {
        text,
        images,
        sender,
        ..
    } = &message.kind
    else {
        unreachable!("filtered to user messages");
    };
    assert_eq!(text, &TextContent::Inline("Look at this".into()));
    assert_eq!(
        sender.as_ref().map(|sender| &sender.thread),
        Some(&forge.caller),
        "the message names the thread that sent it"
    );
    let [blob] = images.as_slice() else {
        panic!("one attached image, got {images:?}");
    };
    assert!(
        forge
            .store
            .blob_path(blob)
            .is_some_and(|path| path.is_file()),
        "the attached image is stored"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_thread_with_full_access_still_wakes_no_other_thread_the_user_did_not_allow() {
    let forge = forge(Permissions::Full).await;
    let target = forge
        .thread("Other work", EngineConfig::new(EngineId::Claude))
        .await;

    let calling = forge.calling(
        "message_thread",
        json!({"thread": target, "text": "Continue"}),
    );
    forge.answer_the_question(Decision::DenyOnce).await;
    let result = calling.await.expect("the tool call task");
    let messages = forge.user_messages(&target).await;
    let runnable = forge
        .store
        .has_runnable_input(&target)
        .await
        .expect("runnable input");
    let run = forge.store.latest_run(&target).await.expect("latest run");
    forge.hub.shutdown();

    assert_eq!(result["isError"], json!(true), "{result}");
    assert!(messages.is_empty(), "{messages:?}");
    assert!(!runnable, "the declined message waits to run");
    assert!(run.is_none(), "{run:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_that_cannot_be_sent_is_refused_without_asking_the_user() {
    let forge = forge(Permissions::Auto).await;
    let codex = forge
        .thread("Codex work", EngineConfig::new(EngineId::Codex))
        .await;
    let notes = forge.file("notes.png", b"these are not pixels");

    let not_an_image = forge
        .call(
            "message_thread",
            json!({"thread": codex, "text": "Look at this", "images": [notes]}),
        )
        .await;
    let interrupting = forge
        .call(
            "message_thread",
            json!({"thread": codex, "text": "Stop and read this", "interrupt": true}),
        )
        .await;
    let to_itself = forge
        .call(
            "message_thread",
            json!({"thread": forge.caller, "text": "Note to self"}),
        )
        .await;
    let asked_nothing = forge.asked_nothing().await;
    let delivered = forge.user_messages(&codex).await;
    let own = forge.user_messages(&forge.caller).await;
    forge.hub.shutdown();

    for (what, result) in [
        ("a file that is not an image", &not_an_image),
        ("an interrupt for Codex", &interrupting),
        ("a message to itself", &to_itself),
    ] {
        assert_eq!(result["isError"], json!(true), "{what}: {result}");
    }
    assert!(
        interrupting.to_string().contains("without interrupt"),
        "{interrupting}"
    );
    assert!(
        asked_nothing,
        "the user was asked about a message that cannot be sent"
    );
    assert!(delivered.is_empty(), "{delivered:?}");
    assert!(own.is_empty(), "{own:?}");
}

#[tokio::test]
async fn reading_around_an_item_offers_only_continuations_that_reach_older_siblings() {
    let forge = forge(Permissions::Auto).await;
    for parent in [None, Some(artisan_api::ItemId::from("root-1"))] {
        let group = if parent.is_some() { "nested" } else { "root" };
        let mut items = Vec::new();
        for number in 1..=3 {
            let text = format!("{group}-{number}");
            items.push(
                forge
                    .store
                    .upsert_item(NewItem {
                        id: text.clone().into(),
                        thread_id: forge.caller.clone(),
                        run_id: None,
                        parent_id: parent.clone(),
                        native_id: None,
                        status: Status::Done,
                        kind: ItemKind::AssistantMessage {
                            text: text.into(),
                            phase: artisan_api::Phase::Final,
                        },
                    })
                    .await
                    .unwrap(),
            );
        }
        let read = async |index: usize, before: u32| {
            let response = forge
                .call(
                    "read_thread",
                    json!({"item":items[index].id,"before":before,"after":0}),
                )
                .await;
            response["content"][0]["text"].as_str().unwrap().to_owned()
        };
        let last = read(2, 0).await;
        assert!(last.contains(&format!("{group}-3")), "{last}");
        assert!(!last.contains(&format!("{group}-2")));
        let first = read(1, 1).await;
        assert!(!first.contains("Older items:"), "{first}");
        assert!(first.contains(&format!("{group}-1")));
        if parent.is_some() {
            assert!(last.contains("item nested-3 and before 50"), "{last}");
            assert!(first.contains("start of this agent"), "{first}");
        } else {
            assert!(
                last.contains(&format!("cursor {}.", items[2].position)),
                "{last}"
            );
            assert!(first.contains("start of the thread"), "{first}");
        }
    }
    forge.hub.shutdown();
}
