use std::time::Duration;

const MIB: usize = 1024 * 1024;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stalled_writer_queues_at_most_its_byte_budget() {
    let directory = tempfile::tempdir().unwrap();
    let store = forge_store::Store::open(directory.path()).unwrap();
    let blocker = rusqlite::Connection::open(directory.path().join("forge.sqlite3")).unwrap();
    blocker
        .execute_batch(include_str!("writer/begin_immediate.sql"))
        .unwrap();
    let writes: Vec<_> = (0..128)
        .map(|n| {
            let store = store.clone();
            tokio::spawn(async move {
                store
                    .set_setting(
                        format!("large-{n}"),
                        serde_json::Value::String("v".repeat(MIB)),
                    )
                    .await
            })
        })
        .collect();
    tokio::time::timeout(Duration::from_secs(4), async {
        while store.queued_write_bytes() < 60 * MIB {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the stalled writer fills its byte budget");
    for _ in 0..1000 {
        tokio::task::yield_now().await;
    }
    assert!(
        store.queued_write_bytes() <= 64 * MIB,
        "{} bytes queued behind a stalled writer",
        store.queued_write_bytes()
    );
    blocker
        .execute_batch(include_str!("writer/rollback.sql"))
        .unwrap();
    let mut saved = 0;
    for write in writes {
        let result = tokio::time::timeout(Duration::from_secs(30), write)
            .await
            .expect("every queued write runs once the writer is free")
            .unwrap();
        saved += usize::from(result.is_ok());
    }
    assert!(saved > 0, "the settings fit in their own budget");
    assert_eq!(store.queued_write_bytes(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_write_outwaits_a_lock_another_process_holds_past_the_busy_timeout() {
    let directory = tempfile::tempdir().unwrap();
    let store = forge_store::Store::open(directory.path()).unwrap();
    let mut lock_waits = store.watch_write_lock_waits();
    let blocker = rusqlite::Connection::open(directory.path().join("forge.sqlite3")).unwrap();
    blocker
        .execute_batch(include_str!("writer/begin_immediate.sql"))
        .unwrap();
    let write = tokio::spawn({
        let store = store.clone();
        async move {
            store
                .set_setting("held".to_owned(), serde_json::json!("saved"))
                .await
        }
    });
    tokio::time::timeout(
        Duration::from_secs(30),
        lock_waits.wait_for(|waits| *waits >= 1),
    )
    .await
    .expect("the write waits out a whole busy timeout")
    .unwrap();
    assert!(
        !write.is_finished(),
        "the write gave up while another process held the lock"
    );
    blocker
        .execute_batch(include_str!("writer/rollback.sql"))
        .unwrap();
    tokio::time::timeout(Duration::from_secs(30), write)
        .await
        .expect("the write lands once the lock is free")
        .unwrap()
        .unwrap();
    assert_eq!(
        store.setting("held").await.unwrap(),
        Some(serde_json::json!("saved"))
    );
}

const ALLOW: u8 = 0;
const REFUSE_READING_THREAD_IDS: u8 = 1;
const REFUSE_SAVING_ITEMS: u8 = 2;

fn refusing_store(
    dir: &std::path::Path,
) -> (
    forge_store::Store,
    forge_store::DataLock,
    std::sync::Arc<std::sync::atomic::AtomicU8>,
) {
    use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
    use std::sync::atomic::{AtomicU8, Ordering};
    let refusal = std::sync::Arc::new(AtomicU8::new(ALLOW));
    let refusing = std::sync::Arc::clone(&refusal);
    let connections = forge_store::Connections::new(move |path| {
        let mut conn = rusqlite::Connection::open(path)?;
        let refusing = std::sync::Arc::clone(&refusing);
        conn.authorizer(Some(move |context: AuthContext<'_>| {
            match (refusing.load(Ordering::SeqCst), context.action) {
                (
                    REFUSE_READING_THREAD_IDS,
                    AuthAction::Read {
                        table_name: "threads",
                        column_name: "id",
                    },
                )
                | (
                    REFUSE_SAVING_ITEMS,
                    AuthAction::Insert {
                        table_name: "items",
                    },
                ) => Authorization::Deny,
                _ => Authorization::Allow,
            }
        }))?;
        Ok(conn)
    });
    let lock = forge_store::DataLock::acquire(dir).expect("hold the data folder");
    let store = forge_store::Store::open_restoring_in(
        &lock,
        forge_store::Environment {
            connections,
            ..forge_store::Environment::system()
        },
    )
    .expect("open the store whose connections refuse on request");
    (store, lock, refusal)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_item_save_says_which_step_of_saving_it_failed() {
    use artisan_api::{
        CreateProject, CreateThread, EngineConfig, EngineId, ItemId, ItemKind, Phase, ProjectId,
        Status, ThreadId,
    };
    use forge_store::{StorageError, WriteFailure};
    use std::sync::atomic::Ordering;
    let dir = tempfile::tempdir().unwrap();
    let (store, _lock, refusal) = refusing_store(dir.path());
    let project = store
        .create_project(CreateProject {
            id: ProjectId::new(),
            path: "/work/steps".into(),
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
    let reply = forge_store::NewItem {
        id: ItemId::new(),
        thread_id: thread.id.clone(),
        run_id: None,
        parent_id: None,
        native_id: None,
        status: Status::Done,
        kind: ItemKind::AssistantMessage {
            text: "done".into(),
            phase: Phase::Final,
        },
    };
    let failed_step = |error: forge_store::UpsertItemError| {
        let shown = diagnostics::chain(&error);
        let WriteFailure::Storage(StorageError::Sql { step, .. }) = *error.cause else {
            panic!("not a step of saving: {shown}")
        };
        step
    };

    refusal.store(REFUSE_READING_THREAD_IDS, Ordering::SeqCst);
    let checking = store.upsert_item(reply.clone()).await.unwrap_err();
    refusal.store(REFUSE_SAVING_ITEMS, Ordering::SeqCst);
    let saving = store.upsert_item(reply.clone()).await.unwrap_err();
    refusal.store(ALLOW, Ordering::SeqCst);

    assert_eq!(failed_step(checking), "state/thread_exists.sql");
    assert_eq!(failed_step(saving), "items/insert.sql");
    store
        .upsert_item(reply)
        .await
        .expect("the item saves once nothing refuses it");
}

#[tokio::test]
async fn a_leftover_entry_number_cannot_accept_messages_for_a_missing_thread() {
    use artisan_api::{ItemId, ItemKind, Phase, Status, ThreadId};
    let dir = tempfile::tempdir().unwrap();
    let store = forge_store::Store::open(dir.path()).unwrap();
    let missing = ThreadId::new();
    rusqlite::Connection::open(dir.path().join("forge.sqlite3"))
        .unwrap()
        .query_row(
            include_str!("../src/sql/entries/add_number.sql"),
            [missing.as_str()],
            |row| row.get::<_, i64>(0),
        )
        .unwrap();
    let id = ItemId::new();
    let error = store
        .upsert_item(forge_store::NewItem {
            id: id.clone(),
            thread_id: missing.clone(),
            run_id: None,
            parent_id: None,
            native_id: None,
            status: Status::Done,
            kind: ItemKind::AssistantMessage {
                text: "done".into(),
                phase: Phase::Final,
            },
        })
        .await
        .unwrap_err();
    assert!(matches!(
        *error.cause,
        forge_store::WriteFailure::ThreadNotFound { thread } if thread == missing
    ));
    assert!(store.item(&id).await.unwrap().is_none());
}

struct StalledWriter {
    _directory: tempfile::TempDir,
    store: forge_store::Store,
    parent: artisan_api::ThreadId,
    project: artisan_api::ProjectId,
    blocker: rusqlite::Connection,
}

#[expect(
    clippy::unwrap_used,
    reason = "test helper; a failure fails the calling test"
)]
async fn stalled_writer() -> StalledWriter {
    use artisan_api::{CreateProject, CreateThread, EngineConfig, EngineId, ProjectId, ThreadId};
    let directory = tempfile::tempdir().unwrap();
    let store = forge_store::Store::open(directory.path()).unwrap();
    let project = store
        .create_project(CreateProject {
            id: ProjectId::new(),
            path: "/work/agents".into(),
            name: None,
        })
        .await
        .unwrap()
        .id;
    let parent = store
        .create_thread(CreateThread {
            id: ThreadId::new(),
            project_id: project.clone(),
            config: EngineConfig::new(EngineId::Claude),
            title: None,
            parent_thread_id: None,
            spawned_by: None,
        })
        .await
        .unwrap()
        .id;
    let blocker = rusqlite::Connection::open(directory.path().join("forge.sqlite3")).unwrap();
    blocker
        .execute_batch(include_str!("writer/begin_immediate.sql"))
        .unwrap();
    StalledWriter {
        _directory: directory,
        store,
        parent,
        project,
        blocker,
    }
}

fn agent_item(
    parent: &artisan_api::ThreadId,
    child: &artisan_api::ThreadId,
) -> forge_store::NewItem {
    use artisan_api::{EngineId, ItemId, ItemKind, Status};
    forge_store::NewItem {
        id: ItemId::new(),
        thread_id: parent.clone(),
        run_id: None,
        parent_id: None,
        native_id: None,
        status: Status::Running,
        kind: ItemKind::Agent {
            name: None,
            description: "review".into(),
            prompt: None,
            agent_id: None,
            context_used: None,
            model: None,
            background: false,
            result: None,
            label: None,
            engine: Some(EngineId::Codex),
            thread: Some(child.clone()),
            machine: None,
        },
    }
}

fn large_message() -> artisan_api::SendMessage {
    artisan_api::SendMessage {
        id: artisan_api::ItemId::new(),
        text: "p".repeat(8 * MIB),
        images: Vec::new(),
        config: None,
        draft: None,
        steer: artisan_api::Steer::Queue,
    }
}

#[expect(
    clippy::unwrap_used,
    reason = "test helper; a failure fails the calling test"
)]
async fn released_after_measuring<F: Future + Send>(
    store: &forge_store::Store,
    blocker: rusqlite::Connection,
    write: F,
) -> (usize, F::Output) {
    let mut write = std::pin::pin!(write);
    let mut queued = 0;
    std::future::poll_fn(|cx| {
        assert!(
            write.as_mut().poll(cx).is_pending(),
            "the write waits behind the stalled writer"
        );
        queued = store.queued_write_bytes();
        std::task::Poll::Ready(())
    })
    .await;
    blocker
        .execute_batch(include_str!("writer/rollback.sql"))
        .unwrap();
    drop(blocker);
    let output = write.await;
    assert_eq!(
        store.queued_write_bytes(),
        0,
        "a finished write gives its bytes back"
    );
    (queued, output)
}

#[tokio::test]
async fn a_queued_agent_spawn_holds_its_prompt_against_the_write_budget() {
    use artisan_api::{CreateThread, EngineConfig, EngineId, ThreadId};
    let stalled = stalled_writer().await;
    let child = ThreadId::new();
    let spawn = stalled.store.spawn_agent(
        agent_item(&stalled.parent, &child),
        CreateThread {
            id: child.clone(),
            project_id: stalled.project.clone(),
            config: EngineConfig::new(EngineId::Codex),
            title: None,
            parent_thread_id: Some(stalled.parent.clone()),
            spawned_by: None,
        },
        large_message(),
        forge_store::Acceptance::default(),
    );
    let (queued, spawned) = released_after_measuring(&stalled.store, stalled.blocker, spawn).await;
    assert!(
        queued >= 8 * MIB,
        "a queued 8 MiB agent prompt counted as {queued} bytes"
    );
    let (_, thread, prompt) = spawned.unwrap();
    assert_eq!(thread.id, child);
    assert_eq!(prompt.thread_id, child);
}

#[tokio::test]
async fn a_queued_agent_report_holds_its_text_against_the_write_budget() {
    let stalled = stalled_writer().await;
    let settle = stalled.store.settle_agent(
        None,
        forge_store::AgentReport {
            thread: stalled.parent.clone(),
            message: large_message(),
            acceptance: forge_store::Acceptance::default(),
        },
    );
    let (queued, settled) = released_after_measuring(&stalled.store, stalled.blocker, settle).await;
    assert!(
        queued >= 8 * MIB,
        "a queued 8 MiB agent report counted as {queued} bytes"
    );
    assert_eq!(settled.unwrap().unwrap().0.thread_id, stalled.parent);
}

#[tokio::test]
async fn a_queued_first_setting_holds_its_value_against_the_write_budget() {
    let stalled = stalled_writer().await;
    let write = stalled
        .store
        .set_setting_if_absent("large".into(), serde_json::Value::String("v".repeat(MIB)));
    let (queued, saved) = released_after_measuring(&stalled.store, stalled.blocker, write).await;
    assert!(
        queued >= MIB,
        "a queued 1 MiB setting counted as {queued} bytes"
    );
    assert!(saved.unwrap());
}

#[tokio::test]
async fn a_queued_secret_holds_its_value_against_the_write_budget() {
    let stalled = stalled_writer().await;
    let write = stalled.store.set_secret("large", Some("s".repeat(8 * MIB)));
    let (queued, saved) = released_after_measuring(&stalled.store, stalled.blocker, write).await;
    assert!(
        queued >= 8 * MIB,
        "a queued 8 MiB secret counted as {queued} bytes"
    );
    saved.unwrap();
}

#[tokio::test]
async fn a_closing_parked_session_settles_only_the_items_it_carried() {
    use artisan_api::{
        CreateProject, CreateThread, EngineConfig, EngineId, ItemId, ItemKind, Phase, ProjectId,
        Status, ThreadId,
    };
    let directory = tempfile::tempdir().unwrap();
    let store = forge_store::Store::open(directory.path()).unwrap();
    let project = store
        .create_project(CreateProject {
            id: ProjectId::new(),
            path: "/work/app".into(),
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
        .unwrap()
        .id;
    let open = |native: &str, status: Status, kind: ItemKind| forge_store::NewItem {
        id: ItemId::new(),
        thread_id: thread.clone(),
        run_id: None,
        parent_id: None,
        native_id: Some(native.to_owned()),
        status,
        kind,
    };
    let job = store
        .upsert_item(open(
            "bash1",
            Status::Running,
            ItemKind::AssistantMessage {
                text: "render --all".into(),
                phase: Phase::Commentary,
            },
        ))
        .await
        .unwrap();
    let monitor = store
        .upsert_item(open(
            "monitor1",
            Status::Running,
            ItemKind::AssistantMessage {
                text: "tail the log".into(),
                phase: Phase::Commentary,
            },
        ))
        .await
        .unwrap();
    let question = store
        .upsert_item(open(
            "q1",
            Status::AwaitingUser,
            ItemKind::Question {
                blocking: false,
                questions: Vec::new().into(),
                answers: None,
                answer_text: None,
            },
        ))
        .await
        .unwrap();

    let changed = store
        .settle_carried(
            thread.clone(),
            vec!["bash1".to_owned(), "monitor1".to_owned()],
            vec![("bash1".to_owned(), Status::Done)],
        )
        .await
        .unwrap();

    let status = |id: ItemId| {
        let store = store.clone();
        async move { store.item(&id).await.unwrap().unwrap().status }
    };
    assert_eq!(changed, 2);
    assert_eq!(
        status(job.id).await,
        Status::Done,
        "the session's last word"
    );
    assert_eq!(
        status(monitor.id).await,
        Status::Cancelled,
        "work the session never finished ends with it"
    );
    assert_eq!(
        status(question.id).await,
        Status::AwaitingUser,
        "a question the session never carried still waits for the user"
    );
}
