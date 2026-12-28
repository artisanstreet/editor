use artisan_api::{
    BlobHash, CreateProject, CreateThread, EngineConfig, EngineId, Event, Item, ItemId, ItemKind,
    ItemsQuery, MessageDirection, Permissions, Phase, ProjectId, Question, Run, RunId, RunStatus,
    Status, ThreadId, ToolKind, Usage, now,
};
use forge_store::{Acceptance, BlobRejected, DeviceCertificate, NewItem, PairCodeHash, Store};
use std::path::Path;
use std::time::Duration;

#[expect(
    clippy::unwrap_used,
    reason = "test helper; a failure fails the calling test"
)]
async fn add_thread(store: &Store) -> ThreadId {
    let project = store
        .create_project(CreateProject {
            id: ProjectId::new(),
            path: "/work/app".into(),
            name: None,
        })
        .await
        .unwrap();
    assert_eq!(
        project.name, "app",
        "a project is named after its directory"
    );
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

#[expect(
    clippy::unwrap_used,
    reason = "test helper; a failure fails the calling test"
)]
async fn test_store(dir: &Path) -> (Store, ThreadId) {
    let store = Store::open(dir).unwrap();
    let thread = add_thread(&store).await;
    (store, thread)
}

fn message(thread: &ThreadId, id: &str, text: &str) -> NewItem {
    NewItem {
        id: ItemId::from(id),
        thread_id: thread.clone(),
        run_id: None,
        parent_id: None,
        native_id: None,
        status: Status::Done,
        kind: ItemKind::UserMessage {
            text: text.into(),
            images: Vec::new(),
            steer: false,
            from_agent: None,
            sender: None,
        },
    }
}

fn reply(thread: &ThreadId, id: &str, run: Option<&RunId>, text: &str, status: Status) -> NewItem {
    NewItem {
        id: ItemId::from(id),
        thread_id: thread.clone(),
        run_id: run.cloned(),
        parent_id: None,
        native_id: None,
        status,
        kind: ItemKind::AssistantMessage {
            text: text.into(),
            phase: Phase::Final,
        },
    }
}

fn run(thread: &ThreadId, status: RunStatus) -> Run {
    Run {
        config: None,
        id: RunId::new(),
        thread_id: thread.clone(),
        engine: EngineId::Claude,
        model: None,
        input_cutoff: 0,
        state: artisan_api::RunOutcome::of(status).map_or(
            artisan_api::RunState::Running,
            |outcome| artisan_api::RunState::Finished {
                outcome,
                error: None,
                ended_at: now(),
            },
        ),
        usage: Usage::default(),
        session_id: None,
        seq: 0,
        started_at: now(),
        continuation: None,
        seat: artisan_api::Seat::Primary,
    }
}

#[expect(
    clippy::unwrap_used,
    reason = "test helper; a failure fails the calling test"
)]
fn text(item: &Item) -> &str {
    item.preview().unwrap()
}

#[tokio::test]
async fn peer_pages_resume_at_the_stored_item_sequence_and_cross_gaps_after_removals() {
    let dir = tempfile::tempdir().unwrap();
    let (store, thread) = test_store(dir.path()).await;
    let start = store.head();
    let peer = rusqlite::Connection::open(dir.path().join("forge.sqlite3")).unwrap();
    peer.execute(include_str!("handoff/many_settings.sql"), (start, 255))
        .unwrap();
    let item = store
        .upsert_item(message(&thread, "prompt", "hello"))
        .await
        .unwrap();
    let idle = add_thread(&store).await;
    store
        .upsert_run(run(&thread, RunStatus::Running))
        .await
        .unwrap();
    store
        .remove_inactive_threads(now() + 60_000, std::collections::HashSet::new(), 8)
        .await
        .unwrap();
    store
        .set_setting("theme".into(), "day".into())
        .await
        .unwrap();
    let through = store.head();
    store
        .set_setting("theme".into(), "night".into())
        .await
        .unwrap();
    let stale = Item {
        id: ItemId::from("old"),
        thread_id: idle.clone(),
        position: 0,
        seq: start,
        ..item.clone()
    };
    peer.execute(
        include_str!("content/replace_item_body.sql"),
        (item.id.as_str(), serde_json::to_string(&stale).unwrap()),
    )
    .unwrap();

    let first = store.changes_between(start, through).await.unwrap();
    assert_eq!(first.reached, item.seq);
    let next = store.changes_between(first.reached, through).await.unwrap();
    assert_eq!(next.reached, through);
    assert_eq!(
        next.changes.last().map(|change| &change.event),
        Some(&Event::ThreadRemoved { thread_id: idle })
    );
    let mut expected = store.changes_since(start, 512).await.unwrap().unwrap();
    expected.retain(|change| change.seq <= Some(through));
    let mut observed = first.changes;
    observed.extend(next.changes);
    assert_eq!(observed, expected);
}

#[tokio::test]
#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "any other event fails the test"
)]
async fn a_client_resuming_after_a_seq_gets_every_later_change_in_order() {
    let dir = tempfile::tempdir().expect("create the test's temporary directory");
    let (store, thread) = test_store(dir.path()).await;
    store
        .upsert_item(message(&thread, "m1", "first"))
        .await
        .unwrap();
    let seen = store.head();

    let live = store
        .upsert_run(run(&thread, RunStatus::Running))
        .await
        .unwrap();
    store
        .upsert_item(reply(
            &thread,
            "a1",
            Some(&live.id),
            "partial",
            Status::Running,
        ))
        .await
        .unwrap();
    store
        .upsert_item(reply(
            &thread,
            "a1",
            Some(&live.id),
            "whole answer",
            Status::Done,
        ))
        .await
        .unwrap();
    store
        .set_setting("theme".into(), "dark".into())
        .await
        .unwrap();

    let changes = store.changes_since(seen, 100).await.unwrap().unwrap();
    let seqs: Vec<u64> = changes
        .iter()
        .map(|envelope| envelope.seq.unwrap())
        .collect();
    assert!(
        seqs.windows(2).all(|pair| pair[0] < pair[1]),
        "out of order: {seqs:?}"
    );
    assert!(seqs[0] > seen);
    assert_eq!(*seqs.last().unwrap(), store.head());

    let kinds: Vec<&str> = changes
        .iter()
        .map(|envelope| match &envelope.event {
            Event::Run { .. } => "run",
            Event::Item { item } => {
                assert_eq!(text(item), "whole answer");
                "item"
            }
            Event::Thread { .. } => "thread",
            Event::Setting { key, value } => {
                assert_eq!((key.as_str(), value.as_str()), ("theme", Some("dark")));
                "setting"
            }
            other => panic!("unexpected {other:?}"),
        })
        .collect();
    assert_eq!(kinds, ["run", "thread", "item", "setting"]);

    assert_eq!(store.changes_since(0, 3).await.unwrap(), None);
    let state = store.state().await.unwrap();
    assert_eq!(state.head, store.head());
    assert_eq!(
        state.runs,
        vec![store.run(&live.id).await.unwrap().unwrap()]
    );
    assert_eq!(state.settings["theme"], "dark");
}

#[tokio::test]
async fn updating_an_item_keeps_its_place_and_a_finished_item_never_reopens() {
    let dir = tempfile::tempdir().expect("create the test's temporary directory");
    let (store, thread) = test_store(dir.path()).await;
    let initial_activity = store.thread(&thread).await.unwrap().unwrap().activity_seq;
    let first = store
        .upsert_item(reply(&thread, "a1", None, "draft", Status::Running))
        .await
        .unwrap();
    let second = store
        .upsert_item(message(&thread, "m2", "steer"))
        .await
        .unwrap();

    let mut completion = reply(&thread, "a1", None, "final", Status::Done);
    completion.native_id = Some("engine-draft".into());
    let done = store.upsert_item(completion).await.unwrap();
    assert_eq!(
        store
            .item_by_native(&thread, None, "engine-draft")
            .await
            .unwrap(),
        Some(done.clone())
    );
    assert_eq!(
        (done.position, done.created_at),
        (first.position, first.created_at)
    );
    assert!(done.seq > second.seq);

    let late = store
        .upsert_item(reply(&thread, "a1", None, "final!", Status::Running))
        .await
        .unwrap();
    assert_eq!(late.status, Status::Done);
    assert_eq!(text(&late), "final!");

    let finished = store.head();
    let stale = store
        .set_item_status(late.id.clone(), Status::Running)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stale.status, Status::Done);
    assert_eq!(store.head(), finished);
    assert_eq!(store.item(&late.id).await.unwrap(), Some(late));

    let mut update = reply(&thread, "a1", None, "final!", Status::Running);
    update.native_id = Some("engine-reply".into());
    let saved = store.record_engine_item(update).await.unwrap();
    assert_eq!(saved.status, Status::Done);
    assert_eq!(store.head(), finished);
    assert_eq!(
        store.native_id(&first.id).await.unwrap().as_deref(),
        Some("engine-reply")
    );

    let page = store
        .items_page(
            &thread,
            ItemsQuery {
                before: None,
                after: None,
                limit: None,
            },
        )
        .await
        .unwrap();
    let ids: Vec<&str> = page.items.iter().map(|item| item.id.as_str()).collect();
    assert_eq!(ids, ["a1", "m2"]);

    let thread = store.thread(&thread).await.unwrap().unwrap();
    assert_eq!(
        thread.activity_seq, initial_activity,
        "raw Item updates do not mark activity"
    );
}

#[tokio::test]
async fn a_retried_send_stores_the_message_once() {
    let dir = tempfile::tempdir().expect("create the test's temporary directory");
    let (store, thread) = test_store(dir.path()).await;
    let (sent, created) = store
        .insert_user_message(message(&thread, "m1", "hello"))
        .await
        .unwrap();
    assert!(created);

    let events = store.subscribe();
    let (again, created) = store
        .insert_user_message(message(&thread, "m1", "hello"))
        .await
        .unwrap();
    assert!(!created);
    assert_eq!(again, sent);
    events
        .try_recv()
        .expect_err("a retry must not publish anything");

    let page = store
        .items_page(
            &thread,
            ItemsQuery {
                before: None,
                after: None,
                limit: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(page.items.len(), 1);
    assert_eq!(text(&page.items[0]), "hello");
}

#[tokio::test]
async fn paging_walks_back_from_the_tail_and_forward_with_more() {
    let dir = tempfile::tempdir().expect("create the test's temporary directory");
    let (store, thread) = test_store(dir.path()).await;
    let mut positions = Vec::new();
    for index in 0..7 {
        let item = store
            .upsert_item(message(&thread, &format!("m{index}"), "x"))
            .await
            .unwrap();
        positions.push(item.position);
    }
    let page = |before, after| {
        let store = store.clone();
        let thread = thread.clone();
        async move {
            let page = store
                .items_page(
                    &thread,
                    ItemsQuery {
                        before,
                        after,
                        limit: Some(3),
                    },
                )
                .await
                .unwrap();
            let ids: Vec<String> = page.items.iter().map(|item| item.id.0.clone()).collect();
            (ids, page.more)
        }
    };

    assert_eq!(
        page(None, None).await,
        (vec!["m4".into(), "m5".into(), "m6".into()], true)
    );
    assert_eq!(
        page(Some(positions[4]), None).await,
        (vec!["m1".into(), "m2".into(), "m3".into()], true)
    );
    assert_eq!(
        page(Some(positions[1]), None).await,
        (vec!["m0".into()], false)
    );
    assert_eq!(
        page(None, Some(positions[0])).await,
        (vec!["m1".into(), "m2".into(), "m3".into()], true)
    );
    assert_eq!(
        page(None, Some(positions[3])).await,
        (vec!["m4".into(), "m5".into(), "m6".into()], false)
    );
    assert_eq!(page(None, Some(positions[6])).await, (vec![], false));
}

#[tokio::test]
async fn restarting_forge_interrupts_live_runs_and_cancels_their_waiting_items() {
    let dir = tempfile::tempdir().expect("create the test's temporary directory");
    let (thread, live, finished, seen) = {
        let store = Store::open(dir.path()).unwrap();
        let thread = add_thread(&store).await;
        let finished = store
            .upsert_run(run(&thread, RunStatus::Done))
            .await
            .unwrap();
        let live = store
            .upsert_run(run(&thread, RunStatus::Running))
            .await
            .unwrap();
        store
            .upsert_item(message(&thread, "m1", "go"))
            .await
            .unwrap();
        let mut tool = reply(&thread, "t1", Some(&live.id), "", Status::Running);
        tool.kind = ItemKind::Tool {
            tool: ToolKind::Shell {
                command: "cargo test".into(),
                cwd: None,
                background: false,
                watch: false,
            },
            title: None,
            output: None,
            exit_code: None,
            approval: None,
        };
        tool.native_id = Some("toolu_1".into());
        store.upsert_item(tool).await.unwrap();
        for (id, blocking) in [("q1", true), ("q2", false)] {
            let mut question = reply(&thread, id, Some(&live.id), "", Status::AwaitingUser);
            question.kind = ItemKind::Question {
                answer_text: None,
                blocking,
                questions: vec![Question {
                    id: "q".into(),
                    header: None,
                    text: "Which?".into(),
                    multi_select: false,
                    options: Vec::new().into(),
                }]
                .into(),
                answers: None,
            };
            store.upsert_item(question).await.unwrap();
        }
        (thread, live, finished, store.head())
    };

    let store = Store::open(dir.path()).unwrap();
    let run = store.run(&live.id).await.unwrap().unwrap();
    assert_eq!(run.status(), RunStatus::Interrupted);
    assert!(run.ended_at().is_some());
    assert_eq!(store.run(&finished.id).await.unwrap().unwrap(), finished);

    let tool = store
        .item_by_native(&thread, Some(&live.id), "toolu_1")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(tool.status, Status::Cancelled);
    assert_eq!(
        store.native_id(&tool.id).await.unwrap().as_deref(),
        Some("toolu_1")
    );
    for (id, status) in [
        ("q1", Status::Cancelled),
        ("q2", Status::AwaitingUser),
        ("m1", Status::Done),
    ] {
        let item = store.item(&ItemId::from(id)).await.unwrap().unwrap();
        assert_eq!(item.status, status, "{id}");
    }

    let changes = store.changes_since(seen, 100).await.unwrap().unwrap();
    assert!(changes.iter().any(|envelope| matches!(&envelope.event,
        Event::Run { run } if run.status() == RunStatus::Interrupted)));
    assert_eq!(
        store.latest_run(&thread).await.unwrap().unwrap().id,
        live.id
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn subscribers_see_concurrent_writes_in_seq_order() {
    let dir = tempfile::tempdir().expect("create the test's temporary directory");
    let (store, thread) = test_store(dir.path()).await;
    let start = store.head();
    let events = store.subscribe();

    let writers: Vec<_> = (0..8)
        .map(|writer| {
            let store = store.clone();
            let thread = thread.clone();
            tokio::spawn(async move {
                for index in 0..25 {
                    let id = format!("w{writer}-{index}");
                    store.upsert_item(message(&thread, &id, "x")).await.unwrap();
                }
            })
        })
        .collect();
    for writer in writers {
        writer.await.unwrap();
    }

    let mut seqs = Vec::new();
    while let Ok(envelope) = events.try_recv() {
        seqs.push(envelope.seq.unwrap());
    }
    let expected: Vec<u64> = (start + 1..=start + 200).collect();
    assert_eq!(seqs, expected);
    assert_eq!(store.head(), start + 200);
}

#[tokio::test]
async fn blobs_are_stored_once_by_content_and_only_webp_is_accepted() {
    let dir = tempfile::tempdir().expect("create the test's temporary directory");
    let store = Store::open(dir.path()).unwrap();
    let webp = webp::Encoder::from_rgb(&[7, 7, 7], 1, 1)
        .encode_lossless()
        .to_vec();

    let first = store.put_blob(webp.clone()).await.unwrap();
    let again = store.put_blob(webp.clone()).await.unwrap();
    assert_eq!(first, again);
    assert_eq!(first.bytes, webp.len() as u64);
    let path = store.blob_path(&first.hash).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), webp);
    assert_eq!(
        path.parent().unwrap().file_name().unwrap().to_str(),
        Some(first.hash.as_str().split_at(2).0)
    );

    let png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    let error = store.put_blob(png).await.unwrap_err();
    assert!(
        matches!(
            *error.cause,
            forge_store::BlobFailure::Rejected(BlobRejected::NotWebp)
        ),
        "a PNG is refused as not WebP: {error}"
    );

    assert_eq!(store.blob_path(&BlobHash("../../etc/passwd".into())), None);
    assert_eq!(store.blob_path(&BlobHash("0".repeat(64))), None);
}

#[tokio::test]
async fn a_pairing_code_works_once_and_not_after_it_expires() {
    let dir = tempfile::tempdir().expect("create the test's temporary directory");
    let store = Store::open(dir.path()).unwrap();
    let now = now();
    store
        .add_pair_code(PairCodeHash::of("fresh"), now + 600_000)
        .await
        .unwrap();
    store
        .add_pair_code(PairCodeHash::of("stale"), now - 1)
        .await
        .unwrap();

    let pair = |code: &str, key: &str| {
        store.pair_device(
            PairCodeHash::of(code),
            "Laptop".into(),
            DeviceCertificate::from_der(key.as_bytes()),
        )
    };
    let device = pair("fresh", "key-a").await.unwrap().unwrap();
    assert_eq!(pair("fresh", "key-b").await.unwrap(), None);
    assert_eq!(pair("stale", "key-c").await.unwrap(), None);
    assert_eq!(
        store
            .is_authorized(&DeviceCertificate::from_der(b"key-a"))
            .await
            .unwrap(),
        Some(device.clone())
    );
    assert_eq!(
        store
            .is_authorized(&DeviceCertificate::from_der(b"key-b"))
            .await
            .unwrap(),
        None
    );

    let mut revocations = store.subscribe_revocations();
    assert!(store.revoke_device(&device).await.unwrap());
    assert_eq!(
        store
            .is_authorized(&DeviceCertificate::from_der(b"key-a"))
            .await
            .unwrap(),
        None
    );
    assert_eq!(revocations.recv().await.unwrap(), device);
}

#[tokio::test]
async fn abandoned_pairing_codes_do_not_pile_up() {
    let dir = tempfile::tempdir().expect("create the test's temporary directory");
    let store = Store::open(dir.path()).unwrap();
    let now = now();
    for attempt in 0..20 {
        store
            .add_pair_code(PairCodeHash::of(&format!("abandoned-{attempt}")), now - 1)
            .await
            .unwrap();
    }
    store
        .add_pair_code(PairCodeHash::of("current"), now + 600_000)
        .await
        .unwrap();
    forge_store::admin::Admin::open(dir.path())
        .unwrap()
        .add_pair_code(&PairCodeHash::of("from-ae"), now + 600_000)
        .unwrap();

    let stored: i64 = rusqlite::Connection::open(dir.path().join("forge.sqlite3"))
        .unwrap()
        .query_row(include_str!("store/count_pair_codes.sql"), [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(stored, 2);
}

#[tokio::test]
async fn a_device_revoked_by_another_process_is_refused_next() {
    let dir = tempfile::tempdir().expect("create the test's temporary directory");
    let store = Store::open(dir.path()).unwrap();
    let device = store
        .add_device("Laptop".into(), DeviceCertificate::from_der(b"key-a"))
        .await
        .unwrap();
    assert_eq!(
        store
            .is_authorized(&DeviceCertificate::from_der(b"key-a"))
            .await
            .unwrap(),
        Some(device.clone())
    );
    let mut revocations = store.subscribe_revocations();
    let admin = forge_store::admin::Admin::open(dir.path()).unwrap();
    assert!(admin.revoke_device(device.as_str()).unwrap().is_some());
    assert_eq!(
        store
            .is_authorized(&DeviceCertificate::from_der(b"key-a"))
            .await
            .unwrap(),
        None
    );
    assert_eq!(revocations.try_recv().unwrap(), device);
}

#[tokio::test]
async fn old_permission_choices_become_auto_or_full() {
    let dir = tempfile::tempdir().expect("create the test's temporary directory");
    let seed = tempfile::tempdir().expect("create the test's temporary directory");
    let (asks, never_asks) = {
        let store = Store::open(seed.path()).unwrap();
        (add_thread(&store).await, add_thread(&store).await)
    };
    let conn = rusqlite::Connection::open(dir.path().join("forge.sqlite3")).unwrap();
    conn.execute_batch(include_str!("fixtures/schema-v3.sql"))
        .unwrap();
    conn.execute(
        include_str!("store/attach_seed.sql"),
        [seed.path().join("forge.sqlite3").to_str().unwrap()],
    )
    .unwrap();
    conn.execute_batch(include_str!("store/copy_seed.sql"))
        .unwrap();
    for (thread, approvals) in [(&asks, "on_request"), (&never_asks, "never")] {
        conn.execute(
            include_str!("store/legacy_thread_permissions.sql"),
            rusqlite::params![thread.to_string(), approvals],
        )
        .unwrap();
    }
    conn.execute(
        include_str!("store/legacy_default_config.sql"),
        [r#"{"engine":"codex","model":null,"effort":null,"access":"full","approvals":"never","options":{}}"#],
    )
    .unwrap();
    drop(conn);

    let state = Store::open(dir.path()).unwrap().state().await.unwrap();
    let permissions = |id: &ThreadId| {
        state
            .threads
            .iter()
            .find(|thread| &thread.id == id)
            .map(|thread| thread.config.permissions)
    };
    assert_eq!(permissions(&asks), Some(Permissions::Auto));
    assert_eq!(permissions(&never_asks), Some(Permissions::Full));
    let default: EngineConfig =
        serde_json::from_value(state.settings["default_engine_config"].clone()).unwrap();
    assert_eq!(default.permissions, Permissions::Full);
}

#[tokio::test]
async fn thread_creation_rejects_a_missing_project_without_writes_and_replays_existing_ids() {
    let dir = tempfile::tempdir().expect("create the test's temporary directory");
    let (store, thread) = test_store(dir.path()).await;
    let missing_project = ProjectId::new();
    let mut request = CreateThread {
        id: ThreadId::new(),
        project_id: missing_project.clone(),
        config: EngineConfig::new(EngineId::Claude),
        title: Some("must not be saved".into()),
        parent_thread_id: None,
        spawned_by: None,
    };
    let head = store.head();
    let error = store.create_thread(request.clone()).await.unwrap_err();
    assert!(matches!(
        error,
        forge_store::CreateThreadError::ProjectNotFound { ref project, .. } if *project == missing_project
    ));
    assert_eq!(store.head(), head);
    assert!(store.thread(&request.id).await.unwrap().is_none());

    request.id = thread.clone();
    let existing = store.thread(&thread).await.unwrap().unwrap();
    assert_eq!(store.create_thread(request).await.unwrap(), existing);
    assert_eq!(store.head(), head);
}

#[tokio::test]
async fn threads_are_refused_under_removed_projects_and_with_impossible_lineage() {
    let dir = tempfile::tempdir().expect("create the test's temporary directory");
    let (store, parent) = test_store(dir.path()).await;
    let project = store.thread(&parent).await.unwrap().unwrap().project_id;
    let other = add_thread(&store).await;
    let foreign_agent = ItemId::new();
    store
        .upsert_item(NewItem {
            id: foreign_agent.clone(),
            thread_id: other,
            run_id: None,
            parent_id: None,
            native_id: None,
            status: Status::Running,
            kind: ItemKind::Agent {
                name: None,
                description: "elsewhere".into(),
                prompt: None,
                agent_id: None,
                context_used: None,
                model: None,
                background: false,
                result: None,
                label: None,
                engine: None,
                thread: None,
                machine: None,
            },
        })
        .await
        .unwrap();
    let request = |parent_thread_id: Option<ThreadId>, spawned_by: Option<ItemId>| CreateThread {
        id: ThreadId::new(),
        project_id: project.clone(),
        config: EngineConfig::new(EngineId::Claude),
        title: None,
        parent_thread_id,
        spawned_by,
    };
    let refusal = |error: forge_store::CreateThreadError| error;
    let head = store.head();

    let mut own_parent = request(None, None);
    own_parent.parent_thread_id = Some(own_parent.id.clone());
    assert!(matches!(
        refusal(store.create_thread(own_parent).await.unwrap_err()),
        forge_store::CreateThreadError::ParentNotFound { .. }
    ));
    assert!(matches!(
        refusal(
            store
                .create_thread(request(Some(ThreadId::new()), None))
                .await
                .unwrap_err()
        ),
        forge_store::CreateThreadError::ParentNotFound { .. }
    ));
    assert!(matches!(
        refusal(
            store
                .create_thread(request(None, Some(ItemId::new())))
                .await
                .unwrap_err()
        ),
        forge_store::CreateThreadError::AgentWithoutParent { .. }
    ));
    assert!(matches!(
        refusal(
            store
                .create_thread(request(Some(parent.clone()), Some(foreign_agent)))
                .await
                .unwrap_err()
        ),
        forge_store::CreateThreadError::AgentNotInParent { .. }
    ));
    assert_eq!(store.head(), head);

    store
        .create_thread(request(Some(parent), None))
        .await
        .unwrap();
    store.remove_project(&project).await.unwrap();
    assert!(matches!(
        refusal(store.create_thread(request(None, None)).await.unwrap_err()),
        forge_store::CreateThreadError::ProjectRemoved { .. }
    ));
}

#[tokio::test]
async fn a_message_saved_during_spawn_cannot_own_a_child_thread() {
    let dir = tempfile::tempdir().unwrap();
    let (store, parent) = test_store(dir.path()).await;
    let head = store.head();
    let non_agent = message(&parent, "not-an-agent", "hello");
    let child = CreateThread {
        id: ThreadId::new(),
        project_id: store.thread(&parent).await.unwrap().unwrap().project_id,
        config: EngineConfig::new(EngineId::Claude),
        title: None,
        parent_thread_id: Some(parent),
        spawned_by: Some(non_agent.id.clone()),
    };
    let error = store
        .spawn_agent(
            non_agent,
            child,
            artisan_api::SendMessage {
                id: ItemId::new(),
                text: "go".to_owned(),
                images: Vec::new(),
                config: None,
                draft: None,
                steer: artisan_api::Steer::Queue,
            },
            Acceptance::default(),
        )
        .await
        .unwrap_err();
    assert!(matches!(
        *error.cause,
        forge_store::SpawnFailure::Thread(forge_store::CreateThreadError::AgentNotInParent { .. })
    ));
    assert_eq!(store.head(), head);
}

#[tokio::test]
async fn a_run_stays_in_the_thread_it_started_in() {
    let dir = tempfile::tempdir().expect("create the test's temporary directory");
    let (store, thread) = test_store(dir.path()).await;
    let other = add_thread(&store).await;
    let started = store
        .upsert_run(run(&thread, RunStatus::Running))
        .await
        .unwrap();
    let mut moved = started.clone();
    moved.thread_id = other.clone();
    moved
        .finish(artisan_api::RunOutcome::Done, None, now())
        .unwrap();

    let error = store.upsert_run(moved).await.unwrap_err();

    assert!(
        matches!(*error.cause, forge_store::WriteFailure::RunMoved(_)),
        "a run that changes thread is refused as moved: {error}"
    );
    assert_eq!(store.latest_run(&thread).await.unwrap(), Some(started));
    assert_eq!(store.latest_run(&other).await.unwrap(), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_checkpoint_a_reader_held_back_finishes_once_the_reader_lets_go() {
    let dir = tempfile::tempdir().expect("create the test's temporary directory");
    let (store, thread) = test_store(dir.path()).await;
    let database = dir.path().join("forge.sqlite3");
    let on_disk = || std::fs::metadata(&database).unwrap().len();
    let logical = || {
        let conn = rusqlite::Connection::open(&database).unwrap();
        let pages: u64 = conn
            .query_row(include_str!("store/page_count.sql"), [], |row| row.get(0))
            .unwrap();
        let size: u64 = conn
            .query_row(include_str!("store/page_size.sql"), [], |row| row.get(0))
            .unwrap();
        pages * size
    };
    let before = on_disk();
    let reader = rusqlite::Connection::open(&database).unwrap();
    reader
        .execute_batch(include_str!("store/begin.sql"))
        .unwrap();
    let _: i64 = reader
        .query_row(include_str!("store/count_items.sql"), [], |row| row.get(0))
        .unwrap();
    for index in 0..600 {
        store
            .upsert_item(message(&thread, &format!("held-{index}"), "x"))
            .await
            .unwrap();
    }
    test_support::wait::wait_until(
        "a checkpoint up to the reader",
        Duration::from_secs(30),
        || on_disk() > before,
    );
    assert!(
        on_disk() < logical(),
        "the reader held the newer commits back"
    );

    reader
        .execute_batch(include_str!("store/commit.sql"))
        .unwrap();

    test_support::wait::wait_until(
        "the held-back commits to reach the database file",
        Duration::from_secs(30),
        || on_disk() >= logical(),
    );
}

#[tokio::test]
async fn unchanged_values_publish_nothing_and_read_markers_never_regress() {
    let dir = tempfile::tempdir().expect("create the test's temporary directory");
    let (store, thread) = test_store(dir.path()).await;
    let input = message(&thread, "unchanged", "hello");
    let item = store.upsert_item(input.clone()).await.unwrap();
    let run = store
        .upsert_run(run(&thread, RunStatus::Running))
        .await
        .unwrap();
    store
        .set_setting("theme".into(), serde_json::json!("dark"))
        .await
        .unwrap();
    let update = artisan_api::UpdateThread {
        read_seq: Some(store.head()),
        ..Default::default()
    };
    store.update_thread(&thread, update.clone()).await.unwrap();
    let head = store.head();
    let events = store.subscribe();
    assert_eq!(store.upsert_item(input).await.unwrap(), item);
    assert_eq!(store.upsert_run(run.clone()).await.unwrap(), run);
    store
        .set_setting("theme".into(), serde_json::json!("dark"))
        .await
        .unwrap();
    store.update_thread(&thread, update).await.unwrap();
    store
        .update_thread(
            &thread,
            artisan_api::UpdateThread {
                read_seq: Some(0),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(store.head(), head);
    events
        .try_recv()
        .expect_err("the refused write emitted no event");
}

#[tokio::test]
async fn restart_preserves_accepted_input_for_delivery() {
    let dir = tempfile::tempdir().expect("create the test's temporary directory");
    let thread;
    {
        let (store, id) = test_store(dir.path()).await;
        thread = id;
        let mut input = message(&thread, "pending", "not delivered");
        input.status = Status::Running;
        store.insert_user_message(input).await.unwrap();
    }
    let reopened = Store::open(dir.path()).unwrap();
    let pending = reopened.pending_inputs(&thread).await.unwrap().items;
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].id.as_str(), "pending");
    assert_eq!(pending[0].status, Status::Running);
}

#[tokio::test]
async fn a_message_id_cannot_change_content_or_thread() {
    let dir = tempfile::tempdir().expect("create the test's temporary directory");
    let (store, thread) = test_store(dir.path()).await;
    store
        .insert_user_message(message(&thread, "fixed", "original"))
        .await
        .unwrap();
    let head = store.head();
    store
        .insert_user_message(message(&thread, "fixed", "changed"))
        .await
        .expect_err("the same message id with other content is refused");
    let other = add_thread(&store).await;
    let after_thread = store.head();
    store
        .insert_user_message(message(&other, "fixed", "original"))
        .await
        .expect_err("the same message id in another thread is refused");
    assert_eq!(store.head(), after_thread);
    assert!(after_thread > head);
}

#[tokio::test]
async fn pairing_failure_does_not_consume_the_invitation() {
    let dir = tempfile::tempdir().expect("create the test's temporary directory");
    let store = Store::open(dir.path()).unwrap();
    store
        .add_pair_code(PairCodeHash::of("invite"), now() + 60_000)
        .await
        .unwrap();
    let conn = rusqlite::Connection::open(dir.path().join("forge.sqlite3")).unwrap();
    conn.execute_batch(include_str!("store/reject_device_trigger.sql"))
        .unwrap();
    store
        .pair_device(
            PairCodeHash::of("invite"),
            "Laptop".into(),
            DeviceCertificate::from_der(b"certificate"),
        )
        .await
        .expect_err("pairing with an unknown invitation is refused");
    conn.execute_batch(include_str!("store/drop_reject_device.sql"))
        .unwrap();
    let id = store
        .pair_device(
            PairCodeHash::of("invite"),
            "Laptop".into(),
            DeviceCertificate::from_der(b"certificate"),
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        store
            .is_authorized(&DeviceCertificate::from_der(b"certificate"))
            .await
            .unwrap(),
        Some(id)
    );
    assert!(
        store
            .pair_device(
                PairCodeHash::of("invite"),
                "Laptop".into(),
                DeviceCertificate::from_der(b"certificate"),
            )
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn replaying_a_send_cannot_change_config_or_title() {
    let dir = tempfile::tempdir().expect("create the test's temporary directory");
    let (store, thread) = test_store(dir.path()).await;
    let command = artisan_api::SendMessage {
        draft: None,
        steer: artisan_api::Steer::Queue,
        id: ItemId::new(),
        text: "First title\nbody".into(),
        images: Vec::new(),
        config: Some(EngineConfig::new(EngineId::Codex)),
    };
    let (input, created, _) = store
        .send_message(
            thread.clone(),
            command.clone(),
            Acceptance {
                title: Some("First title".into()),
                remember_config: true,
                from_agent: None,
                sender: None,
            },
        )
        .await
        .unwrap();
    assert!(created);
    let (follow_up, created, _) = store
        .send_message(
            thread.clone(),
            artisan_api::SendMessage {
                id: ItemId::new(),
                text: "Follow up".into(),
                config: None,
                ..command.clone()
            },
            Acceptance::default(),
        )
        .await
        .unwrap();
    assert!(created);
    let head = store.head();
    let mut replay = command;
    replay.config = Some(EngineConfig::new(EngineId::OpenCode));
    let (again, created, _) = store
        .send_message(
            thread.clone(),
            replay,
            Acceptance {
                title: Some("Replayed title".into()),
                remember_config: true,
                from_agent: None,
                sender: None,
            },
        )
        .await
        .unwrap();
    assert!(!created);
    assert_eq!(again, input);
    assert_eq!(store.head(), head);
    let query = ItemsQuery {
        before: None,
        after: None,
        limit: Some(10),
    };
    let page = store.transcript_page(&thread, None, query).await.unwrap();
    assert_eq!(page.items, [input, follow_up]);
    let thread = store.thread(&thread).await.unwrap().unwrap();
    assert_eq!(thread.config.engine, EngineId::Codex);
    assert_eq!(thread.title.as_deref(), Some("First title"));
}

#[tokio::test]
async fn concurrent_skill_changes_and_unrelated_mcp_edits_survive() {
    let dir = tempfile::tempdir().expect("create the test's temporary directory");
    let store = Store::open(dir.path()).unwrap();
    let (left, right) = tokio::join!(
        store.set_skill_enabled("local.review".into(), false),
        store.set_skill_enabled("local.deploy".into(), false)
    );
    left.unwrap();
    right.unwrap();
    assert_eq!(
        store.setting("disabled_skills").await.unwrap(),
        Some(serde_json::json!(["local.deploy", "local.review"]))
    );
    let left = artisan_api::McpServer {
        name: "left".into(),
        command: "left-server".into(),
        ..Default::default()
    };
    let right = artisan_api::McpServer {
        name: "right".into(),
        command: "right-server".into(),
        ..Default::default()
    };
    let (a, b) = tokio::join!(
        store.mutate_mcp(artisan_api::McpMutation::Upsert {
            previous: None,
            server: left.clone()
        }),
        store.mutate_mcp(artisan_api::McpMutation::Upsert {
            previous: None,
            server: right.clone()
        })
    );
    assert_eq!(a.unwrap().forgotten.into_names(), <[String; 0]>::default());
    assert_eq!(b.unwrap().forgotten.into_names(), <[String; 0]>::default());
    let mut edited = left.clone();
    edited.command = "new-left-server".into();
    let servers = store
        .mutate_mcp(artisan_api::McpMutation::Upsert {
            previous: Some(left.clone()),
            server: edited.clone(),
        })
        .await
        .unwrap();
    assert_eq!(servers.forgotten.into_names(), <[String; 0]>::default());
    assert_eq!(servers.servers, vec![edited, right]);
    store
        .mutate_mcp(artisan_api::McpMutation::Remove { previous: left })
        .await
        .expect_err("stale deletion must not remove a newer edit");
}

#[tokio::test]
async fn a_config_bundle_that_removes_a_server_names_it_so_its_sign_ins_end() {
    let dir = tempfile::tempdir().expect("create the test's temporary directory");
    let store = Store::open(dir.path()).unwrap();
    let server = artisan_api::McpServer {
        name: "linear".into(),
        url: Some("https://mcp.linear.app/mcp".into()),
        ..Default::default()
    };
    let bundle = |mcp| forge_store::ConfigBundle {
        enable_skills: Vec::new(),
        prompt: None,
        mcp,
        record: serde_json::json!({}),
    };
    let forgotten = |commit| match commit {
        forge_store::BundleCommit::Applied { forgotten } => forgotten.into_names(),
        forge_store::BundleCommit::PromptChanged { latest } => {
            panic!("a bundle without a prompt hit prompt version {latest}")
        }
    };
    let added = store
        .apply_config_bundle(bundle(vec![artisan_api::McpMutation::Upsert {
            previous: None,
            server: server.clone(),
        }]))
        .await
        .unwrap();
    assert_eq!(forgotten(added), <[String; 0]>::default());
    let removed = store
        .apply_config_bundle(bundle(vec![artisan_api::McpMutation::Remove {
            previous: server,
        }]))
        .await
        .unwrap();
    assert_eq!(
        forgotten(removed),
        ["linear"],
        "a synced removal has to end the server's pending sign-ins"
    );
}

#[tokio::test]
async fn removing_an_mcp_server_forgets_its_sign_in() {
    use forge_store::McpSecret;
    let dir = tempfile::tempdir().expect("create the test's temporary directory");
    let store = Store::open(dir.path()).unwrap();
    let server = artisan_api::McpServer {
        name: "linear".into(),
        url: Some("https://mcp.linear.app/mcp".into()),
        ..Default::default()
    };
    let url = server.url.clone().unwrap();
    let added = store
        .mutate_mcp(artisan_api::McpMutation::Upsert {
            previous: None,
            server: server.clone(),
        })
        .await
        .unwrap();
    assert_eq!(added.forgotten.into_names(), <[String; 0]>::default());
    for secret in [McpSecret::Tokens, McpSecret::Client] {
        assert!(
            store
                .set_mcp_secret("linear".into(), url.clone(), secret, "account-a".into())
                .await
                .unwrap()
        );
    }

    let removed = store
        .mutate_mcp(artisan_api::McpMutation::Remove {
            previous: server.clone(),
        })
        .await
        .unwrap();
    assert_eq!(removed.forgotten.into_names(), ["linear"]);
    let added = store
        .mutate_mcp(artisan_api::McpMutation::Upsert {
            previous: None,
            server,
        })
        .await
        .unwrap();
    assert_eq!(added.forgotten.into_names(), <[String; 0]>::default());

    for secret in [McpSecret::Tokens, McpSecret::Client] {
        assert_eq!(store.secret(&secret.key("linear")).await.unwrap(), None);
    }
    assert!(
        !store
            .set_mcp_secret(
                "linear".into(),
                "https://elsewhere.example/mcp".into(),
                McpSecret::Tokens,
                "late sign-in".into(),
            )
            .await
            .unwrap(),
        "a sign-in that finishes for a removed or changed server keeps nothing"
    );
    assert_eq!(
        store
            .secret(&McpSecret::Tokens.key("linear"))
            .await
            .unwrap(),
        None
    );
}

#[tokio::test]
async fn draft_compare_and_swap_and_acceptance_preserve_newer_input() {
    use artisan_api::{DraftRevision, SendMessage, WriteDraft};
    let dir = tempfile::tempdir().expect("create the test's temporary directory");
    let (store, thread) = test_store(dir.path()).await;
    let saved = store
        .set_draft(
            "scope".into(),
            WriteDraft {
                expected_revision: 0,
                body: serde_json::json!({"text":"first"}),
            },
        )
        .await
        .unwrap();
    assert!(saved.saved);
    let stale = store
        .set_draft(
            "scope".into(),
            WriteDraft {
                expected_revision: 0,
                body: serde_json::Value::Null,
            },
        )
        .await
        .unwrap();
    assert!(!stale.saved);
    let newer = store
        .set_draft(
            "scope".into(),
            WriteDraft {
                expected_revision: saved.current.revision,
                body: serde_json::json!({"text":"newer"}),
            },
        )
        .await
        .unwrap();
    let command = SendMessage {
        id: ItemId::new(),
        text: "first".into(),
        images: vec![],
        config: None,
        draft: Some(DraftRevision {
            scope: "scope".into(),
            revision: saved.current.revision,
        }),
        steer: artisan_api::Steer::Queue,
    };
    store
        .send_message(thread.clone(), command.clone(), Acceptance::default())
        .await
        .unwrap();
    assert_eq!(store.draft("scope").await.unwrap(), newer.current);
    let mut accepted = command;
    accepted.id = ItemId::new();
    accepted.draft.as_mut().unwrap().revision = newer.current.revision;
    store
        .send_message(thread, accepted, Acceptance::default())
        .await
        .unwrap();
    let cleared = store.draft("scope").await.unwrap();
    assert!(cleared.body.is_null());
    assert!(cleared.revision > newer.current.revision);
    assert!(
        !store
            .set_draft(
                "scope".into(),
                WriteDraft {
                    expected_revision: newer.current.revision,
                    body: newer.current.body
                }
            )
            .await
            .unwrap()
            .saved
    );
}

#[tokio::test]
async fn settlement_is_monotonic_and_cannot_acknowledge_future_activity() {
    let dir = tempfile::tempdir().expect("create the test's temporary directory");
    let (store, thread) = test_store(dir.path()).await;
    store
        .insert_user_message(message(&thread, "settle-input", "hello"))
        .await
        .unwrap();
    let settled = store
        .settle_thread(&thread, u64::MAX)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(settled.settled_seq, settled.activity_seq);
    let head = store.head();
    assert_eq!(
        store.settle_thread(&thread, 0).await.unwrap().unwrap(),
        settled
    );
    assert_eq!(store.head(), head);
}

#[tokio::test]
#[expect(clippy::too_many_lines, reason = "one scenario walked step by step")]
async fn inspector_controls_survive_history_paging_and_root_plan_owns_checklist() {
    use artisan_api::{FileChange, FileOp, PlanStep, StepStatus};
    let dir = tempfile::tempdir().expect("create the test's temporary directory");
    let (store, thread) = test_store(dir.path()).await;
    let mut shell = message(&thread, "background-shell", "");
    shell.status = Status::Running;
    shell.kind = ItemKind::Tool {
        tool: ToolKind::Shell {
            command: "long job".into(),
            cwd: Some("/work/app".into()),
            background: true,
            watch: false,
        },
        title: None,
        output: None,
        exit_code: None,
        approval: None,
    };
    store.upsert_item(shell).await.unwrap();
    let mut foreground = message(&thread, "foreground-shell", "");
    foreground.status = Status::Running;
    foreground.kind = ItemKind::Tool {
        tool: ToolKind::Shell {
            command: "cargo test".into(),
            cwd: None,
            background: false,
            watch: false,
        },
        title: None,
        output: None,
        exit_code: None,
        approval: None,
    };
    store.upsert_item(foreground).await.unwrap();
    let progress = artisan_api::WorkflowProgress {
        phases: vec![artisan_api::WorkflowPhase {
            title: "Review".into(),
            agents: vec![artisan_api::WorkflowAgent {
                label: "review:bugs".into(),
                state: artisan_api::WorkflowAgentState::Running,
            }],
        }],
        unphased: Vec::new(),
    };
    let mut workflow = message(&thread, "workflow", "");
    workflow.status = Status::Running;
    workflow.kind = ItemKind::Tool {
        tool: ToolKind::Workflow {
            name: Some("review-changes".into()),
            input: None,
            progress: Some(progress.clone()),
        },
        title: None,
        output: None,
        exit_code: None,
        approval: None,
    };
    store.upsert_item(workflow).await.unwrap();
    let mut root = message(&thread, "root-plan", "");
    root.kind = ItemKind::Plan {
        steps: vec![PlanStep {
            text: "root task".into(),
            status: StepStatus::Pending,
        }]
        .into(),
        proposal: None,
        approval: None,
    };
    store.upsert_item(root.clone()).await.unwrap();
    let mut child = root;
    child.id = "child-plan".into();
    child.parent_id = Some("agent".into());
    child.kind = ItemKind::Plan {
        steps: vec![PlanStep {
            text: "child task".into(),
            status: StepStatus::Pending,
        }]
        .into(),
        proposal: None,
        approval: None,
    };
    store.upsert_item(child).await.unwrap();
    let mut edit = message(&thread, "edit", "");
    edit.kind = ItemKind::Tool {
        tool: ToolKind::Edit {
            changes: vec![FileChange {
                path: "file".into(),
                op: FileOp::Modify,
                diff: Some(
                    "--- a/file\n+++ b/file\n@@ -1 +1 @@\n---old content\n+++new content\n".into(),
                ),
            }]
            .into(),
        },
        title: None,
        output: None,
        exit_code: None,
        approval: None,
    };
    store.upsert_item(edit).await.unwrap();
    for i in 0..20 {
        store
            .upsert_item(message(&thread, &format!("new-{i}"), "new text"))
            .await
            .unwrap();
    }
    let tail = store
        .items_page(
            &thread,
            ItemsQuery {
                before: None,
                after: None,
                limit: Some(2),
            },
        )
        .await
        .unwrap();
    assert!(
        !tail
            .items
            .iter()
            .any(|item| item.id.as_str() == "background-shell")
    );
    let summary = store.inspector(&thread).await.unwrap();
    let terminals: Vec<_> = summary
        .terminals
        .iter()
        .map(|terminal| (terminal.command.clone(), terminal.background))
        .collect();
    assert_eq!(
        terminals,
        [("cargo test".into(), false), ("long job".into(), true)]
    );
    assert_eq!(summary.workflows[0].name.as_deref(), Some("review-changes"));
    assert_eq!(
        summary.workflows[0].progress,
        Some(progress),
        "the inspector shows the workflow's phases and agents as Forge stored them"
    );
    assert_eq!(summary.plan.inline().unwrap()[0].text, "root task".into());
    assert_eq!(
        summary.edits.unwrap(),
        artisan_api::EditTotals {
            added: 1,
            removed: 1
        }
    );
    assert_eq!(
        store.inspector(&thread).await.unwrap().revision,
        summary.revision
    );
}

#[tokio::test]
async fn failed_work_stays_visible_until_a_retry_answers_it() {
    let dir = tempfile::tempdir().unwrap();
    let (store, thread) = test_store(dir.path()).await;
    let failed = store
        .upsert_run(run(&thread, RunStatus::Failed))
        .await
        .unwrap();
    let mut step = reply(&thread, "step", Some(&failed.id), "progress", Status::Done);
    step.kind = ItemKind::AssistantMessage {
        text: "progress".into(),
        phase: Phase::Commentary,
    };
    store.upsert_item(step).await.unwrap();
    store
        .upsert_item(reply(
            &thread,
            "final",
            Some(&failed.id),
            "partial",
            Status::Done,
        ))
        .await
        .unwrap();
    let query = ItemsQuery {
        before: None,
        after: None,
        limit: Some(10),
    };
    for answered in [false, true] {
        if answered {
            let mut retry = run(&thread, RunStatus::Done);
            retry.continuation = Some(artisan_api::Continuation::Restart);
            store.upsert_run(retry).await.unwrap();
        }
        let page = store.transcript_rows(&thread, query.clone()).await.unwrap();
        assert_eq!(page.items.len(), if answered { 1 } else { 2 });
        assert_eq!(page.work.len(), usize::from(answered));
        assert!(page.runs.contains(&failed));
        for view in [artisan_api::RowsView::Items, artisan_api::RowsView::Chains] {
            let rows = store
                .transcript_row_page(&thread, query.clone(), view)
                .await
                .unwrap();
            assert_eq!(rows.runs, page.runs);
            assert_eq!(rows.rows.len(), 2);
            assert_eq!(
                matches!(rows.rows[0], artisan_api::PageRow::Work(_)),
                answered
            );
        }
    }
}

#[tokio::test]
async fn transcript_pages_return_only_the_latest_and_the_runs_referenced_on_the_page() {
    let dir = tempfile::tempdir().unwrap();
    let (store, thread) = test_store(dir.path()).await;
    let other = add_thread(&store).await;
    let mut expected = Vec::new();
    for n in 0..12 {
        let owner = if n == 3 { &other } else { &thread };
        let saved = store.upsert_run(run(owner, RunStatus::Done)).await.unwrap();
        store
            .upsert_item(reply(
                &thread,
                &format!("answer-{n}"),
                Some(&saved.id),
                "done",
                Status::Done,
            ))
            .await
            .unwrap();
        if n > 0 {
            expected.push(saved);
        }
    }
    store
        .upsert_item(reply(
            &thread,
            "again",
            Some(&expected[0].id),
            "more",
            Status::Done,
        ))
        .await
        .unwrap();
    store
        .upsert_item(reply(
            &thread,
            "absent",
            Some(&RunId::new()),
            "untracked",
            Status::Done,
        ))
        .await
        .unwrap();
    expected.push(
        store
            .upsert_run(run(&thread, RunStatus::Running))
            .await
            .unwrap(),
    );
    expected.sort_unstable_by(|a, b| a.id.cmp(&b.id));
    let query = ItemsQuery {
        before: None,
        after: None,
        limit: Some(13),
    };
    let page = store.transcript_rows(&thread, query.clone()).await.unwrap();
    assert!(page.more);
    assert_eq!(page.runs, expected);
    for view in [artisan_api::RowsView::Items, artisan_api::RowsView::Chains] {
        let page = store
            .transcript_row_page(&thread, query.clone(), view)
            .await
            .unwrap();
        assert!(page.more);
        assert_eq!(page.runs, expected);
    }
}

#[tokio::test]
async fn transcript_pages_do_not_spend_the_root_window_on_agent_output() {
    let dir = tempfile::tempdir().expect("create the test's temporary directory");
    let (store, thread) = test_store(dir.path()).await;
    store
        .upsert_item(message(&thread, "root-first", "root"))
        .await
        .unwrap();
    let agent: ItemId = "owner-agent".into();
    for n in 0..125 {
        let mut item = reply(&thread, &format!("child-{n}"), None, "agent", Status::Done);
        item.parent_id = Some(agent.clone());
        store.upsert_item(item).await.unwrap();
    }
    let query = ItemsQuery {
        before: None,
        after: None,
        limit: Some(10),
    };
    let root = store
        .transcript_page(&thread, None, query.clone())
        .await
        .unwrap();
    assert_eq!(root.items.len(), 1);
    assert_eq!(root.items[0].id.as_str(), "root-first");
    assert!(!root.more);
    let tail = store
        .transcript_page(&thread, Some(&agent), query)
        .await
        .unwrap();
    assert_eq!(tail.items.len(), 10);
    assert!(tail.more);
    assert!(
        tail.items
            .iter()
            .all(|item| item.parent_id.as_ref() == Some(&agent))
    );
    let older = store
        .transcript_page(
            &thread,
            Some(&agent),
            ItemsQuery {
                before: Some(tail.items[0].position),
                after: None,
                limit: Some(10),
            },
        )
        .await
        .unwrap();
    assert!(older.items.last().unwrap().position < tail.items[0].position);
}

#[tokio::test]
async fn large_sources_do_not_spend_item_page_budget_and_keep_both_cursor_orders() {
    let dir = tempfile::tempdir().expect("create the test's temporary directory");
    let (store, thread) = test_store(dir.path()).await;
    let text = "x".repeat(3 * 1024 * 1024);
    let mut positions = Vec::new();
    for n in 0..4 {
        positions.push(
            store
                .upsert_item(reply(
                    &thread,
                    &format!("large-{n}"),
                    None,
                    &text,
                    Status::Done,
                ))
                .await
                .unwrap()
                .position,
        );
    }
    let tail = store
        .transcript_page(
            &thread,
            None,
            ItemsQuery {
                before: None,
                after: None,
                limit: Some(100),
            },
        )
        .await
        .unwrap();
    assert_eq!(
        tail.items
            .iter()
            .map(|item| item.position)
            .collect::<Vec<_>>(),
        positions
    );
    assert!(!tail.more);
    assert!(tail.items.iter().all(|item| matches!(
        &item.kind,
        ItemKind::AssistantMessage {
            text: artisan_api::TextContent::Stored(_),
            ..
        }
    )));
    assert!(serde_json::to_vec(&tail).unwrap().len() < 4096);
    let forward = store
        .transcript_page(
            &thread,
            None,
            ItemsQuery {
                before: None,
                after: Some(0),
                limit: Some(100),
            },
        )
        .await
        .unwrap();
    assert_eq!(
        forward
            .items
            .iter()
            .map(|item| item.position)
            .collect::<Vec<_>>(),
        positions
    );
    assert!(!forward.more);
}

#[tokio::test]
async fn accepted_long_answers_can_be_saved_and_replayed_at_the_text_limit() {
    let dir = tempfile::tempdir().expect("create the test's temporary directory");
    let (store, thread) = test_store(dir.path()).await;
    let mut ask = message(&thread, "long", "");
    ask.status = Status::AwaitingUser;
    ask.kind = ItemKind::Question {
        blocking: false,
        questions: vec![Question {
            id: "explain".into(),
            header: None,
            text: "Explain".into(),
            multi_select: false,
            options: Vec::new().into(),
        }]
        .into(),
        answers: None,
        answer_text: None,
    };
    let id = ask.id.clone();
    store.upsert_item(ask).await.unwrap();
    let text = "é".repeat(artisan_api::INLINE_TEXT_BYTES / 2);
    let answers = |text| vec![Some(artisan_api::QuestionAnswer::Text { text })];
    store
        .validate_question_answers(&id, answers(format!("{text}x")))
        .await
        .expect_err("one byte over the answer limit");
    let accepted = store
        .validate_question_answers(&id, answers(text.clone()))
        .await
        .unwrap();
    let input = store
        .answer_question(id.clone(), accepted.clone())
        .await
        .unwrap();
    let replay = store.answer_question(id.clone(), accepted).await.unwrap();
    assert_eq!(replay.id, input.id);
    let saved = store
        .item(&id)
        .await
        .unwrap()
        .expect("the answered question");
    let ItemKind::Question {
        answer_text: Some(display),
        ..
    } = saved.kind
    else {
        panic!("expected saved text")
    };
    assert_eq!(store.resolve_text(&display).await.unwrap(), text);
}

#[tokio::test]
async fn thread_controls_survive_window_eviction_and_goal_completion() {
    let dir = tempfile::tempdir().expect("create the test's temporary directory");
    let (store, thread) = test_store(dir.path()).await;
    let mut goal = message(&thread, "goal", "");
    goal.kind = ItemKind::Notice {
        kind: artisan_api::NoticeKind::Goal {
            state: "active".into(),
        },
        text: "finish the reform".into(),
    };
    store.upsert_item(goal.clone()).await.unwrap();
    let mut ask = message(&thread, "ask", "");
    ask.status = Status::AwaitingUser;
    ask.kind = ItemKind::Question {
        answer_text: None,
        blocking: true,
        questions: vec![Question {
            id: "q".into(),
            header: None,
            text: "Choose?".into(),
            multi_select: false,
            options: vec![].into(),
        }]
        .into(),
        answers: None,
    };
    store.upsert_item(ask.clone()).await.unwrap();
    let mut answered = ask.clone();
    answered.id = "answered".into();
    let ItemKind::Question { answers, .. } = &mut answered.kind else {
        panic!("expected a question")
    };
    *answers = Some(vec![None].into());
    store.upsert_item(answered).await.unwrap();
    ask.id = "second".into();
    store.upsert_item(ask).await.unwrap();
    for n in 0..101 {
        store
            .upsert_item(message(&thread, &format!("later-{n}"), "later"))
            .await
            .unwrap();
    }
    let summary = store.inspector(&thread).await.unwrap();
    assert_eq!(summary.goal.unwrap().objective, "finish the reform".into());
    assert_eq!(
        summary
            .questions
            .iter()
            .map(|question| question.id.as_str())
            .collect::<Vec<_>>(),
        ["ask", "second"]
    );
    goal.id = "completed-goal".into();
    goal.kind = ItemKind::Notice {
        kind: artisan_api::NoticeKind::Goal {
            state: "complete".into(),
        },
        text: "finish the reform".into(),
    };
    store.upsert_item(goal).await.unwrap();
    assert!(store.inspector(&thread).await.unwrap().goal.is_none());
}

#[tokio::test]
async fn answering_keeps_choice_order_and_distinct_skip_text_for_the_user_and_agent() {
    use artisan_api::{QuestionAnswer, QuestionOption};
    let dir = tempfile::tempdir().expect("create the test's temporary directory");
    let (store, thread) = test_store(dir.path()).await;
    let mut ask = message(&thread, "choices", "");
    ask.status = Status::AwaitingUser;
    let options = (0..100)
        .map(|i| QuestionOption {
            id: format!("option-{i}"),
            label: "Same".into(),
            description: None,
        })
        .collect::<Vec<_>>();
    let question = |id: &str, text: &str, options: Vec<QuestionOption>| Question {
        id: id.into(),
        header: None,
        text: text.into(),
        multi_select: true,
        options: options.into(),
    };
    ask.kind = ItemKind::Question {
        blocking: false,
        questions: vec![
            question("first", "Pick", options),
            question("second", "Explain", Vec::new()),
        ]
        .into(),
        answers: None,
        answer_text: None,
    };
    let id = ask.id.clone();
    store.upsert_item(ask).await.unwrap();
    let answers = vec![
        Some(QuestionAnswer::Choices {
            ids: vec!["option-99".into(), "option-0".into()].into(),
        }),
        None,
    ];
    let input = store
        .answer_question(id.clone(), answers.clone())
        .await
        .unwrap();
    let replay = store.answer_question(id.clone(), answers).await.unwrap();
    assert_eq!(input.id, replay.id);
    let ItemKind::UserMessage { text, .. } = input.kind else {
        panic!("expected the answer input")
    };
    let labels = "Same (option 100 of 100), Same (option 1 of 100)";
    assert_eq!(text.inline(),Some(format!("Answers to the agent's questions:\nPick\nAnswer: {labels}\n\nExplain\nAnswer: Skipped\n\n").as_str()));
    let saved = store.item(&id).await.unwrap().expect("saved question");
    let ItemKind::Question {
        answer_text: Some(display),
        ..
    } = saved.kind
    else {
        panic!("expected saved answer text")
    };
    assert_eq!(
        display.inline(),
        Some(format!("Question 1: {labels}\n\nQuestion 2: You skipped this question.").as_str())
    );
}

#[tokio::test]
async fn a_goal_set_again_after_a_clear_shows_the_goal() {
    let dir = tempfile::tempdir().expect("create the test's temporary directory");
    let (store, thread) = test_store(dir.path()).await;
    assert!(
        store
            .thread_with_goal(&ThreadId::new())
            .await
            .unwrap()
            .is_none()
    );
    let (empty, objective) = store
        .thread_with_goal(&thread)
        .await
        .unwrap()
        .expect("new thread");
    assert_eq!(empty.id, thread);
    assert!(objective.is_none());
    let goal = |id: &str, state: &str| {
        let mut item = message(&thread, id, "");
        item.kind = ItemKind::Notice {
            kind: artisan_api::NoticeKind::Goal {
                state: state.into(),
            },
            text: "ship the shooter".into(),
        };
        item
    };
    store
        .upsert_item(goal("run-goal", "blocked"))
        .await
        .unwrap();
    store.upsert_item(goal("cleared", "cleared")).await.unwrap();
    assert!(store.inspector(&thread).await.unwrap().goal.is_none());
    let (_, cleared) = store
        .thread_with_goal(&thread)
        .await
        .unwrap()
        .expect("cleared thread");
    assert!(cleared.is_none());
    store.upsert_item(goal("run-goal", "active")).await.unwrap();
    let shown = store.inspector(&thread).await.unwrap().goal.expect("goal");
    assert_eq!(shown.state, artisan_api::ThreadGoalState::Active);
    let (reopened, current) = store
        .thread_with_goal(&thread)
        .await
        .unwrap()
        .expect("reopened thread");
    assert_eq!(reopened.id, thread);
    assert_eq!(current, Some(shown));
}

#[tokio::test]
async fn settling_an_edit_changes_totals_starting_at_its_own_event() {
    use artisan_api::{EditTotals, FileChange, FileOp, RunOutcome, ThreadEdits};
    let dir = tempfile::tempdir().unwrap();
    let (store, thread) = test_store(dir.path()).await;
    let mut live = live_run_with_session(&store, &thread).await;
    let mut open = Vec::new();
    for id in ["before", "edit", "after"] {
        let mut item = reply(&thread, id, Some(&live.id), id, Status::Running);
        if id == "edit" {
            item.kind = ItemKind::Tool {
                tool: ToolKind::Edit {
                    changes: (0..129)
                        .map(|index| FileChange {
                            path: format!("file-{index}"),
                            op: FileOp::Modify,
                            diff: Some("@@ -0,0 +1 @@\n+added\n".into()),
                        })
                        .collect::<Vec<_>>()
                        .into(),
                },
                title: None,
                output: None,
                exit_code: None,
                approval: None,
            };
        }
        open.push(store.upsert_item(item).await.unwrap().id);
    }
    let events = store.subscribe();
    live.finish(RunOutcome::Done, None, now()).unwrap();
    store
        .settle_run(forge_store::Settlement {
            run: live,
            open,
            attempted: Vec::new(),
            park: None,
            note: None,
            background_work: false,
        })
        .await
        .unwrap();
    let edited = ThreadEdits::Edited(EditTotals {
        added: 129,
        removed: 0,
    });
    for expected in [ThreadEdits::Unedited, edited.clone(), edited] {
        assert_eq!(events.try_recv().unwrap().edits, Some(expected));
    }
}

#[tokio::test]
async fn edit_totals_replace_instead_of_double_counting_item_updates() {
    let dir = tempfile::tempdir().expect("create the test's temporary directory");
    let (store, thread) = test_store(dir.path()).await;
    let mut edit = message(&thread, "counted-edit", "");
    let kind = |diff: &str| ItemKind::Tool {
        tool: ToolKind::Edit {
            changes: vec![artisan_api::FileChange {
                path: "file".into(),
                op: artisan_api::FileOp::Modify,
                diff: Some(diff.into()),
            }]
            .into(),
        },
        title: None,
        output: None,
        exit_code: None,
        approval: None,
    };
    edit.kind = kind("--- a/file\n+++ b/file\n@@ -1 +1 @@\n-old\n+new\n");
    store.upsert_item(edit.clone()).await.unwrap();
    assert_eq!(
        store.inspector(&thread).await.unwrap().edits.unwrap(),
        artisan_api::EditTotals {
            added: 1,
            removed: 1
        }
    );
    edit.kind = kind("--- a/file\n+++ b/file\n@@ -1 +2 @@\n-old\n+first\n+second\n");
    store.upsert_item(edit.clone()).await.unwrap();
    let once = store.inspector(&thread).await.unwrap();
    assert_eq!(
        once.edits.unwrap(),
        artisan_api::EditTotals {
            added: 2,
            removed: 1
        }
    );
    store.upsert_item(edit).await.unwrap();
    assert_eq!(
        store.inspector(&thread).await.unwrap().revision,
        once.revision
    );
}

#[tokio::test]
async fn agents_get_unique_stable_names_across_harnesses_and_tool_promotions() {
    let dir = tempfile::tempdir().expect("create the test's temporary directory");
    let (store, thread) = test_store(dir.path()).await;
    let mut labels = std::collections::HashSet::new();
    for engine in EngineId::ALL {
        for promoted in [false, true] {
            let id = format!("{engine}-{promoted}");
            let mut agent = message(&thread, &id, "");
            agent.status = Status::Running;
            let initial = if promoted {
                agent.kind = ItemKind::Tool {
                    tool: ToolKind::Other {
                        name: "spawn_agent".into(),
                        input: None,
                    },
                    title: None,
                    output: None,
                    exit_code: None,
                    approval: None,
                };
                Some(store.upsert_item(agent.clone()).await.unwrap())
            } else {
                None
            };
            agent.kind = ItemKind::Agent {
                engine: Some(engine),
                thread: None,
                name: Some(engine.display_name().into()),
                description: "Review the diff".into(),
                prompt: None,
                agent_id: None,
                context_used: None,
                model: None,
                background: false,
                result: None,
                label: None,
                machine: None,
            };
            let named = store.upsert_item(agent.clone()).await.unwrap();
            let ItemKind::Agent {
                label: Some(label), ..
            } = &named.kind
            else {
                panic!("{engine} agent was not assigned a name (promoted: {promoted})");
            };
            assert!(artisan_api::AGENT_NAMES.contains(&label.as_str()));
            assert!(labels.insert(label.clone()), "agent name reused: {label}");
            if let Some(initial) = initial {
                assert_eq!(named.position, initial.position);
                assert_eq!(named.created_at, initial.created_at);
            }
            assert_eq!(
                store
                    .upsert_item(agent.clone())
                    .await
                    .unwrap()
                    .agent_label(),
                Some(label.clone())
            );
            if let ItemKind::Agent { label, .. } = &mut agent.kind {
                *label = Some("  ".into());
            }
            store.upsert_item(agent).await.unwrap();
            let saved = store.item(&named.id).await.unwrap().unwrap();
            assert_eq!(saved.agent_label(), Some(label.clone()));
        }
    }
}

#[tokio::test]
async fn canonical_agent_message_appears_in_both_pages_without_another_row() {
    let dir = tempfile::tempdir().expect("create the test's temporary directory");
    let (store, thread) = test_store(dir.path()).await;
    let mut agent = message(&thread, "agent-owner", "");
    agent.kind = ItemKind::Agent {
        engine: None,
        thread: None,
        name: None,
        description: "task".into(),
        prompt: None,
        agent_id: Some("opaque-address".into()),
        context_used: None,
        model: None,
        background: true,
        result: None,
        label: None,
        machine: None,
    };
    let owner = store.upsert_item(agent).await.unwrap();
    let mut sent = message(&thread, "sent-message", "");
    sent.kind = ItemKind::Tool {
        tool: ToolKind::AgentMessage {
            recipient: "opaque-address".into(),
            target: Some(owner.id.clone()),
            summary: None,
            text: "hello".into(),
            direction: MessageDirection::Sent,
        },
        title: None,
        output: None,
        exit_code: None,
        approval: None,
    };
    let sent = store.upsert_item(sent).await.unwrap();
    let query = ItemsQuery {
        before: None,
        after: None,
        limit: Some(100),
    };
    let root = store
        .transcript_page(&thread, None, query.clone())
        .await
        .unwrap();
    let recipient = store
        .transcript_page(&thread, Some(&owner.id), query.clone())
        .await
        .unwrap();
    assert_eq!(recipient.items, vec![sent.clone()]);
    assert!(root.items.contains(&sent));
    assert_eq!(
        store.items_page(&thread, query).await.unwrap().items.len(),
        2
    );
}

#[tokio::test]
async fn inline_metadata_pages_enforce_byte_budget_without_cursor_gaps() {
    let dir = tempfile::tempdir().expect("create the test's temporary directory");
    let (store, thread) = test_store(dir.path()).await;
    let text = "x".repeat(artisan_api::INLINE_TEXT_BYTES);
    let label = "n".repeat(4096);
    let mut positions = Vec::new();
    for index in 0..200 {
        let mut item = message(&thread, &format!("metadata-{index}"), "");
        item.kind = ItemKind::Agent {
            engine: None,
            thread: None,
            name: Some(label.clone()),
            description: text.clone().into(),
            prompt: Some(text.clone().into()),
            result: Some(text.clone().into()),
            agent_id: None,
            context_used: None,
            model: Some(label.clone()),
            background: false,
            label: Some(label.clone()),
            machine: None,
        };
        positions.push(store.upsert_item(item).await.unwrap().position);
    }
    let first = store
        .transcript_page(
            &thread,
            None,
            ItemsQuery {
                before: None,
                after: None,
                limit: Some(200),
            },
        )
        .await
        .unwrap();
    assert!(
        first.more,
        "200 admitted inline Items must exceed one 8 MiB metadata page"
    );
    assert!(first.items.len() < 200);
    assert!(first.items.iter().all(|item| matches!(
        &item.kind,
        ItemKind::Agent {
            description: artisan_api::TextContent::Inline(_),
            ..
        }
    )));
    for backward in [false, true] {
        let mut cursor = None;
        let mut observed = Vec::new();
        loop {
            let page = store
                .transcript_page(
                    &thread,
                    None,
                    ItemsQuery {
                        before: if backward { cursor } else { None },
                        after: if backward {
                            None
                        } else {
                            Some(cursor.unwrap_or(0))
                        },
                        limit: Some(200),
                    },
                )
                .await
                .unwrap();
            assert!(
                page.items
                    .iter()
                    .map(|item| serde_json::to_vec(item).unwrap().len())
                    .sum::<usize>()
                    <= 8 * 1024 * 1024
            );
            assert!(
                page.items
                    .windows(2)
                    .all(|pair| pair[0].position < pair[1].position)
            );
            cursor = if backward {
                page.items.first()
            } else {
                page.items.last()
            }
            .map(|item| item.position);
            if backward {
                observed.splice(0..0, page.items.iter().map(|item| item.position));
            } else {
                observed.extend(page.items.iter().map(|item| item.position));
            }
            if !page.more {
                break;
            }
            assert!(cursor.is_some(), "bounded page must advance its cursor");
        }
        assert_eq!(
            observed, positions,
            "both cursor directions must preserve every Item exactly once"
        );
    }
}

#[tokio::test]
async fn a_settled_agent_leaves_the_inspector_at_once() {
    let dir = tempfile::tempdir().expect("create the test's temporary directory");
    let (store, thread) = test_store(dir.path()).await;
    let turn = store
        .upsert_run(run(&thread, RunStatus::Running))
        .await
        .unwrap();
    let agent = |id: &str, status| {
        let mut item = message(&thread, id, "");
        item.run_id = Some(turn.id.clone());
        item.status = status;
        item.kind = ItemKind::Agent {
            engine: None,
            thread: None,
            name: None,
            description: format!("task {id}").into(),
            prompt: None,
            agent_id: None,
            context_used: None,
            model: None,
            background: true,
            result: None,
            label: Some(id.into()),
            machine: None,
        };
        item
    };
    for id in ["working", "finishing", "stopping"] {
        store.upsert_item(agent(id, Status::Running)).await.unwrap();
    }
    let listed = |summary: artisan_api::InspectorSummary| -> Vec<String> {
        summary
            .agents
            .into_iter()
            .map(|agent| agent.label)
            .collect()
    };
    assert_eq!(
        listed(store.inspector(&thread).await.unwrap()),
        ["stopping", "finishing", "working"]
    );
    store
        .upsert_item(agent("finishing", Status::Done))
        .await
        .unwrap();
    store
        .upsert_item(agent("stopping", Status::Cancelled))
        .await
        .unwrap();
    assert_eq!(listed(store.inspector(&thread).await.unwrap()), ["working"]);
}

#[tokio::test]
async fn an_engine_subagent_shows_the_threads_settings_with_its_own_model() {
    let dir = tempfile::tempdir().expect("create the test's temporary directory");
    let (store, thread) = test_store(dir.path()).await;
    let mut item = message(&thread, "helper", "");
    item.status = Status::Running;
    item.kind = ItemKind::Agent {
        engine: None,
        thread: None,
        name: None,
        description: "Fix the laggy bottom bar".into(),
        prompt: None,
        agent_id: None,
        context_used: None,
        model: Some("claude-haiku-5-5".into()),
        background: true,
        result: None,
        label: Some("Solveig".into()),
        machine: None,
    };
    store.upsert_item(item).await.unwrap();
    let summary = store.inspector(&thread).await.unwrap();
    let config = summary.agents[0].config.clone().expect("agent settings");
    assert_eq!(config.engine, EngineId::Claude);
    assert_eq!(config.model.as_deref(), Some("claude-haiku-5-5"));
    assert_eq!(config.permissions, Permissions::Auto);
}

#[tokio::test]
async fn an_agent_on_another_machine_names_it_and_borrows_no_settings_from_this_thread() {
    let dir = tempfile::tempdir().expect("create the test's temporary directory");
    let (store, thread) = test_store(dir.path()).await;
    let machine = artisan_api::SenderMachine {
        id: "mch_studio".into(),
        label: "Studio".into(),
    };
    let mut item = message(&thread, "remote", "");
    item.status = Status::Running;
    item.kind = ItemKind::Agent {
        engine: Some(EngineId::Codex),
        thread: Some(ThreadId::from("thread-on-studio")),
        name: None,
        description: "Port the parser".into(),
        prompt: None,
        agent_id: None,
        context_used: None,
        model: Some("remote-model".into()),
        background: true,
        result: None,
        label: Some("Solveig".into()),
        machine: Some(machine.clone()),
    };
    store.upsert_item(item).await.unwrap();
    let summary = store.inspector(&thread).await.unwrap();
    let agent = &summary.agents[0];
    assert_eq!(agent.machine.as_ref(), Some(&machine));
    assert_eq!(agent.thread, Some(ThreadId::from("thread-on-studio")));
    assert_eq!(agent.engine, Some(EngineId::Codex));
    assert_eq!(agent.config, None);
}

#[tokio::test]
async fn a_newer_thread_page_slides_back_up_from_its_cursor() {
    let dir = tempfile::tempdir().expect("create the test's temporary directory");
    let store = Store::open(dir.path()).unwrap();
    for _ in 0..5 {
        add_thread(&store).await;
    }
    let all = store
        .threads_page(artisan_api::ThreadsQuery::default())
        .await
        .unwrap()
        .threads;
    assert_eq!(all.len(), 5);
    let ids = |page: &artisan_api::ThreadsPage| -> Vec<ThreadId> {
        page.threads
            .iter()
            .map(|thread| thread.id.clone())
            .collect()
    };
    let after = |thread: &artisan_api::Thread, limit| artisan_api::ThreadsQuery {
        window: artisan_api::ThreadWindow::After(artisan_api::ThreadCursor {
            activity_seq: thread.activity_seq,
            id: thread.id.clone(),
        }),
        limit: Some(limit),
        ..Default::default()
    };
    let page = store.threads_page(after(&all[3], 2)).await.unwrap();
    assert_eq!(ids(&page), [all[1].id.clone(), all[2].id.clone()]);
    assert!(page.newer);
    assert!(page.next.is_none());
    let page = store.threads_page(after(&all[1], 2)).await.unwrap();
    assert_eq!(ids(&page), [all[0].id.clone()]);
    assert!(!page.newer);
}

#[expect(
    clippy::unwrap_used,
    reason = "test helper; a failure fails the calling test"
)]
async fn live_run_with_session(store: &Store, thread: &ThreadId) -> Run {
    let mut live = run(thread, RunStatus::Running);
    live.session_id = Some("session".into());
    store.upsert_run(live).await.unwrap()
}

#[tokio::test]
async fn a_final_usage_correction_does_not_announce_the_end_of_a_turn_twice() {
    let dir = tempfile::tempdir().unwrap();
    let (store, thread) = test_store(dir.path()).await;
    let mut events = store.subscribe_attention();
    let mut run = live_run_with_session(&store, &thread).await;
    run.finish(artisan_api::RunOutcome::Done, None, now())
        .unwrap();
    for output in [1, 2] {
        run.usage.output = output;
        store
            .settle_run(forge_store::Settlement {
                run: run.clone(),
                open: Vec::new(),
                attempted: Vec::new(),
                park: None,
                note: None,
                background_work: false,
            })
            .await
            .unwrap();
    }
    assert_eq!(store.run(&run.id).await.unwrap().unwrap().usage.output, 2);
    assert_eq!(
        events.try_recv().unwrap(),
        forge_store::Attention::Stopped {
            thread,
            run: run.id
        }
    );
    assert_eq!(
        events.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    );
}

#[tokio::test]
async fn a_turn_a_restart_cut_short_carries_on_by_itself() {
    let dir = tempfile::tempdir().expect("create the test's temporary directory");
    let (thread, without_session, waiting) = {
        let (store, thread) = test_store(dir.path()).await;
        live_run_with_session(&store, &thread).await;
        let without_session = add_thread(&store).await;
        store
            .upsert_run(run(&without_session, RunStatus::Running))
            .await
            .unwrap();
        let waiting = add_thread(&store).await;
        live_run_with_session(&store, &waiting).await;
        let mut input = message(&waiting, "pending", "not delivered");
        input.status = Status::Running;
        store.insert_user_message(input).await.unwrap();
        (thread, without_session, waiting)
    };
    let store = Store::open(dir.path()).unwrap();
    assert!(store.continue_pending(&thread).await.unwrap());
    assert!(!store.continue_pending(&without_session).await.unwrap());
    assert!(!store.continue_pending(&waiting).await.unwrap());
    let next = store.pending_threads(8, Vec::new()).await.unwrap();
    assert!(next.contains(&thread));
    assert!(next.contains(&waiting));
    assert_eq!(
        store.take_continue(thread.clone()).await.unwrap(),
        Some(artisan_api::Continuation::Restart)
    );
    assert!(!store.continue_pending(&thread).await.unwrap());
}

#[tokio::test]
async fn a_turn_that_keeps_taking_forge_down_stops_carrying_on() {
    let dir = tempfile::tempdir().expect("create the test's temporary directory");
    let thread = {
        let (store, thread) = test_store(dir.path()).await;
        for _ in 0..forge_store::MAX_RESTART_CONTINUATIONS - 1 {
            let mut continued = run(&thread, RunStatus::Interrupted);
            continued.continuation = Some(artisan_api::Continuation::Restart);
            store.upsert_run(continued).await.unwrap();
        }
        let mut live = live_run_with_session(&store, &thread).await;
        live.continuation = Some(artisan_api::Continuation::Restart);
        store.upsert_run(live).await.unwrap();
        thread
    };
    let store = Store::open(dir.path()).unwrap();
    assert!(!store.continue_pending(&thread).await.unwrap());
}

#[tokio::test]
async fn turning_continue_after_restart_off_leaves_interrupted_turns_alone() {
    let dir = tempfile::tempdir().expect("create the test's temporary directory");
    let thread = {
        let (store, thread) = test_store(dir.path()).await;
        store
            .set_setting(
                forge_store::CONTINUE_AFTER_RESTART_KEY.into(),
                serde_json::Value::Bool(false),
            )
            .await
            .unwrap();
        live_run_with_session(&store, &thread).await;
        thread
    };
    let store = Store::open(dir.path()).unwrap();
    assert_eq!(
        store.latest_run(&thread).await.unwrap().unwrap().status(),
        RunStatus::Interrupted
    );
    assert!(!store.continue_pending(&thread).await.unwrap());
}

async fn park_usage_limit(store: &Store, thread: &ThreadId) -> (RunId, artisan_api::Timestamp) {
    let mut failed = live_run_with_session(store, thread).await;
    failed
        .finish(artisan_api::RunOutcome::Failed, None, now())
        .expect("finish the limited run");
    let run = failed.id.clone();
    let due = now() + 60_000;
    let (_, parked) = store
        .settle_run(forge_store::Settlement {
            run: failed,
            open: Vec::new(),
            attempted: Vec::new(),
            park: Some(forge_store::Park {
                continuation: artisan_api::Continuation::UsageLimit,
                due_at: due,
            }),
            note: None,
            background_work: false,
        })
        .await
        .expect("schedule the retry");
    assert!(parked, "the usage limit should schedule a retry");
    (run, due)
}

#[tokio::test]
async fn settling_or_archiving_revokes_an_already_observed_restart_and_late_wakes() {
    for archive in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let (store, thread) = test_store(dir.path()).await;
        let (_, due) = park_usage_limit(&store, &thread).await;
        let mut retry = run(&thread, RunStatus::Running);
        retry.continuation = store.continue_request(&thread).await.unwrap();
        assert_eq!(
            retry.continuation,
            Some(artisan_api::Continuation::UsageLimit)
        );
        let activity = store.thread(&thread).await.unwrap().unwrap().activity_seq;
        let stale = store
            .settle_thread(&thread, activity - 1)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(stale.parked_until, Some(due));
        let saved = if archive {
            store
                .update_thread(
                    &thread,
                    artisan_api::UpdateThread {
                        archived: Some(true),
                        ..Default::default()
                    },
                )
                .await
                .unwrap()
                .unwrap()
        } else {
            store
                .settle_thread(&thread, activity)
                .await
                .unwrap()
                .unwrap()
        };
        assert_eq!(saved.parked_until, None);
        assert_eq!(store.next_parked().await.unwrap(), None);
        store.request_wake(thread.clone()).await.unwrap();
        let report = forge_store::AgentReport {
            thread: thread.clone(),
            message: artisan_api::SendMessage {
                id: ItemId::new(),
                text: "late background result".into(),
                images: Vec::new(),
                config: None,
                draft: None,
                steer: artisan_api::Steer::Queue,
            },
            acceptance: Acceptance::default(),
        };
        assert!(store.settle_agent(None, report).await.unwrap().is_none());
        assert!(
            store
                .pending_inputs(&thread)
                .await
                .unwrap()
                .items
                .is_empty()
        );
        assert!(!store.continue_pending(&thread).await.unwrap());
        assert!(store.claim_run(retry, None).await.unwrap().is_none());
    }
}

#[tokio::test]
async fn settling_cancels_queued_inputs_and_immediate_retries_but_allows_fresh_work() {
    let dir = tempfile::tempdir().unwrap();
    let (store, thread) = test_store(dir.path()).await;
    let mut queued = message(&thread, "queued", "queue me");
    queued.status = Status::Running;
    let (item, _) = store.insert_user_message(queued).await.unwrap();
    let mut pending = run(&thread, RunStatus::Running);
    pending.input_cutoff = item.seq;
    store.request_continue(thread.clone()).await.unwrap();
    let saved = store
        .settle_thread(&thread, item.seq)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(saved.settled_seq, saved.activity_seq);
    assert!(!store.continue_pending(&thread).await.unwrap());
    assert!(
        store
            .pending_inputs(&thread)
            .await
            .unwrap()
            .items
            .is_empty()
    );
    assert_eq!(
        store
            .restore_undelivered_inputs(thread.clone())
            .await
            .unwrap(),
        0
    );
    assert!(
        store
            .claim_run(pending.clone(), None)
            .await
            .unwrap()
            .is_none()
    );
    let mut fresh = message(&thread, "fresh", "start again");
    fresh.status = Status::Running;
    let (item, _) = store.insert_user_message(fresh).await.unwrap();
    pending.input_cutoff = item.seq;
    let started = store.claim_run(pending, None).await.unwrap().unwrap();
    let live = store
        .settle_thread(&thread, started.seq)
        .await
        .unwrap()
        .unwrap();
    assert!(live.settled_seq < live.activity_seq);
    assert_eq!(store.pending_inputs(&thread).await.unwrap().items.len(), 1);
}

#[tokio::test]
async fn cancelling_a_scheduled_restart_only_removes_the_displayed_turn() {
    let dir = tempfile::tempdir().unwrap();
    let (store, thread) = test_store(dir.path()).await;
    let (run, due) = park_usage_limit(&store, &thread).await;
    assert!(
        !store
            .cancel_restart(thread.clone(), RunId::new(), due)
            .await
            .unwrap()
    );
    assert!(
        !store
            .cancel_restart(thread.clone(), run.clone(), due - 1)
            .await
            .unwrap()
    );
    assert_eq!(store.next_parked().await.unwrap(), Some(due));
    assert!(
        store
            .cancel_restart(thread.clone(), run.clone(), due)
            .await
            .unwrap()
    );
    assert_eq!(store.next_parked().await.unwrap(), None);
    assert_eq!(
        store.thread(&thread).await.unwrap().unwrap().parked_until,
        None
    );
    store.request_continue(thread.clone()).await.unwrap();
    assert!(
        !store
            .cancel_restart(thread.clone(), run, due)
            .await
            .unwrap()
    );
    assert!(store.continue_pending(&thread).await.unwrap());
}

#[tokio::test]
async fn turning_retries_off_publishes_the_setting_before_the_threads_it_unparks() {
    let dir = tempfile::tempdir().expect("create the test's temporary directory");
    let (store, thread) = test_store(dir.path()).await;
    let mut failed = live_run_with_session(&store, &thread).await;
    failed
        .finish(artisan_api::RunOutcome::Failed, None, now())
        .unwrap();
    let (_, parked) = store
        .settle_run(forge_store::Settlement {
            run: failed,
            open: Vec::new(),
            attempted: Vec::new(),
            park: Some(forge_store::Park {
                continuation: artisan_api::Continuation::Overloaded,
                due_at: now() + 60_000,
            }),
            note: None,
            background_work: true,
        })
        .await
        .unwrap();
    assert!(parked);
    let scheduled = store.thread(&thread).await.unwrap().unwrap();
    assert!(scheduled.background_work && scheduled.parked_until.is_some());
    let events = store.subscribe();

    store
        .set_setting(
            forge_store::RETRY_WHEN_OVERLOADED_KEY.into(),
            serde_json::Value::Bool(false),
        )
        .await
        .unwrap();

    let mut delivered = Vec::new();
    while let Ok(envelope) = events.try_recv() {
        delivered.push(envelope);
    }
    let mut cursor = 0;
    let accepted: Vec<&Event> = delivered
        .iter()
        .filter(|envelope| {
            let seq = envelope.seq.unwrap();
            let fresh = seq > cursor;
            cursor = cursor.max(seq);
            fresh
        })
        .map(|envelope| &envelope.event)
        .collect();
    assert!(
        accepted.iter().any(|event| matches!(
            event,
            Event::Setting { key, .. } if key == forge_store::RETRY_WHEN_OVERLOADED_KEY
        )),
        "a client following the cursor still sees retries turn off"
    );
    assert!(accepted.iter().any(|event| matches!(
        event,
        Event::Thread { thread: unparked } if unparked.id == thread && unparked.parked_until.is_none() && unparked.background_work
    )));
}

#[tokio::test]
async fn an_agent_forge_started_keeps_working_through_a_restart() {
    let dir = tempfile::tempdir().expect("create the test's temporary directory");
    let (parent, child) = {
        let (store, parent) = test_store(dir.path()).await;
        let child = add_thread(&store).await;
        let live = live_run_with_session(&store, &parent).await;
        let mut agent = reply(&parent, "agent", Some(&live.id), "", Status::Running);
        agent.kind = ItemKind::Agent {
            name: None,
            description: "Review the diff".into(),
            prompt: None,
            agent_id: None,
            context_used: None,
            model: None,
            background: true,
            result: None,
            label: None,
            engine: Some(EngineId::Codex),
            thread: Some(child.clone()),
            machine: None,
        };
        store.upsert_item(agent).await.unwrap();
        live_run_with_session(&store, &child).await;
        (parent, child)
    };
    let store = Store::open(dir.path()).unwrap();
    let agent = store.item(&ItemId::from("agent")).await.unwrap().unwrap();
    assert_eq!(agent.status, Status::Running);
    assert!(store.continue_pending(&parent).await.unwrap());
    assert!(store.continue_pending(&child).await.unwrap());
}

#[cfg(unix)]
#[expect(
    clippy::unwrap_used,
    reason = "test helper; a failure fails the calling test"
)]
fn modes(dir: &Path) -> Vec<(String, u32)> {
    use std::os::unix::fs::PermissionsExt as _;
    let mut modes: Vec<(String, u32)> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap())
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with("forge.sqlite3")
        })
        .map(|entry| {
            (
                entry.file_name().to_string_lossy().into_owned(),
                entry.metadata().unwrap().permissions().mode() & 0o777,
            )
        })
        .collect();
    modes.sort();
    modes
}

#[cfg(unix)]
#[tokio::test]
async fn a_new_database_is_readable_only_by_this_user() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = tempfile::tempdir().expect("create the test's temporary directory");
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
    let (store, _) = test_store(dir.path()).await;
    let files = modes(dir.path());
    drop(store);
    assert!(
        files.iter().any(|(name, _)| name == "forge.sqlite3-wal"),
        "the write-ahead log exists while the store is open: {files:?}"
    );
    assert!(
        files.iter().all(|(_, mode)| *mode == 0o600),
        "other local users can read Forge's credentials: {files:?}"
    );
    let folder = std::fs::metadata(dir.path()).unwrap().permissions().mode() & 0o777;
    assert_eq!(
        folder, 0o700,
        "other local users can enter Forge's data folder"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn opening_repairs_a_readable_database_and_its_backups() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = tempfile::tempdir().expect("create the test's temporary directory");
    let (store, _) = test_store(dir.path()).await;
    drop(store);
    let backup = dir.path().join("forge.sqlite3.schema-1");
    std::fs::write(&backup, b"backup").unwrap();
    for (name, _) in modes(dir.path()) {
        std::fs::set_permissions(
            dir.path().join(name),
            std::fs::Permissions::from_mode(0o644),
        )
        .unwrap();
    }
    let store = Store::open(dir.path()).unwrap();
    let files = modes(dir.path());
    drop(store);
    assert!(
        files.iter().all(|(_, mode)| *mode == 0o600),
        "an existing database stays readable by other local users: {files:?}"
    );
}

#[path = "store/native-agents.rs"]
mod native_agents;

fn take_alone(database: &Path) -> rusqlite::Result<()> {
    let conn = rusqlite::Connection::open(database)?;
    conn.busy_timeout(Duration::ZERO)?;
    conn.pragma_update(None, "locking_mode", "EXCLUSIVE")?;
    conn.execute_batch(include_str!("store/take_alone.sql"))
}

#[tokio::test(flavor = "multi_thread")]
async fn dropping_the_store_closes_the_database_before_it_returns() {
    let dir = tempfile::tempdir().expect("create the test's temporary directory");
    let database = dir.path().join("forge.sqlite3");
    for round in 0..3 {
        let (store, thread) = test_store(dir.path()).await;
        for item in 0..200 {
            store
                .upsert_item(reply(
                    &thread,
                    &format!("item-{round}-{item}"),
                    None,
                    &"words ".repeat(200),
                    Status::Done,
                ))
                .await
                .unwrap();
        }
        drop(store);
        take_alone(&database).unwrap_or_else(|error| {
            panic!("round {round}: the dropped store still holds the database: {error}")
        });
    }
    let reopened = Store::open(dir.path()).expect("the next Forge opens at once");
    assert!(
        reopened
            .item(&ItemId::from("item-2-199"))
            .await
            .unwrap()
            .is_some()
    );
}

#[tokio::test]
async fn a_parked_session_that_wakes_while_its_run_settles_still_gets_a_run() {
    let dir = tempfile::tempdir().expect("create the test's temporary directory");
    let (store, thread) = test_store(dir.path()).await;
    let mut parking = live_run_with_session(&store, &thread).await;
    store.request_wake(thread.clone()).await.unwrap();
    parking
        .finish(artisan_api::RunOutcome::Done, None, now())
        .unwrap();
    store
        .settle_run(forge_store::Settlement {
            run: parking,
            open: Vec::new(),
            attempted: Vec::new(),
            park: None,
            note: None,
            background_work: false,
        })
        .await
        .unwrap();
    assert_eq!(
        store.take_continue(thread.clone()).await.unwrap(),
        Some(artisan_api::Continuation::Background),
        "Claude's new turn reaches the thread instead of running unseen"
    );
}

#[tokio::test]
async fn a_settled_run_drops_a_continue_asked_for_while_it_ran() {
    let dir = tempfile::tempdir().expect("create the test's temporary directory");
    let (store, thread) = test_store(dir.path()).await;
    let mut running = live_run_with_session(&store, &thread).await;
    store.request_continue(thread.clone()).await.unwrap();
    running
        .finish(artisan_api::RunOutcome::Done, None, now())
        .unwrap();
    store
        .settle_run(forge_store::Settlement {
            run: running,
            open: Vec::new(),
            attempted: Vec::new(),
            park: None,
            note: None,
            background_work: false,
        })
        .await
        .unwrap();
    assert!(
        !store.continue_pending(&thread).await.unwrap(),
        "the run that just ended already carried on, so no second run starts"
    );
}
