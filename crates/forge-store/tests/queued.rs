use artisan_api::{
    CreateProject, CreateThread, EngineConfig, EngineId, ItemId, ItemKind, ProjectId, Run, RunId,
    RunOutcome, RunState, SendMessage, Steer, ThreadId, Usage, now,
};
use forge_store::{Delivered, InputFailure, Queueing, SendRejected, Settlement, Store};

struct Working {
    _dir: tempfile::TempDir,
    store: Store,
    thread: ThreadId,
}

#[expect(
    clippy::unwrap_used,
    reason = "test helper; a failure fails the calling test"
)]
async fn working() -> Working {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let project = store
        .create_project(CreateProject {
            id: ProjectId::new(),
            path: "/work".into(),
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
    Working {
        _dir: dir,
        store,
        thread,
    }
}

fn message(text: &str) -> SendMessage {
    SendMessage {
        id: ItemId::new(),
        text: text.into(),
        images: Vec::new(),
        config: None,
        draft: None,
        steer: Steer::Queue,
    }
}

#[expect(
    clippy::unwrap_used,
    reason = "test helper; a failure fails the calling test"
)]
impl Working {
    async fn begin(&self) -> Run {
        let pending = self.store.pending_inputs(&self.thread).await.unwrap();
        let config = EngineConfig::new(EngineId::Claude);
        let run = self
            .store
            .begin_run(Run {
                id: RunId::new(),
                thread_id: self.thread.clone(),
                config: Some(config),
                engine: EngineId::Claude,
                model: None,
                state: RunState::Running,
                usage: Usage::default(),
                session_id: None,
                seq: 0,
                input_cutoff: pending.cutoff,
                started_at: now(),
                continuation: None,
                seat: artisan_api::Seat::Primary,
            })
            .await
            .unwrap();
        let ids = pending.items.into_iter().map(|item| item.id).collect();
        self.store
            .accept_inputs(self.thread.clone(), run.id.clone(), ids, Delivered::Initial)
            .await
            .unwrap();
        run
    }

    async fn end(&self, mut run: Run, outcome: RunOutcome) {
        run.finish(outcome, None, now()).unwrap();
        self.store
            .settle_run(Settlement {
                run,
                open: Vec::new(),
                attempted: Vec::new(),
                park: None,
                note: None,
                background_work: false,
            })
            .await
            .unwrap();
    }

    async fn queue(&self, message: SendMessage) -> Queueing {
        self.store
            .queue_message(self.thread.clone(), message)
            .await
            .unwrap()
    }

    async fn queued(&self) -> Vec<String> {
        let thread = self.store.thread(&self.thread).await.unwrap().unwrap();
        thread
            .queued
            .into_iter()
            .map(|message| message.preview)
            .collect()
    }

    async fn pending(&self) -> Vec<String> {
        let pending = self.store.pending_inputs(&self.thread).await.unwrap();
        pending
            .items
            .into_iter()
            .map(|item| {
                let ItemKind::UserMessage { text, .. } = item.kind else {
                    panic!("input {} is not a message", item.id)
                };
                text.inline().unwrap().to_owned()
            })
            .collect()
    }
}

#[tokio::test]
async fn each_finished_turn_sends_the_next_queued_message() {
    let world = working().await;
    let run = world.begin().await;
    world.queue(message("first")).await;
    world.queue(message("second\n  line")).await;
    assert_eq!(world.queued().await, ["first", "second line"]);
    assert!(world.pending().await.is_empty(), "nothing goes out early");

    world.end(run, RunOutcome::Done).await;
    assert_eq!(world.pending().await, ["first"]);
    assert_eq!(world.queued().await, ["second line"]);

    let run = world.begin().await;
    world.end(run, RunOutcome::Done).await;
    assert_eq!(world.pending().await, ["second\n  line"]);
    assert!(world.queued().await.is_empty());
}

#[tokio::test]
async fn a_stopped_turn_holds_the_queue_until_a_turn_finishes() {
    let world = working().await;
    for outcome in [RunOutcome::Cancelled, RunOutcome::Failed] {
        let run = world.begin().await;
        if world.queued().await.is_empty() {
            world.queue(message("later")).await;
        }
        world.end(run, outcome).await;
        assert!(world.pending().await.is_empty(), "{outcome:?}");
        assert_eq!(world.queued().await, ["later"], "{outcome:?}");
    }
    let run = world.begin().await;
    world.end(run, RunOutcome::Done).await;
    assert_eq!(world.pending().await, ["later"]);
}

#[tokio::test]
async fn a_message_that_missed_the_turn_goes_before_the_queue() {
    let world = working().await;
    let run = world.begin().await;
    world.queue(message("later")).await;
    world
        .store
        .send_message(
            world.thread.clone(),
            message("steer"),
            forge_store::Acceptance::default(),
        )
        .await
        .unwrap();
    world.end(run, RunOutcome::Done).await;
    assert_eq!(world.pending().await, ["steer"]);
    assert_eq!(world.queued().await, ["later"]);
}

#[tokio::test]
async fn an_idle_thread_sends_at_once_and_a_retry_never_doubles_a_message() {
    let world = working().await;
    let sent = message("now");
    assert!(matches!(
        world.queue(sent.clone()).await,
        Queueing::Sent { created: true, .. }
    ));
    let run = world.begin().await;
    let later = message("later");
    let waiting = world.queue(later.clone()).await;
    assert_eq!(world.queue(later.clone()).await, waiting);
    assert_eq!(world.queued().await, ["later"]);
    world.end(run, RunOutcome::Done).await;
    assert!(matches!(
        world.queue(later).await,
        Queueing::Sent { created: false, .. }
    ));
    assert_eq!(world.pending().await, ["later"]);
}

#[tokio::test]
async fn a_queued_message_is_released_or_removed_only_once() {
    let world = working().await;
    let _run = world.begin().await;
    let (released, removed) = (message("released"), message("removed"));
    world.queue(released.clone()).await;
    world.queue(removed.clone()).await;
    let store = &world.store;
    store
        .release_queued(world.thread.clone(), released.id.clone())
        .await
        .unwrap();
    store
        .remove_queued(world.thread.clone(), removed.id.clone())
        .await
        .unwrap();
    assert_eq!(world.pending().await, ["released"]);
    assert!(world.queued().await.is_empty());
    let again = store
        .release_queued(world.thread.clone(), released.id)
        .await
        .unwrap_err();
    assert!(matches!(
        *again.cause,
        InputFailure::Rejected(SendRejected::NotQueued(_))
    ));
    let again = store
        .remove_queued(world.thread.clone(), removed.id)
        .await
        .unwrap_err();
    assert!(matches!(
        *again.cause,
        InputFailure::Rejected(SendRejected::NotQueued(_))
    ));
}

#[tokio::test]
async fn a_queued_message_keeps_its_images_until_it_is_removed() {
    use std::time::{Duration, SystemTime};
    let world = working().await;
    let _run = world.begin().await;
    let image = webp::Encoder::from_rgb(&[4, 4, 4], 1, 1)
        .encode_lossless()
        .to_vec();
    let hash = world.store.put_blob(image).await.unwrap().hash;
    std::fs::File::options()
        .write(true)
        .open(world.store.blob_path(&hash).unwrap())
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_hours(2))
        .unwrap();
    let message = SendMessage {
        images: vec![hash.clone()],
        ..message("look")
    };
    world.queue(message.clone()).await;
    world.store.gc_blobs().await.unwrap();
    assert!(world.store.blob_path(&hash).is_some());
    world
        .store
        .remove_queued(world.thread.clone(), message.id)
        .await
        .unwrap();
    world.store.gc_blobs().await.unwrap();
    assert!(world.store.blob_path(&hash).is_none());
}
