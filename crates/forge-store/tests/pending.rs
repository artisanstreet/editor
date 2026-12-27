use artisan_api::{
    BlobHash, CreateProject, CreateThread, EngineConfig, EngineId, ItemId, ProjectId, RunId,
    SendMessage, ThreadId,
};
use forge_store::{Acceptance, Delivered, InputFailure, SendRejected, Store};

#[expect(
    clippy::unwrap_used,
    reason = "test helper; a failure fails the calling test"
)]
async fn thread(store: &Store) -> ThreadId {
    let project = store
        .create_project(CreateProject {
            id: ProjectId::new(),
            path: "/work".into(),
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
fn message(text: String, images: Vec<BlobHash>) -> SendMessage {
    SendMessage {
        id: ItemId::new(),
        text,
        images,
        config: None,
        draft: None,
        steer: artisan_api::Steer::Queue,
    }
}
#[tokio::test]
async fn a_bounded_input_batch_attempts_only_the_inputs_it_loaded() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let thread = thread(&store).await;
    let mut last = 0;
    for _ in 0..40 {
        last = store
            .send_message(
                thread.clone(),
                message("queued".into(), Vec::new()),
                Acceptance::default(),
            )
            .await
            .unwrap()
            .0
            .seq;
    }
    let commits = store.commits();
    store
        .accept_inputs(thread.clone(), RunId::new(), Vec::new(), Delivered::Initial)
        .await
        .unwrap();
    assert_eq!(store.commits(), commits);
    let pending = store.pending_inputs(&thread).await.unwrap();
    assert_eq!(pending.items.len(), 32);
    assert_eq!(pending.cutoff, pending.items.last().unwrap().seq);
    assert!(pending.cutoff < last);
    let ids = pending.items.iter().map(|item| item.id.clone()).collect();
    store
        .accept_inputs(thread.clone(), RunId::new(), ids, Delivered::Initial)
        .await
        .unwrap();
    let rest = store.pending_inputs(&thread).await.unwrap();
    assert_eq!(rest.items.len(), 8);
    assert_eq!(rest.cutoff, last);
}
#[tokio::test]
async fn a_late_acceptance_keeps_the_first_delivery_and_ignores_missing_inputs() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let thread = thread(&store).await;
    let input = message("still waiting".into(), Vec::new());
    let id = input.id.clone();
    store
        .send_message(thread.clone(), input, Acceptance::default())
        .await
        .unwrap();
    let run = RunId::new();
    store
        .accept_inputs(
            thread.clone(),
            run.clone(),
            vec![ItemId::new(), id.clone(), id.clone()],
            Delivered::Steer,
        )
        .await
        .unwrap();
    let accepted = store.item(&id).await.unwrap().unwrap();
    assert_eq!(accepted.run_id.as_ref(), Some(&run));
    assert!(matches!(
        accepted.kind,
        artisan_api::ItemKind::UserMessage { steer: true, .. }
    ));
    store
        .accept_inputs(thread, RunId::new(), vec![id.clone()], Delivered::Initial)
        .await
        .unwrap();
    assert_eq!(store.item(&id).await.unwrap(), Some(accepted));
}

#[tokio::test]
async fn byte_budget_preserves_one_oversized_message_without_truncation() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let thread = thread(&store).await;
    let text = "x".repeat(5 * 1024 * 1024);
    let first = store
        .send_message(
            thread.clone(),
            message(text.clone(), Vec::new()),
            Acceptance::default(),
        )
        .await
        .unwrap()
        .0;
    let later = store
        .send_message(
            thread.clone(),
            message("tail".into(), Vec::new()),
            Acceptance::default(),
        )
        .await
        .unwrap()
        .0;
    let pending = store.pending_inputs(&thread).await.unwrap();
    assert_eq!(pending.items.len(), 1);
    assert_eq!(pending.items[0], first);
    assert_eq!(pending.cutoff, first.seq);
    store
        .accept_inputs(
            thread.clone(),
            RunId::new(),
            vec![first.id],
            Delivered::Initial,
        )
        .await
        .unwrap();
    assert_eq!(store.pending_inputs(&thread).await.unwrap().items, [later]);
}
#[tokio::test]
async fn input_admission_rejects_resource_excess_before_any_write() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    let dir = tempfile::tempdir().unwrap();
    let writes = Arc::new(AtomicUsize::new(0));
    let connections = forge_store::Connections::new({
        let writes = Arc::clone(&writes);
        move |path| {
            let mut conn = rusqlite::Connection::open(path)?;
            let writes = Arc::clone(&writes);
            conn.update_hook(Some(move |_, _: &str, table: &str, _| {
                if table == "content" {
                    writes.fetch_add(1, Ordering::SeqCst);
                }
            }))?;
            Ok(conn)
        }
    });
    let store = Store::open_in(
        dir.path(),
        forge_store::Environment {
            connections,
            ..forge_store::Environment::system()
        },
    )
    .unwrap();
    let thread = thread(&store).await;
    let head = store.head();
    let before = writes.load(Ordering::SeqCst);
    let too_large = store
        .send_message(
            thread.clone(),
            message("x".repeat(32 * 1024 * 1024 + 1), Vec::new()),
            Acceptance::default(),
        )
        .await
        .unwrap_err();
    assert!(matches!(
        *too_large.cause,
        InputFailure::Rejected(SendRejected::TextTooLarge { .. })
    ));
    assert_eq!(store.head(), head);
    let hash = BlobHash("a".repeat(64));
    let missing = store
        .send_message(
            thread.clone(),
            message("x".repeat(65_536), vec![hash.clone()]),
            Acceptance::default(),
        )
        .await
        .unwrap_err();
    assert!(matches!(
        *missing.cause,
        InputFailure::Rejected(SendRejected::MissingBlob(_))
    ));
    assert_eq!(store.head(), head);
    let count = store
        .send_message(
            thread.clone(),
            message("too many".into(), vec![hash; 129]),
            Acceptance::default(),
        )
        .await
        .unwrap_err();
    assert!(matches!(
        *count.cause,
        InputFailure::Rejected(SendRejected::TooManyImages { count: 129 })
    ));
    assert_eq!(store.head(), head);
    let mut hashes = Vec::new();
    for n in 0..5 {
        let hash = BlobHash(format!("{n:064x}"));
        let path = dir
            .path()
            .join("blobs")
            .join(hash.as_str().split_at(2).0)
            .join(hash.as_str())
            .with_extension("webp");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::File::create(path)
            .unwrap()
            .set_len(32 * 1024 * 1024)
            .unwrap();
        hashes.push(hash);
    }
    let total = store
        .send_message(
            thread,
            message("too much image data".into(), hashes),
            Acceptance::default(),
        )
        .await
        .unwrap_err();
    assert!(matches!(
        *total.cause,
        InputFailure::Rejected(SendRejected::ImagesTooLarge { .. })
    ));
    assert_eq!(store.head(), head);
    assert_eq!(writes.load(Ordering::SeqCst), before);
}

#[tokio::test]
async fn a_large_message_retry_must_match_the_original_text_and_images() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let thread = thread(&store).await;
    let send = |input| store.send_message(thread.clone(), input, Acceptance::default());
    let original = message("ä".repeat(16_384), Vec::new());
    let (saved, created, _) = send(original.clone()).await.unwrap();
    assert!(created);
    let head = store.head();
    let mut changed = original.clone();
    changed.text.replace_range(..2, "ö");
    let mut attached = original.clone();
    attached.images.push(BlobHash("a".repeat(64)));
    for input in [changed, attached] {
        let error = send(input).await.unwrap_err();
        assert!(
            matches!(*error.cause, InputFailure::Rejected(SendRejected::IdConflict(id)) if id==original.id)
        );
    }
    let (replayed, created, _) = send(original).await.unwrap();
    assert!(!created);
    assert_eq!(replayed, saved);
    assert_eq!(store.head(), head);
}

#[tokio::test]
async fn message_ids_are_global_but_a_missing_destination_is_reported_first() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let first = thread(&store).await;
    let other = thread(&store).await;
    let missing = ThreadId::new();
    let input = message("same text".into(), Vec::new());
    let send = |destination| store.send_message(destination, input.clone(), Acceptance::default());
    let (saved, _, _) = send(first).await.unwrap();
    let head = store.head();
    let conflict = send(other).await.unwrap_err();
    assert!(matches!(
        *conflict.cause,
        InputFailure::Rejected(SendRejected::IdConflict(id)) if id == input.id
    ));
    let absent = send(missing.clone()).await.unwrap_err();
    assert!(matches!(
        *absent.cause,
        InputFailure::Rejected(SendRejected::ThreadNotFound(id)) if id == missing
    ));
    assert_eq!(store.item(&input.id).await.unwrap(), Some(saved));
    assert_eq!(store.head(), head);
}

#[tokio::test]
async fn initial_batch_image_metadata_budget_applies_across_messages() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let thread = thread(&store).await;
    let mut last = 0;
    for n in 0..5 {
        let hash = BlobHash(format!("{n:064x}"));
        let path = dir
            .path()
            .join("blobs")
            .join(hash.as_str().split_at(2).0)
            .join(hash.as_str())
            .with_extension("webp");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::File::create(path)
            .unwrap()
            .set_len(32 * 1024 * 1024)
            .unwrap();
        last = store
            .send_message(
                thread.clone(),
                message(format!("image-{n}"), vec![hash]),
                Acceptance::default(),
            )
            .await
            .unwrap()
            .0
            .seq;
    }
    let pending = store.pending_inputs(&thread).await.unwrap();
    assert_eq!(pending.items.len(), 4);
    assert_eq!(pending.cutoff, pending.items.last().unwrap().seq);
    assert!(pending.cutoff < last);
    store
        .accept_inputs(
            thread.clone(),
            RunId::new(),
            pending.items.into_iter().map(|item| item.id).collect(),
            Delivered::Initial,
        )
        .await
        .unwrap();
    assert_eq!(store.pending_inputs(&thread).await.unwrap().items.len(), 1);
    let hash = BlobHash("f".repeat(64));
    let path = dir
        .path()
        .join("blobs/ff")
        .join(hash.as_str())
        .with_extension("webp");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::File::create(path)
        .unwrap()
        .set_len(32 * 1024 * 1024 + 1)
        .unwrap();
    let error = store
        .send_message(
            thread,
            message("invalid oversized blob".into(), vec![hash]),
            Acceptance::default(),
        )
        .await
        .unwrap_err();
    assert!(matches!(
        *error.cause,
        InputFailure::Rejected(SendRejected::ImageTooLarge { .. })
    ));
}
