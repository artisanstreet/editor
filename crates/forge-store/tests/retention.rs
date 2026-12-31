#![cfg(test)]

use artisan_api::{
    BlobHash, CreateProject, CreateThread, EngineConfig, EngineId, Event, ItemId, ItemKind,
    ProjectId, RunStatus, Status, ThreadId, now,
};
use forge_store::{NewItem, Store};
use std::collections::HashSet;
use std::time::{Duration, SystemTime};

async fn add_thread(store: &Store, project: &ProjectId, parent: Option<&ThreadId>) -> ThreadId {
    store
        .create_thread(CreateThread {
            id: ThreadId::new(),
            project_id: project.clone(),
            config: EngineConfig::new(EngineId::Claude),
            title: None,
            parent_thread_id: parent.cloned(),
            spawned_by: None,
        })
        .await
        .unwrap()
        .id
}

fn message(thread: &ThreadId, status: Status, images: Vec<BlobHash>) -> NewItem {
    NewItem {
        id: ItemId::new(),
        thread_id: thread.clone(),
        run_id: None,
        parent_id: None,
        native_id: None,
        status,
        kind: ItemKind::UserMessage {
            text: "look at this".into(),
            images,
            steer: false,
            from_agent: None,
            sender: None,
        },
    }
}

use test_support::items::claude_run as run;

async fn open() -> (tempfile::TempDir, Store, ProjectId) {
    let dir = tempfile::tempdir().expect("create the test's temporary directory");
    let store = Store::open(dir.path()).unwrap();
    let project = store
        .create_project(CreateProject {
            id: ProjectId::new(),
            path: "/work/app".into(),
            name: None,
        })
        .await
        .unwrap()
        .id;
    (dir, store, project)
}

#[tokio::test]
async fn idle_threads_go_with_their_images_and_busy_families_stay() {
    let (_dir, store, project) = open().await;
    let image = webp::Encoder::from_rgb(&[7, 7, 7], 1, 1)
        .encode_lossless()
        .to_vec();
    let blob = store.put_blob(image).await.unwrap().hash;

    let idle = add_thread(&store, &project, None).await;
    store
        .upsert_item(message(&idle, Status::Done, vec![blob.clone()]))
        .await
        .unwrap();
    store.upsert_run(run(&idle, RunStatus::Done)).await.unwrap();

    let asking = add_thread(&store, &project, None).await;
    store
        .upsert_item(message(&asking, Status::AwaitingUser, Vec::new()))
        .await
        .unwrap();

    let streaming = add_thread(&store, &project, None).await;

    let handed_off = add_thread(&store, &project, None).await;
    let continued = add_thread(&store, &project, Some(&handed_off)).await;
    store
        .upsert_run(run(&continued, RunStatus::Running))
        .await
        .unwrap();

    let head = store.changes_since(0, 10_000).await.unwrap().unwrap().len();
    let removed = store
        .remove_inactive_threads(now() + 60_000, HashSet::from([streaming.clone()]), 8)
        .await
        .unwrap();
    let removed: Vec<ThreadId> = removed.into_iter().map(|thread| thread.id).collect();
    assert_eq!(removed, vec![idle.clone()]);

    for kept in [&asking, &streaming, &handed_off, &continued] {
        assert!(store.thread(kept).await.unwrap().is_some());
    }
    assert!(store.thread(&idle).await.unwrap().is_none());
    assert!(store.latest_run(&idle).await.unwrap().is_none());

    let changes = store.changes_since(0, 10_000).await.unwrap().unwrap();
    assert!(
        changes.len() < head,
        "the thread's items and runs left the feed"
    );
    assert!(changes.iter().all(|envelope| match &envelope.event {
        Event::Thread { thread } => thread.id != idle,
        Event::Item { item } => item.thread_id != idle,
        Event::Run { run } => run.thread_id != idle,
        Event::RunUsage { thread_id, .. } => thread_id != &idle,
        Event::Hello { .. }
        | Event::Project { .. }
        | Event::ThreadRemoved { .. }
        | Event::ItemState { .. }
        | Event::Setting { .. }
        | Event::Live { .. }
        | Event::Suggestion { .. }
        | Event::Engine { .. }
        | Event::EngineInstall { .. }
        | Event::EngineUsage { .. }
        | Event::EngineDiscovery { .. }
        | Event::EngineSignIn { .. }
        | Event::Browsers { .. }
        | Event::Activity { .. }
        | Event::SettledThreads { .. }
        | Event::EditorCall { .. }
        | Event::Reset => true,
    }));
    assert_eq!(
        changes.last().map(|envelope| &envelope.event),
        Some(&Event::ThreadRemoved {
            thread_id: idle.clone()
        })
    );

    let path = store.blob_path(&blob).unwrap();
    std::fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_hours(2))
        .unwrap();
    assert_eq!(
        store.gc_blobs().await.unwrap(),
        forge_store::BlobCollection::Removed(1)
    );
    assert_eq!(store.blob_path(&blob), None);
}

#[tokio::test]
async fn recent_threads_stay_and_a_removal_survives_a_restart() {
    let (dir, store, project) = open().await;
    let thread = add_thread(&store, &project, None).await;

    let kept = store
        .remove_inactive_threads(now() - 60_000, HashSet::new(), 8)
        .await
        .unwrap();
    assert_eq!(kept, <[artisan_api::Thread; 0]>::default());

    store
        .remove_inactive_threads(now() + 60_000, HashSet::new(), 8)
        .await
        .unwrap();
    let before = store.changes_since(0, 10_000).await.unwrap().unwrap();
    drop(store);

    let store = Store::open(dir.path()).unwrap();
    let after = store.changes_since(0, 10_000).await.unwrap().unwrap();
    assert_eq!(before, after);
    let next = add_thread(&store, &project, None).await;
    let created = store.thread(&next).await.unwrap().unwrap();
    assert!(
        after
            .iter()
            .all(|envelope| envelope.seq < Some(created.seq)),
        "a restarted Forge never reuses the removal's seq"
    );
    assert!(store.thread(&thread).await.unwrap().is_none());
}

#[tokio::test]
async fn an_empty_retention_pass_does_not_walk_recent_history() {
    let (dir, store, project) = open().await;
    let root = add_thread(&store, &project, None).await;
    assert!(
        store
            .remove_inactive_threads(0, HashSet::new(), 8)
            .await
            .unwrap()
            .is_empty()
    );
    let conn = rusqlite::Connection::open(dir.path().join("forge.sqlite3")).unwrap();
    let steps = || {
        let mut scan = conn
            .prepare(include_str!("../src/retention/threads.sql"))
            .unwrap();
        scan.query_map([0], |_| Ok(()))
            .unwrap()
            .collect::<rusqlite::Result<()>>()
            .unwrap();
        scan.get_status(rusqlite::StatementStatus::VmStep)
    };
    let before = steps();
    for _ in 0..16 {
        add_thread(&store, &project, Some(&root)).await;
    }
    assert_eq!(steps(), before);
}

#[tokio::test]
async fn a_recent_handoff_protects_older_threads_on_both_sides_of_it() {
    let (dir, store, project) = open().await;
    let root = add_thread(&store, &project, None).await;
    let middle = add_thread(&store, &project, Some(&root)).await;
    let leaf = add_thread(&store, &project, Some(&middle)).await;
    let sibling = add_thread(&store, &project, Some(&root)).await;
    let idle = add_thread(&store, &project, None).await;
    let cutoff = store.now() + 60_000;
    let peer = Store::join_in(
        dir.path(),
        forge_store::Environment {
            clock: artisan_api::WallClock::new(move || cutoff + 1),
            ..forge_store::Environment::system()
        },
    )
    .unwrap();
    peer.mark_unread(&middle).await.unwrap().unwrap();
    drop(peer);

    let removed = store
        .remove_inactive_threads(cutoff, HashSet::new(), 1)
        .await
        .unwrap();
    assert_eq!(
        removed
            .into_iter()
            .map(|thread| thread.id)
            .collect::<Vec<_>>(),
        [idle]
    );

    let removed = store
        .remove_inactive_threads(cutoff + 1, HashSet::new(), 1)
        .await
        .unwrap();
    assert_eq!(
        removed
            .into_iter()
            .map(|thread| thread.id)
            .collect::<HashSet<_>>(),
        HashSet::from([root, middle, leaf, sibling])
    );
}

#[tokio::test]
async fn an_old_thread_with_a_saved_draft_survives_collection() {
    let (_dir, store, project) = open().await;
    let drafted = add_thread(&store, &project, None).await;
    let cleared = add_thread(&store, &project, None).await;
    let scope = |thread: &ThreadId| format!("thread:{thread}");
    store
        .set_draft(
            scope(&drafted),
            artisan_api::WriteDraft {
                expected_revision: 0,
                body: serde_json::json!({"text": "half a thought"}),
            },
        )
        .await
        .unwrap();
    let written = store
        .set_draft(
            scope(&cleared),
            artisan_api::WriteDraft {
                expected_revision: 0,
                body: serde_json::json!({"text": "sent later"}),
            },
        )
        .await
        .unwrap();
    store
        .set_draft(
            scope(&cleared),
            artisan_api::WriteDraft {
                expected_revision: written.current.revision,
                body: serde_json::Value::Null,
            },
        )
        .await
        .unwrap();

    let removed: Vec<ThreadId> = store
        .remove_inactive_threads(now() + 60_000, HashSet::new(), 8)
        .await
        .unwrap()
        .into_iter()
        .map(|thread| thread.id)
        .collect();

    assert_eq!(removed, vec![cleared]);
    assert!(store.thread(&drafted).await.unwrap().is_some());
    assert_eq!(
        store.draft(&scope(&drafted)).await.unwrap().body,
        serde_json::json!({"text": "half a thought"})
    );
}

#[tokio::test]
async fn one_pass_removes_every_idle_family_and_keeps_a_busy_chain_whole() {
    let (_dir, store, project) = open().await;
    let mut idle = HashSet::new();
    for _ in 0..12 {
        idle.insert(add_thread(&store, &project, None).await);
    }
    let mut parent = add_thread(&store, &project, None).await;
    idle.insert(parent.clone());
    for _ in 0..4 {
        parent = add_thread(&store, &project, Some(&parent)).await;
        idle.insert(parent.clone());
    }
    let busy_head = add_thread(&store, &project, None).await;
    let busy_tail = add_thread(&store, &project, Some(&busy_head)).await;
    store
        .upsert_item(message(&busy_tail, Status::AwaitingUser, Vec::new()))
        .await
        .unwrap();

    let removed: HashSet<ThreadId> = store
        .remove_inactive_threads(now() + 60_000, HashSet::new(), 8)
        .await
        .unwrap()
        .into_iter()
        .map(|thread| thread.id)
        .collect();

    assert_eq!(removed, idle);
    assert!(store.thread(&busy_head).await.unwrap().is_some());
    assert!(store.thread(&busy_tail).await.unwrap().is_some());
}

#[tokio::test]
async fn a_family_that_fails_to_go_is_kept_whole_and_the_other_idle_families_still_go() {
    let (dir, store, project) = open().await;
    let mut idle = HashSet::new();
    for _ in 0..3 {
        idle.insert(add_thread(&store, &project, None).await);
    }
    let held_parent = add_thread(&store, &project, None).await;
    let held_child = add_thread(&store, &project, Some(&held_parent)).await;
    let kept = store
        .upsert_item(message(&held_parent, Status::Done, Vec::new()))
        .await
        .unwrap()
        .id;
    drop(store);
    let raw = rusqlite::Connection::open(dir.path().join("forge.sqlite3"))
        .expect("open the database beside the store");
    raw.execute_batch(include_str!("retention/hold_thread.sql"))
        .expect("make one thread's removal fail");
    raw.execute(include_str!("retention/held.sql"), [held_child.as_str()])
        .expect("hold the child thread");
    drop(raw);
    let store = Store::open(dir.path()).expect("reopen the store");

    let removed: HashSet<ThreadId> = store
        .remove_inactive_threads(now() + 60_000, HashSet::new(), 2)
        .await
        .expect("one family's failure doesn't stop retention")
        .into_iter()
        .map(|thread| thread.id)
        .collect();

    assert_eq!(removed, idle);
    assert!(store.thread(&held_parent).await.unwrap().is_some());
    assert!(store.thread(&held_child).await.unwrap().is_some());
    assert!(
        store.item(&kept).await.unwrap().is_some(),
        "the family's items are kept with it"
    );
}

#[tokio::test]
async fn fleet_badges_follow_a_peers_answers_and_removals_between_reads() {
    let (dir, store, project) = open().await;
    let kept = add_thread(&store, &project, None).await;
    let idle = add_thread(&store, &project, None).await;
    store.mark_unread(&kept).await.unwrap();
    store.mark_unread(&idle).await.unwrap();
    let before = store.activity().await.unwrap();
    assert_eq!((before.unread, before.stopped), (2, 2));

    let peer = Store::join(dir.path()).unwrap();
    let first = peer
        .upsert_item(message(&idle, Status::AwaitingUser, Vec::new()))
        .await
        .unwrap();
    let second = peer
        .upsert_item(message(&idle, Status::AwaitingUser, Vec::new()))
        .await
        .unwrap();
    let asking = store.activity().await.unwrap();
    assert_eq!((asking.questions, asking.stopped), (2, 1));

    peer.set_item_status(first.id, Status::Done).await.unwrap();
    let answered = store.activity().await.unwrap();
    assert_eq!((answered.questions, answered.stopped), (1, 1));
    peer.set_item_status(second.id, Status::Done).await.unwrap();
    peer.remove_inactive_threads(now() + 60_000, HashSet::from([kept]), 8)
        .await
        .unwrap();

    let (left, right, fresh) = tokio::join!(store.activity(), store.activity(), peer.activity());
    let remaining = left.unwrap();
    assert_eq!(
        (remaining.unread, remaining.stopped, remaining.questions),
        (1, 1, 0)
    );
    assert_eq!(remaining, right.unwrap());
    assert_eq!(remaining, fresh.unwrap());
}

#[tokio::test]
async fn fleet_badges_count_only_top_level_threads_still_visible_to_the_user() {
    let (_dir, store, project) = open().await;
    let thread = add_thread(&store, &project, None).await;
    let worker = add_thread(&store, &project, Some(&thread)).await;
    store
        .upsert_item(message(&worker, Status::AwaitingUser, Vec::new()))
        .await
        .unwrap();
    store.mark_unread(&thread).await.unwrap();
    let stopped = store.activity().await.unwrap();
    assert_eq!(
        (stopped.unread, stopped.stopped, stopped.questions),
        (1, 1, 0)
    );
    let asking = add_thread(&store, &project, None).await;
    store
        .upsert_item(message(&asking, Status::AwaitingUser, Vec::new()))
        .await
        .unwrap();
    store
        .upsert_run(run(&thread, RunStatus::Running))
        .await
        .unwrap();
    let working = store.activity().await.unwrap();
    assert_eq!(
        (working.running, working.stopped, working.questions),
        (1, 0, 1)
    );
    store
        .update_thread(
            &asking,
            artisan_api::UpdateThread {
                archived: Some(true),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(store.activity().await.unwrap().questions, 0);
    store.remove_project(&project).await.unwrap();
    assert_eq!(
        store.activity().await.unwrap(),
        artisan_api::Activity::default()
    );
}
