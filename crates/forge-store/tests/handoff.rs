#![cfg(test)]

use artisan_api::{
    CreateProject, CreateThread, EngineConfig, EngineId, ProjectId, Run, RunId, RunState,
    RunStatus, ThreadId, Usage, now,
};
use forge_store::{PeerCommits, Store};

async fn running(store: &Store) -> Run {
    let project = store
        .create_project(CreateProject {
            id: ProjectId::new(),
            path: "/repo".into(),
            name: None,
        })
        .await
        .unwrap();
    let config = EngineConfig::new(EngineId::Codex);
    let thread = store
        .create_thread(CreateThread {
            id: ThreadId::new(),
            project_id: project.id,
            config: config.clone(),
            title: None,
            parent_thread_id: None,
            spawned_by: None,
        })
        .await
        .unwrap();
    store
        .upsert_run(Run {
            id: RunId::new(),
            thread_id: thread.id,
            config: Some(config),
            engine: EngineId::Codex,
            model: None,
            state: RunState::Running,
            usage: Usage::default(),
            session_id: Some("live-session".into()),
            seq: 0,
            input_cutoff: 0,
            started_at: now(),
            continuation: None,
            seat: artisan_api::Seat::Primary,
        })
        .await
        .unwrap()
}

#[tokio::test]
async fn joining_preserves_running_agents_and_serializes_independent_writers() {
    let directory = tempfile::tempdir().unwrap();
    let first = Store::open(directory.path()).unwrap();
    let run = running(&first).await;
    let second = Store::join(directory.path()).unwrap();
    assert_eq!(
        second.latest_run(&run.thread_id).await.unwrap().unwrap(),
        run
    );
    let write = |store: Store| async move {
        let mut sequences = Vec::new();
        for index in 0..50 {
            sequences.push(
                store
                    .create_project(CreateProject {
                        id: ProjectId::new(),
                        path: format!("/repo/{index}"),
                        name: None,
                    })
                    .await
                    .unwrap()
                    .seq,
            );
        }
        sequences
    };
    let (a, b) = tokio::join!(write(first.clone()), write(second.clone()));
    let mut sequences = a;
    sequences.extend(b);
    sequences.sort_unstable();
    sequences.dedup();
    assert_eq!(sequences.len(), 100);
    assert!(sequences[0] > run.seq);
    assert_eq!(
        first
            .latest_run(&run.thread_id)
            .await
            .unwrap()
            .unwrap()
            .status(),
        RunStatus::Running
    );
}

#[tokio::test]
async fn a_write_publishes_what_another_generation_committed_before_it() {
    let directory = tempfile::tempdir().unwrap();
    let first = Store::open(directory.path()).unwrap();
    let second = Store::join(directory.path()).unwrap();
    let mut changes = second.subscribe();
    let a = first
        .create_project(CreateProject {
            id: ProjectId::new(),
            path: "/a".into(),
            name: None,
        })
        .await
        .unwrap();
    let b = second
        .create_project(CreateProject {
            id: ProjectId::new(),
            path: "/b".into(),
            name: None,
        })
        .await
        .unwrap();
    assert_eq!(changes.recv().await.unwrap().seq, Some(a.seq));
    assert_eq!(changes.recv().await.unwrap().seq, Some(b.seq));
    assert_eq!(second.synchronize().await.unwrap(), b.seq);
    changes
        .try_recv()
        .expect_err("a caught-up synchronize emits nothing more");
}

fn delivered(changes: &forge_store::Subscription) -> Vec<artisan_api::Seq> {
    std::iter::from_fn(|| changes.try_recv().ok())
        .map(|change| {
            change
                .seq
                .unwrap_or_else(|| panic!("a committed change has a seq, unlike {change:?}"))
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn two_generations_writing_at_once_each_see_every_change_once_and_in_order() {
    let directory = tempfile::tempdir().unwrap();
    let first = Store::open(directory.path()).unwrap();
    let second = Store::join(directory.path()).unwrap();
    let (seen_by_first, seen_by_second) = (first.subscribe(), second.subscribe());
    let start = first.head();
    let write = |store: Store, name: &'static str| {
        tokio::spawn(async move {
            for index in 0..100 {
                store
                    .set_setting(format!("{name}-{index}"), index.into())
                    .await
                    .unwrap();
                if index % 7 == 0 {
                    store.synchronize().await.unwrap();
                }
            }
        })
    };
    let (a, b) = tokio::join!(
        write(first.clone(), "first"),
        write(second.clone(), "second")
    );
    a.unwrap();
    b.unwrap();
    first.synchronize().await.unwrap();
    second.synchronize().await.unwrap();

    let every: Vec<_> = (start + 1..=start + 200).collect();
    assert_eq!(delivered(&seen_by_first), every);
    assert_eq!(delivered(&seen_by_second), every);
}

#[tokio::test]
async fn a_generation_far_behind_catches_up_without_asking_clients_to_reload() {
    const CHANGES: u64 = 25_000;
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path()).unwrap();
    let start = store.head();
    let changes = store.subscribe();
    rusqlite::Connection::open(directory.path().join("forge.sqlite3"))
        .unwrap()
        .execute(
            include_str!("handoff/many_settings.sql"),
            [
                i64::try_from(start).unwrap(),
                i64::try_from(CHANGES).unwrap(),
            ],
        )
        .unwrap();

    assert_eq!(store.synchronize().await.unwrap(), start + CHANGES);

    assert_eq!(
        delivered(&changes),
        (start + 1..=start + CHANGES).collect::<Vec<_>>()
    );
}

#[tokio::test]
async fn a_change_that_cannot_be_read_holds_later_ones_back_until_it_can() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path()).unwrap();
    let start = store.head();
    let peer_commits = store.watch_peer_commits();
    let changes = store.subscribe();
    let other = rusqlite::Connection::open(directory.path().join("forge.sqlite3")).unwrap();
    other
        .execute(include_str!("handoff/save_setting.sql"), (start + 1, "{"))
        .unwrap();

    store
        .set_setting("mine".into(), true.into())
        .await
        .expect("a write does not fail because another generation's change is unreadable");
    assert_eq!(
        *peer_commits.borrow(),
        PeerCommits::Unread,
        "the write asks for a retry"
    );
    let failed = store.synchronize().await.unwrap_err();
    assert_eq!(failed.cursor, start);
    assert_eq!(delivered(&changes), Vec::<u64>::new());

    other
        .execute(include_str!("handoff/save_setting.sql"), (start + 1, "1"))
        .unwrap();
    assert_eq!(store.synchronize().await.unwrap(), start + 2);
    assert_eq!(*peer_commits.borrow(), PeerCommits::Published);
    store
        .set_setting("later".into(), true.into())
        .await
        .unwrap();
    assert_eq!(delivered(&changes), [start + 1, start + 2, start + 3]);
}

#[tokio::test]
async fn abandoned_run_recovery_cannot_interrupt_another_generations_run() {
    let directory = tempfile::tempdir().unwrap();
    let first = Store::open(directory.path()).unwrap();
    let abandoned = running(&first).await;
    let healthy = running(&first).await;
    let reply = async |run: &Run| {
        first
            .upsert_item(forge_store::NewItem {
                id: artisan_api::ItemId::new(),
                thread_id: run.thread_id.clone(),
                run_id: Some(run.id.clone()),
                parent_id: None,
                native_id: None,
                status: artisan_api::Status::Running,
                kind: artisan_api::ItemKind::AssistantMessage {
                    text: "working".into(),
                    phase: artisan_api::Phase::Final,
                },
            })
            .await
            .unwrap()
    };
    let unfinished = reply(&abandoned).await;
    let active = reply(&healthy).await;
    let replacement = Store::join(directory.path()).unwrap();
    replacement
        .recover_thread(abandoned.thread_id.clone())
        .await
        .unwrap();
    assert_eq!(
        first
            .latest_run(&abandoned.thread_id)
            .await
            .unwrap()
            .unwrap()
            .status(),
        RunStatus::Interrupted
    );
    assert_eq!(
        first.latest_run(&healthy.thread_id).await.unwrap().unwrap(),
        healthy
    );
    let cancelled = first.item(&unfinished.id).await.unwrap().unwrap();
    assert_eq!(cancelled.status, artisan_api::Status::Cancelled);
    assert_eq!(first.item(&active.id).await.unwrap().unwrap(), active);
}

#[tokio::test]
async fn recovery_cannot_overwrite_a_peer_when_a_stored_run_names_the_wrong_id() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path()).unwrap();
    let abandoned = running(&store).await;
    let healthy = running(&store).await;
    let other = rusqlite::Connection::open(directory.path().join("forge.sqlite3")).unwrap();
    other
        .execute(
            include_str!("handoff/run_identity.sql"),
            (abandoned.id.as_str(), healthy.id.as_str()),
        )
        .unwrap();

    let error = store.recover_thread(abandoned.thread_id).await.unwrap_err();
    assert!(matches!(
        *error.cause,
        forge_store::WriteFailure::RunMoved(_)
    ));
    assert_eq!(store.run(&healthy.id).await.unwrap().unwrap(), healthy);
}

#[tokio::test]
async fn recovering_one_thread_preserves_peer_background_work_until_a_full_restart() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path()).unwrap();
    let abandoned = running(&store).await;
    let healthy = running(&store).await;
    let first = abandoned.thread_id.clone();
    let second = healthy.thread_id.clone();
    for mut run in [abandoned, healthy] {
        run.finish(artisan_api::RunOutcome::Done, None, now())
            .unwrap();
        store
            .settle_run(forge_store::Settlement {
                run,
                open: Vec::new(),
                attempted: Vec::new(),
                park: None,
                note: None,
                background_work: true,
            })
            .await
            .unwrap();
    }
    assert!(store.thread(&first).await.unwrap().unwrap().background_work);
    store.recover_thread(first.clone()).await.unwrap();
    assert!(!store.thread(&first).await.unwrap().unwrap().background_work);
    assert!(
        store
            .thread(&second)
            .await
            .unwrap()
            .unwrap()
            .background_work
    );
    drop(store);

    let reopened = Store::open(directory.path()).unwrap();
    assert!(
        !reopened
            .thread(&second)
            .await
            .unwrap()
            .unwrap()
            .background_work
    );
}

#[tokio::test]
async fn incompatible_candidate_cannot_migrate_or_recover_the_active_store() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path()).unwrap();
    let run = running(&store).await;
    let connection = rusqlite::Connection::open(directory.path().join("forge.sqlite3")).unwrap();
    connection
        .pragma_update(None, "user_version", 9000)
        .unwrap();
    Store::join(directory.path()).expect_err("a database from a newer Forge is refused");
    assert_eq!(
        connection
            .pragma_query_value(None, "user_version", |row| row.get::<_, u64>(0))
            .unwrap(),
        9000
    );
    assert_eq!(
        store.latest_run(&run.thread_id).await.unwrap().unwrap(),
        run
    );
}
