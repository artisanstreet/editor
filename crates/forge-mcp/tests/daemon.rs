use super::{Fixture, Value, json};
use artisan_api::daemon::ENABLED;
use artisan_api::{ProjectId, ThreadId};
use forge_mcp::ToolSet as _;

async fn conversation(store: &forge_store::Store, project: &ProjectId) -> ThreadId {
    let id = project.conversation();
    test_support::wait::while_progressing(
        "the project's conversation",
        test_support::wait::LIVENESS,
        || store.head(),
        || async { store.thread(&id).await.expect("read daemon conversation") },
    )
    .await;
    id
}

async fn active() -> Fixture {
    let mut fixture = Fixture::new().await;
    let store = fixture.hub.store();
    store
        .set_setting(ENABLED.to_owned(), true.into())
        .await
        .expect("enable daemon");
    for index in [0, 2] {
        let thread = store
            .thread(&fixture.threads[index])
            .await
            .expect("load thread")
            .expect("thread exists");
        fixture
            .threads
            .push(conversation(store, &thread.project_id).await);
    }
    fixture.threads.extend(conversations);
    fixture
}

async fn tool(fixture: &Fixture, index: usize, name: &str, args: Value) -> Value {
    serde_json::from_str(&fixture.ok(index, name, args).await).expect("parse tool result")
}

#[tokio::test]
async fn notes_can_be_edited_in_one_project_without_exposing_other_files() {
    let fixture = active().await;
    let name = "daemon_workspace";
    assert!(
        !fixture
            .mcp
            .tools_for(&fixture.threads[0])
            .iter()
            .any(|tool| tool.name == name)
    );
    for text in ["Original plan", "Update one"] {
        let written = tool(
            &fixture,
            3,
            name,
            json!({"action":"write","name":"release","text":text}),
        )
        .await;
        let file = written["response"]["path"].as_str().unwrap();
        assert_eq!(std::fs::read_to_string(file).unwrap(), text);
    }
    let list = tool(&fixture, 4, name, json!({"action":"list"})).await;
    assert_eq!(list["response"]["notes"], json!([]));
    let read = tool(&fixture, 3, name, json!({"action":"read","name":"release"})).await;
    assert_eq!(read["response"]["text"], "Update one");
    for outside in ["../release", "a/b", "file:alternate", "foo\\bar", "file.md"] {
        let (failed, _) = fixture
            .call(3, name, json!({"action":"read","name":outside}))
            .await;
        assert!(failed);
    }
    #[cfg(unix)]
    {
        let folder = list["response"]["folder"].as_str().unwrap();
        let link = std::path::Path::new(folder).join("note-copy.md");
        std::os::unix::fs::symlink(read["response"]["path"].as_str().unwrap(), &link).unwrap();
        let (failed, _) = fixture
            .call(4, name, json!({"action":"read","name":"copy"}))
            .await;
        assert!(failed);
        tool(
            &fixture,
            4,
            name,
            json!({"action":"write","name":"copy","text":"New content"}),
        )
        .await;
        let check = tool(&fixture, 3, name, json!({"action":"read","name":"release"})).await;
        assert_eq!(check["response"]["text"], "Update one");
    }
}

#[tokio::test]
async fn reminders_are_scoped_idempotent_and_can_be_snoozed_and_cancelled() {
    let fixture = active().await;
    let name = "daemon_watch";
    for _ in 0..2 {
        let result = tool(
            &fixture,
            3,
            name,
            json!({"action":"tests","purpose":"Alert on failures"}),
        )
        .await;
        assert_eq!(result["watches"].as_object().unwrap().len(), 1);
    }
    let result = tool(
        &fixture,
        3,
        name,
        json!({"action":"remind","minutes":1,"purpose":"Retest"}),
    )
    .await;
    let watches = result["watches"].as_object().unwrap();
    assert_eq!(watches.len(), 2);
    let (id, watch) = watches
        .iter()
        .find(|(_, value)| value["purpose"] == "Retest")
        .unwrap();
    let (failed, _) = fixture
        .call(4, name, json!({"action":"remove","id":id}))
        .await;
    assert!(failed);
    let deferred = tool(
        &fixture,
        3,
        name,
        json!({"action":"defer","id":id,"minutes":90}),
    )
    .await;
    assert!(
        deferred["watches"][id]["condition"]["at"].as_i64().unwrap()
            > watch["condition"]["at"].as_i64().unwrap() + 5_000_000
    );
    let result = tool(&fixture, 3, name, json!({"action":"remove","id":id})).await;
    assert_eq!(result["watches"].as_object().unwrap().len(), 1);
    fixture
        .hub
        .store()
        .set_setting(ENABLED.to_owned(), false.into())
        .await
        .unwrap();
    let (failed, _) = fixture.call(3, name, json!({"action":"list"})).await;
    assert!(failed);
}

async fn with_worker() -> (
    Fixture,
    artisan_api::Thread,
    artisan_api::Thread,
    artisan_api::Item,
) {
    use artisan_api::{CreateThread, ItemId, ItemKind, Status};
    use forge_store::NewItem;
    let mut fixture = active().await;
    let store = fixture.hub.store();
    let own = store
        .thread(&fixture.threads[0])
        .await
        .expect("load own thread")
        .expect("own thread exists");
    let outside = store
        .thread(&fixture.threads[2])
        .await
        .expect("load unrelated thread")
        .expect("unrelated thread exists");
    let private = store
        .upsert_item(NewItem {
            id: ItemId::new(),
            thread_id: outside.id.clone(),
            run_id: None,
            parent_id: None,
            native_id: None,
            status: Status::Done,
            kind: ItemKind::UserMessage {
                text: "Confidential storyboard".into(),
                images: vec![],
                steer: false,
                from_agent: None,
                sender: None,
            },
        })
        .await
        .expect("store private message");
    let personal = conversation(store, &ProjectId::scratch()).await;
    let id = ThreadId::new();
    let agent = store
        .upsert_item(NewItem {
            id: ItemId::new(),
            thread_id: personal.clone(),
            run_id: None,
            parent_id: None,
            native_id: None,
            status: Status::Done,
            kind: ItemKind::Agent {
                name: None,
                description: "Check Editor".into(),
                prompt: None,
                agent_id: None,
                context_used: None,
                model: None,
                background: true,
                result: None,
                label: None,
                engine: Some(own.config.engine),
                thread: Some(id.clone()),
                machine: None,
            },
        })
        .await
        .expect("store agent");
    let worker = store
        .create_thread(CreateThread {
            id,
            project_id: own.project_id.clone(),
            config: own.config.clone(),
            title: None,
            parent_thread_id: Some(personal.clone()),
            spawned_by: Some(agent.id),
        })
        .await
        .expect("create worker");
    fixture.threads.extend([worker.id, personal]);
    (fixture, own, outside, private)
}

#[tokio::test]
async fn search_and_grep_respect_project_scope_even_with_a_host_filter() {
    let (fixture, _, outside, _) = with_worker().await;
    for (tool, field) in [("search_threads", "query"), ("grep_threads", "pattern")] {
        let query = json!({(field):"storyboard"});
        for scope in [None, Some("host"), Some("project")] {
            let mut args = query.clone();
            if let Some(scope) = scope {
                args["scope"] = json!(scope);
            }
            let result = fixture.ok(0, tool, args.clone()).await;
            assert_eq!(
                result.contains(outside.id.as_str()),
                scope != Some("project"),
                "{tool}: {result}"
            );
            assert_eq!(
                result.contains("Confidential"),
                scope != Some("project"),
                "{tool}: {result}"
            );
            for restricted in [3, 5] {
                let result = fixture.ok(restricted, tool, args.clone()).await;
                assert!(!result.contains("Confidential"), "{tool}: {result}");
            }
        }
        let args = json!({(field):"storyboard","scope":"project","project":outside.project_id});
        assert!(fixture.ok(0, tool, args).await.contains("Confidential"));
    }
}

#[tokio::test]
async fn project_tools_cannot_follow_a_reference_into_a_different_conversation_scope() {
    let (fixture, own, outside, private) = with_worker().await;
    let visible = tool(&fixture, 4, "read_thread_item", json!({"item":private.id})).await;
    assert!(
        visible["text"]
            .as_str()
            .unwrap()
            .contains("Confidential storyboard")
    );
    let scoped = tool(
        &fixture,
        4,
        "read_thread_item",
        json!({"thread":outside.id,"item":private.id}),
    )
    .await;
    assert_eq!(visible, scoped);
    let (denied, message) = fixture
        .call(
            4,
            "read_thread_item",
            json!({"thread":fixture.threads[4],"item":private.id}),
        )
        .await;
    assert!(denied && !message.contains("Confidential"), "{message}");
    for who in [3, 5] {
        let listed = tool(&fixture, who, "list_threads", json!({"scope":"host"})).await;
        assert_eq!(listed["scope"]["project"], json!(own.project_id));
        let accessible = tool(&fixture, who, "get_thread", json!({"thread":own.id})).await;
        assert_eq!(accessible["worker"]["thread"], json!(own.id));
        for (name, args) in [
            ("read_thread", json!({"thread":outside.id})),
            ("read_thread_item", json!({"item":private.id})),
            (
                "read_thread_item",
                json!({"thread":own.id,"item":private.id}),
            ),
            ("thread_read", json!({"item":private.id})),
            ("get_thread", json!({"thread":outside.id})),
            ("read_agent", json!({"agent":outside.id})),
            ("get_agent", json!({"agent":outside.id})),
            (
                "threads_grep",
                json!({"project":outside.project_id,"pattern":"storyboard"}),
            ),
            (
                "search_threads",
                json!({"project":outside.project_id,"query":"storyboard"}),
            ),
        ] {
            let (denied, message) = fixture.call(who, name, args).await;
            assert!(
                denied && !message.contains("Confidential"),
                "{name}: {message}"
            );
        }
    }
    assert!(
        fixture
            .call(
                3,
                "get_setting",
                json!({"key":artisan_api::daemon::PROFILE})
            )
            .await
            .0
    );
    let read = fixture
        .ok(6, "read_thread", json!({"thread":outside.id}))
        .await;
    assert!(read.contains("Confidential storyboard"));
    assert!(
        fixture
            .call(
                5,
                "settings_set",
                json!({"key":"daemon_enabled","value":false})
            )
            .await
            .0
    );
}
