use artisan_api::{
    ContentQuery, CreateProject, CreateThread, EngineConfig, EngineId, Event, ItemId, ItemKind,
    ItemsQuery, Phase, ProjectId, Status, TextContent, ThreadId,
};
use forge_store::{NewItem, Store};

#[tokio::test]
#[expect(clippy::too_many_lines, reason = "one scenario walked step by step")]
async fn large_item_emits_once_reuses_source_and_ranges_ignore_item_json() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let project = store
        .create_project(CreateProject {
            id: ProjectId::new(),
            path: "/work/content".into(),
            name: None,
        })
        .await
        .unwrap();
    let thread = store
        .create_thread(CreateThread {
            id: ThreadId::new(),
            project_id: project.id,
            config: EngineConfig::new(EngineId::Codex),
            title: None,
            parent_thread_id: None,
            spawned_by: None,
        })
        .await
        .unwrap();
    let text = "α🙂\n".repeat(3_000_000);
    assert!(text.len() > 20 * 1024 * 1024);
    let events = store.subscribe();
    let input = NewItem {
        id: ItemId::new(),
        thread_id: thread.id.clone(),
        run_id: None,
        parent_id: None,
        native_id: Some("native".into()),
        status: Status::Running,
        kind: ItemKind::AssistantMessage {
            text: text.clone().into(),
            phase: Phase::Final,
        },
    };
    let first = store.upsert_item(input.clone()).await.unwrap();
    let ItemKind::AssistantMessage {
        text: TextContent::Stored(source),
        ..
    } = &first.kind
    else {
        panic!("large text wasn't externalized")
    };
    let source = source.clone();
    let event = events.try_recv().unwrap();
    assert!(matches!(&event.event, Event::Item { .. }));
    assert!(serde_json::to_vec(&event).unwrap().len() < 2048);
    events
        .try_recv()
        .expect_err("one Item write must emit one Item event");
    assert_eq!(store.upsert_item(input.clone()).await.unwrap(), first);
    events
        .try_recv()
        .expect_err("normalized replay must not save again");
    let mut settled = input;
    settled.status = Status::Done;
    let last = store.upsert_item(settled).await.unwrap();
    assert!(last.seq > first.seq);
    let ItemKind::AssistantMessage {
        text: TextContent::Stored(final_source),
        ..
    } = &last.kind
    else {
        panic!("status change lost descriptor")
    };
    assert_eq!(final_source, &source);
    let page = store
        .items_page(
            &thread.id,
            ItemsQuery {
                before: None,
                after: None,
                limit: None,
            },
        )
        .await
        .unwrap();
    assert!(serde_json::to_vec(&page).unwrap().len() < 4096);
    let conn = rusqlite::Connection::open(dir.path().join("forge.sqlite3")).unwrap();
    assert_eq!(
        conn.query_row(include_str!("content/count_content.sql"), [], |row| row
            .get::<_, u64>(0))
            .unwrap(),
        1
    );
    assert_eq!(
        conn.query_row(include_str!("content/count_item_content.sql"), [], |row| {
            row.get::<_, u64>(0)
        })
        .unwrap(),
        1
    );
    conn.execute(include_str!("content/corrupt_item.sql"), [last.id.as_str()])
        .unwrap();
    let mut reconstructed = String::new();
    let mut offset = 0;
    while offset < source.bytes {
        let range = store
            .content_range(
                &source.id,
                ContentQuery {
                    offset,
                    limit: None,
                },
            )
            .await
            .unwrap()
            .unwrap();
        assert_eq!(range.start, offset);
        assert!(range.text.len() <= 65536);
        offset = range.end;
        reconstructed.push_str(&range.text);
    }
    assert_eq!(reconstructed, text);
    assert_eq!(artisan_api::ContentRef::from_text(&reconstructed), source);
}

#[tokio::test]
async fn version_twelve_migration_preserves_revisions_native_identity_and_complete_output() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let project = store
        .create_project(CreateProject {
            id: ProjectId::new(),
            path: "/work/migrate".into(),
            name: None,
        })
        .await
        .unwrap();
    let thread = store
        .create_thread(CreateThread {
            id: ThreadId::new(),
            project_id: project.id,
            config: EngineConfig::new(EngineId::Codex),
            title: None,
            parent_thread_id: None,
            spawned_by: None,
        })
        .await
        .unwrap();
    let item = store
        .upsert_item(NewItem {
            id: ItemId::new(),
            thread_id: thread.id,
            run_id: None,
            parent_id: None,
            native_id: Some("preserved-native-id".into()),
            status: Status::Done,
            kind: ItemKind::Tool {
                tool: artisan_api::ToolKind::Shell {
                    command: "printf source".into(),
                    cwd: None,
                    background: false,
                    watch: false,
                },
                title: None,
                output: Some(artisan_api::Output::from_text("placeholder")),
                exit_code: Some(0),
                approval: None,
            },
        })
        .await
        .unwrap();
    let expected = "παλιό🙂\n".repeat(3000) + "exact tail";
    let mut legacy = serde_json::to_value(&item).unwrap();
    legacy["kind"]["output"] = serde_json::json!({ "head": expected.strip_suffix("exact tail").expect("the expected text ends with its tail"), "tail": "exact tail", "truncated_bytes": 0 });
    drop(store);
    let conn = rusqlite::Connection::open(dir.path().join("forge.sqlite3")).unwrap();
    conn.execute(
        include_str!("content/replace_item_body.sql"),
        rusqlite::params![item.id.as_str(), serde_json::to_string(&legacy).unwrap()],
    )
    .unwrap();
    conn.execute_batch(include_str!("content/downgrade_to_v12.sql"))
        .unwrap();
    drop(conn);
    let migrated = Store::open(dir.path()).unwrap();
    let actual = migrated.item(&item.id).await.unwrap().unwrap();
    assert_eq!(actual.seq, item.seq);
    assert_eq!(actual.position, item.position);
    assert_eq!(actual.status, item.status);
    assert_eq!(actual.created_at, item.created_at);
    assert_eq!(actual.updated_at, item.updated_at);
    assert_eq!(
        migrated.native_id(&item.id).await.unwrap().as_deref(),
        Some("preserved-native-id")
    );
    let ItemKind::Tool {
        output: Some(output),
        ..
    } = &actual.kind
    else {
        panic!("migration lost tool output")
    };
    assert_eq!(output.omitted_bytes, 0);
    let text = output.text.require_full(&actual.id).unwrap();
    assert!(matches!(text, TextContent::Stored(_)));
    assert_eq!(migrated.resolve_text(text).await.unwrap(), expected);
    let events = migrated.subscribe();
    let reloaded = migrated
        .upsert_item(NewItem {
            id: actual.id.clone(),
            thread_id: actual.thread_id.clone(),
            run_id: actual.run_id.clone(),
            parent_id: actual.parent_id.clone(),
            native_id: Some("preserved-native-id".into()),
            status: actual.status,
            kind: actual.kind.clone(),
        })
        .await
        .unwrap();
    assert_eq!(reloaded, actual);
    assert!(events.is_empty());
}

#[tokio::test]
async fn goal_summary_reads_a_bounded_prefix_and_preserves_full_source_identity() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let project = store
        .create_project(CreateProject {
            id: ProjectId::new(),
            path: "/work/goal".into(),
            name: None,
        })
        .await
        .unwrap();
    let thread = store
        .create_thread(CreateThread {
            id: ThreadId::new(),
            project_id: project.id,
            config: EngineConfig::new(EngineId::Codex),
            title: None,
            parent_thread_id: None,
            spawned_by: None,
        })
        .await
        .unwrap();
    let objective = "🙂α finish the full objective\n".repeat(100_000);
    let item = store
        .upsert_item(NewItem {
            id: ItemId::new(),
            thread_id: thread.id.clone(),
            run_id: None,
            parent_id: None,
            native_id: None,
            status: Status::Done,
            kind: ItemKind::Notice {
                kind: artisan_api::NoticeKind::Goal {
                    state: "active".into(),
                },
                text: objective.clone().into(),
            },
        })
        .await
        .unwrap();
    let ItemKind::Notice {
        text: TextContent::Stored(source),
        ..
    } = &item.kind
    else {
        panic!("large objective must be a source descriptor")
    };
    let conn = rusqlite::Connection::open(dir.path().join("forge.sqlite3")).unwrap();
    conn.execute(
        include_str!("content/drop_tail_chunks.sql"),
        [source.id.as_str()],
    )
    .unwrap();
    let summary = store.inspector(&thread.id).await.unwrap();
    let goal = summary.goal.unwrap();
    assert_eq!(goal.objective, TextContent::Stored(source.clone()));
    assert_eq!(
        goal.summary,
        objective.chars().take(160).collect::<String>() + "…"
    );
    assert!(goal.summary.chars().count() <= 161);
    store
        .resolve_text(&goal.objective)
        .await
        .expect_err("fixture must prevent accidental full-source reads");
}

#[tokio::test]
async fn a_large_compaction_summary_is_stored_and_resolves_after_reopening() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let project = store
        .create_project(CreateProject {
            id: ProjectId::new(),
            path: "/work/checkpoint".into(),
            name: None,
        })
        .await
        .unwrap();
    let thread = store
        .create_thread(CreateThread {
            id: ThreadId::new(),
            project_id: project.id,
            config: EngineConfig::new(EngineId::Claude),
            title: None,
            parent_thread_id: None,
            spawned_by: None,
        })
        .await
        .unwrap();
    let summary = format!(
        "## Objective\n- Keep building the parser\n{}",
        "A consequential detail.\n".repeat(3000)
    );
    let item = store
        .upsert_item(NewItem {
            id: ItemId::new(),
            thread_id: thread.id,
            run_id: None,
            parent_id: None,
            native_id: None,
            status: Status::Done,
            kind: ItemKind::Compaction {
                summary: Some(summary.clone().into()),
                tokens_before: None,
                tokens_after: None,
                switch: None,
            },
        })
        .await
        .unwrap();
    assert!(matches!(
        &item.kind,
        ItemKind::Compaction {
            summary: Some(TextContent::Stored(_)),
            ..
        }
    ));
    assert!(serde_json::to_vec(&item).unwrap().len() < 2048);
    let reopened = Store::open(dir.path()).unwrap();
    let item = reopened.item(&item.id).await.unwrap().unwrap();
    let ItemKind::Compaction {
        summary: Some(stored),
        ..
    } = item.kind
    else {
        panic!("checkpoint retained");
    };
    assert_eq!(reopened.resolve_text(&stored).await.unwrap(), summary);
}

#[tokio::test]
async fn a_compaction_summary_between_4_kib_and_the_inline_limit_is_accepted() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let project = store
        .create_project(CreateProject {
            id: ProjectId::new(),
            path: "/work/checkpoint".into(),
            name: None,
        })
        .await
        .unwrap();
    let thread = store
        .create_thread(CreateThread {
            id: ThreadId::new(),
            project_id: project.id,
            config: EngineConfig::new(EngineId::Claude),
            title: None,
            parent_thread_id: None,
            spawned_by: None,
        })
        .await
        .unwrap();
    let summary = "A consequential detail.\n".repeat(400);
    assert!(summary.len() > 4096 && summary.len() <= artisan_api::INLINE_TEXT_BYTES);
    let item = store
        .upsert_item(NewItem {
            id: ItemId::new(),
            thread_id: thread.id,
            run_id: None,
            parent_id: None,
            native_id: None,
            status: Status::Done,
            kind: ItemKind::Compaction {
                summary: Some(summary.clone().into()),
                tokens_before: None,
                tokens_after: None,
                switch: None,
            },
        })
        .await
        .unwrap();
    let ItemKind::Compaction {
        summary: Some(kept),
        ..
    } = item.kind
    else {
        panic!("checkpoint retained");
    };
    assert_eq!(store.resolve_text(&kept).await.unwrap(), summary);
}

#[tokio::test(flavor = "multi_thread")]
async fn text_a_message_no_longer_uses_is_collected_a_day_later_on_forges_clock() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicI64, Ordering};
    const DAY_MILLIS: i64 = 24 * 60 * 60 * 1000;
    let dir = tempfile::tempdir().unwrap();
    let now = Arc::new(AtomicI64::new(artisan_api::now()));
    let reading = Arc::clone(&now);
    let lock = forge_store::DataLock::acquire(dir.path()).unwrap();
    let store = Store::open_restoring_in(
        &lock,
        forge_store::Environment {
            clock: artisan_api::WallClock::new(move || reading.load(Ordering::SeqCst)),
            ..forge_store::Environment::system()
        },
    )
    .unwrap();
    let project = store
        .create_project(CreateProject {
            id: ProjectId::new(),
            path: "/work/collected".into(),
            name: None,
        })
        .await
        .unwrap();
    let thread = store
        .create_thread(CreateThread {
            id: ThreadId::new(),
            project_id: project.id,
            config: EngineConfig::new(EngineId::Codex),
            title: None,
            parent_thread_id: None,
            spawned_by: None,
        })
        .await
        .unwrap();
    let reply = |text: String| NewItem {
        id: ItemId::from("reply"),
        thread_id: thread.id.clone(),
        run_id: None,
        parent_id: None,
        native_id: None,
        status: Status::Running,
        kind: ItemKind::AssistantMessage {
            text: text.into(),
            phase: Phase::Final,
        },
    };
    let long = store
        .upsert_item(reply("a long draft\n".repeat(4096)))
        .await
        .unwrap();
    assert!(matches!(
        long.kind,
        ItemKind::AssistantMessage {
            text: TextContent::Stored(_),
            ..
        }
    ));
    store.upsert_item(reply("short".into())).await.unwrap();

    assert_eq!(store.gc_content().await.unwrap(), 0, "kept for a day");
    now.fetch_add(DAY_MILLIS + 60_000, Ordering::SeqCst);
    assert_eq!(
        store.gc_content().await.unwrap(),
        1,
        "collected once Forge's clock passes the day"
    );
}

#[tokio::test]
async fn resolve_text_short_circuits_inline_without_entering_store_read() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let before = store.read_count();

    let resolved = store
        .resolve_text(&TextContent::Inline("inline text".into()))
        .await
        .unwrap();

    assert_eq!(resolved, "inline text");
    assert_eq!(
        store.read_count(),
        before,
        "inline text must not acquire READ_SLOTS or enter Store::read"
    );
}
