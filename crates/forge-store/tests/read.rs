use artisan_api::{
    CreateProject, CreateThread, EngineConfig, EngineId, ItemId, ItemKind, ProjectId, RunId,
    Status, ThreadId,
};
use forge_store::{NewItem, Store};

#[expect(
    clippy::unwrap_used,
    reason = "test helper; a failure fails the calling test"
)]
async fn thread(store: &Store) -> ThreadId {
    let project = store
        .create_project(CreateProject {
            id: ProjectId::new(),
            path: "/work/outline".into(),
            name: None,
        })
        .await
        .unwrap();
    store
        .create_thread(CreateThread {
            id: ThreadId::new(),
            project_id: project.id,
            config: EngineConfig::new(EngineId::Claude),
            title: None,
            parent_thread_id: None,
            spawned_by: None,
        })
        .await
        .unwrap()
        .id
}

fn prompt(thread: &ThreadId, id: &str, run: Option<&str>, steer: bool) -> NewItem {
    NewItem {
        id: ItemId::from(id),
        thread_id: thread.clone(),
        run_id: run.map(RunId::from),
        parent_id: None,
        native_id: None,
        status: Status::Done,
        kind: ItemKind::UserMessage {
            text: format!("Prompt {id}").into(),
            images: Vec::new(),
            steer,
            from_agent: None,
            sender: None,
        },
    }
}

fn reply(thread: &ThreadId, id: &str) -> NewItem {
    NewItem {
        id: ItemId::from(id),
        thread_id: thread.clone(),
        run_id: Some(RunId::from("run")),
        parent_id: None,
        native_id: None,
        status: Status::Done,
        kind: ItemKind::AssistantMessage {
            text: "Done".into(),
            phase: artisan_api::Phase::Final,
        },
    }
}

fn labels(summary: &artisan_api::InspectorSummary) -> Vec<&str> {
    summary
        .outline
        .iter()
        .map(|entry| entry.label.as_str())
        .collect()
}

#[tokio::test]
async fn a_thread_read_distinguishes_a_missing_thread_from_an_empty_one_and_pages_its_messages() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let id = thread(&store).await;
    let mut query = artisan_api::ItemsQuery {
        before: None,
        after: None,
        limit: Some(1),
    };
    assert!(
        store
            .thread_transcript(&ThreadId::new(), query.clone())
            .await
            .unwrap()
            .is_none()
    );
    let (empty, page) = store
        .thread_transcript(&id, query.clone())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(empty.id, id);
    assert!(page.items.is_empty());
    assert!(!page.more);

    let first = store
        .upsert_item(prompt(&id, "first", None, false))
        .await
        .unwrap();
    let second = store
        .upsert_item(prompt(&id, "second", None, false))
        .await
        .unwrap();
    let (found, page) = store
        .thread_transcript(&id, query.clone())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(found.id, id);
    query.before = Some(second.position);
    assert_eq!(page.items, [second]);
    assert!(page.more);
    let (_, page) = store.thread_transcript(&id, query).await.unwrap().unwrap();
    assert_eq!(page.items, [first]);
    assert!(!page.more);
}

#[tokio::test]
async fn the_inspector_keeps_shells_and_workflows_without_a_stored_kind() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let conn = rusqlite::Connection::open(dir.path().join("forge.sqlite3")).unwrap();
    for (id, position, tool) in [
        (
            "shell",
            1,
            serde_json::json!({"kind": "shell", "command": "cargo check"}),
        ),
        (
            "read",
            2,
            serde_json::json!({"kind": "read", "path": "main.rs"}),
        ),
        (
            "workflow",
            3,
            serde_json::json!({"kind": "workflow", "name": "review"}),
        ),
    ] {
        let body = serde_json::json!({
            "id": id, "thread_id": "t", "position": position, "seq": position,
            "status": "running", "created_at": 1, "updated_at": 1,
            "kind": {"type": "tool", "tool": tool}
        });
        conn.execute(
            include_str!("schema/insert_legacy_item.sql"),
            rusqlite::params![id, position, "running", body.to_string()],
        )
        .unwrap();
    }
    let summary = store.inspector(&ThreadId::from("t")).await.unwrap();
    assert_eq!(summary.terminals.len(), 1);
    assert_eq!(summary.terminals[0].command.inline(), Some("cargo check"));
    assert_eq!(summary.workflows.len(), 1);
    assert_eq!(summary.workflows[0].name.as_deref(), Some("review"));
}

#[tokio::test]
async fn reconnect_finds_legacy_turn_holders_without_decoding_unrelated_running_messages() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let conn = rusqlite::Connection::open(dir.path().join("forge.sqlite3")).unwrap();
    for (id, position, parent) in [("read", 1, None), ("child", 2, Some("read"))] {
        let body = serde_json::json!({
            "id": id, "thread_id": "t", "position": position, "seq": position,
            "parent_id": parent, "status": "running", "created_at": 1, "updated_at": 1,
            "kind": {"type": "tool", "tool": {"kind": "read", "path": "main.rs"}}
        });
        conn.execute(
            include_str!("schema/insert_legacy_item.sql"),
            rusqlite::params![id, position, "running", body.to_string()],
        )
        .unwrap();
    }
    let message = serde_json::json!({
        "id": "message", "thread_id": "t", "position": 3, "seq": 3,
        "status": "running", "created_at": 1, "updated_at": 1,
        "kind": {"type": "assistant_message", "text": "Working", "phase": "unknown"}
    });
    conn.execute(
        include_str!("schema/insert_typed_item.sql"),
        rusqlite::params!["message", 3, "running", message.to_string()],
    )
    .unwrap();

    assert_eq!(
        store.stream_seed(0).await.unwrap().turn_holders,
        [artisan_api::PendingItem {
            id: ItemId::from("read"),
            thread_id: ThreadId::from("t"),
        }]
    );
}

#[tokio::test]
async fn replays_report_each_threads_current_edits_only_for_full_items() {
    use artisan_api::{EditTotals, Envelope, FileChange, FileOp, ThreadEdits, ToolKind};

    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let shown = thread(&store).await;
    let other = thread(&store).await;
    let start = store.head();
    store
        .upsert_item(prompt(&shown, "a", None, false))
        .await
        .unwrap();
    store
        .upsert_item(prompt(&other, "b", None, false))
        .await
        .unwrap();
    let totals = |changes: Vec<Envelope>| {
        changes
            .into_iter()
            .map(|change| change.edits)
            .collect::<Vec<_>>()
    };
    for (diff, added) in [("", 0), ("@@ -0,0 +1 @@\n+new\n", 1)] {
        let edit = NewItem {
            kind: ItemKind::Tool {
                tool: ToolKind::Edit {
                    changes: vec![FileChange {
                        path: "file".into(),
                        op: FileOp::Modify,
                        diff: Some(diff.into()),
                    }]
                    .into(),
                },
                title: None,
                output: None,
                exit_code: None,
                approval: None,
            },
            ..prompt(&shown, "edit", None, false)
        };
        store.upsert_item(edit).await.unwrap();
        let edited = Some(ThreadEdits::Edited(EditTotals { added, removed: 0 }));
        let all = store.changes_since(start, 10).await.unwrap().unwrap();
        let page = store.changes_between(start, store.head()).await.unwrap();
        assert_eq!(page.changes, all);
        assert_eq!(
            totals(all),
            [edited.clone(), Some(ThreadEdits::Unedited), edited.clone()]
        );

        let scoped = store
            .changes_since_scoped(start, 10, true, Some(shown.clone()))
            .await
            .unwrap()
            .unwrap();
        let caught_up = store
            .changes_between_scoped(start, store.head(), true, Some(shown.clone()))
            .await
            .unwrap();
        assert_eq!(caught_up.changes, scoped);
        assert_eq!(totals(scoped), [edited.clone(), None, edited]);
    }
}

#[tokio::test]
async fn an_inspector_refresh_resends_the_outline_only_after_a_prompt_changes() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let thread = thread(&store).await;
    for id in ["a", "b"] {
        store
            .upsert_item(prompt(&thread, id, None, false))
            .await
            .unwrap();
    }
    let first = store.inspector_since(&thread, None).await.unwrap();
    assert_eq!(labels(&first), ["Prompt a", "Prompt b"]);
    let known = first.outline_revision;
    store.upsert_item(reply(&thread, "answer")).await.unwrap();
    let quiet = store.inspector_since(&thread, Some(known)).await.unwrap();
    assert_eq!(quiet.outline_revision, known);
    assert!(
        quiet.outline.is_empty(),
        "an unchanged outline is not resent"
    );
    assert!(quiet.revision > first.revision);

    store
        .upsert_item(prompt(&thread, "steer", None, true))
        .await
        .unwrap();
    let steering = store.inspector_since(&thread, Some(known)).await.unwrap();
    assert_eq!(labels(&steering), ["Prompt a", "Prompt b", "Prompt steer"]);
    assert!(steering.outline_revision > known);

    store
        .upsert_item(prompt(&thread, "steer", Some("run"), true))
        .await
        .unwrap();
    let accepted = store
        .inspector_since(&thread, Some(steering.outline_revision))
        .await
        .unwrap();
    assert_eq!(
        labels(&accepted),
        ["Prompt a", "Prompt b"],
        "a steer that joined the turn leaves the outline"
    );
    assert!(accepted.outline_revision > steering.outline_revision);
}

#[tokio::test]
async fn the_outline_sends_every_prompt_of_a_long_thread() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let thread = thread(&store).await;
    let labels: Vec<String> = (0..1030)
        .map(|index| format!("Prompt {index:05}"))
        .collect();
    for index in 0..labels.len() {
        store
            .upsert_item(prompt(&thread, &format!("{index:05}"), None, false))
            .await
            .unwrap();
    }
    let outline = store.inspector(&thread).await.unwrap().outline;
    assert!(outline.iter().map(|entry| &entry.label).eq(labels.iter()));
    assert!(outline.is_sorted_by(|left, right| left.position < right.position));
}

#[tokio::test]
async fn the_outline_names_the_images_of_each_prompt() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let thread = thread(&store).await;
    let mut pictured = prompt(&thread, "pictured", None, false);
    let ItemKind::UserMessage { images, .. } = &mut pictured.kind else {
        unreachable!("a prompt is a user message");
    };
    let mut sent = Vec::new();
    for shade in [1, 2] {
        let image = webp::Encoder::from_rgb(&[shade; 3], 1, 1)
            .encode(80.0)
            .to_vec();
        sent.push(store.put_blob(image).await.unwrap().hash);
    }
    images.clone_from(&sent);
    store.upsert_item(pictured).await.unwrap();
    store
        .upsert_item(prompt(&thread, "plain", None, false))
        .await
        .unwrap();
    let outline = store.inspector(&thread).await.unwrap().outline;
    let images: Vec<_> = outline.into_iter().map(|entry| entry.images).collect();
    assert_eq!(images, [sent, Vec::new()]);
}
