use super::*;

fn live(text: &str, revision: u64) -> Envelope {
    Envelope {
        seq: None,
        live_revision: revision,
        event: Event::Live {
            thread_id: ThreadId("thread".into()),
            target: LiveTarget::Text {
                item_id: artisan_api::ItemId("item".into()),
            },
            text: text.into(),
            append: true,
            coverage: artisan_api::LiveCoverage {
                start: 0,
                total: text.len() as u64,
            },
        },
    }
}

#[tokio::test]
#[expect(
    clippy::significant_drop_tightening,
    reason = "the test holds its queue and frames until it ends"
)]
async fn byte_budget_blocks_even_when_the_entry_queue_has_space() {
    let envelope = live("abc", 1);
    let encoded = serde_json::to_string(&envelope).unwrap().len();
    let (sender, mut receiver) = mpsc::channel(64);
    let queue = Queue {
        sender,
        bytes: Arc::new(Semaphore::new(encoded)),
    };
    queue.send(envelope.clone()).await.unwrap();
    tokio::time::timeout(Duration::from_millis(10), queue.send(envelope.clone()))
        .await
        .unwrap_err();
    drop(receiver.recv().await.unwrap());
    queue.send(envelope).await.unwrap();
}

#[tokio::test]
#[expect(
    clippy::significant_drop_tightening,
    reason = "the test holds its queue and frames until it ends"
)]
async fn oversized_events_send_a_reset_without_retaining_the_large_body() {
    let (sender, mut receiver) = mpsc::channel(64);
    let queue = Queue {
        sender,
        bytes: Arc::new(Semaphore::new(QUEUE_BYTES)),
    };
    assert!(queue.send(live(&"x".repeat(QUEUE_BYTES), 1)).await.is_err());
    let frame = receiver.recv().await.unwrap();
    assert!(matches!(
        serde_json::from_str::<Envelope>(&frame.data).unwrap().event,
        Event::Reset
    ));
    assert_eq!(frame.seq, None);
    assert!(frame.data.len() < 128);
}

#[tokio::test]
async fn queued_live_deltas_covered_by_snapshot_are_not_replayed() {
    let directory = tempfile::tempdir().unwrap();
    let store = forge_store::Store::open(directory.path()).unwrap();
    let mut receiver = store.subscribe();
    store.publish_live(live("before", 0).event);
    let boundary = store.live_revision();
    let snapshot = "before";
    store.publish_live(live("after", 0).event);
    let mut rendered = snapshot.to_owned();
    let mut cursor = Cursor::after_snapshot(0, boundary, &[]);
    for _ in 0..2 {
        let envelope = receiver.recv().await.unwrap();
        if !cursor.accept(&envelope) {
            continue;
        }
        if let Event::Live { text, append, .. } = envelope.event {
            if append {
                rendered.push_str(&text);
            } else {
                rendered = text;
            }
        }
    }
    assert_eq!(rendered, "beforeafter");
}

#[tokio::test]
async fn online_revocation_closes_the_authorization_watcher_immediately() {
    let directory = tempfile::tempdir().unwrap();
    let store = forge_store::Store::open(directory.path()).unwrap();
    let device = store
        .add_device(
            "client".into(),
            forge_store::DeviceCertificate::from_der(b"certificate"),
        )
        .await
        .unwrap();
    let revocations = store.subscribe_revocations();
    let changes = store.subscribe_device_changes();
    store.revoke_device(&device).await.unwrap();
    tokio::time::timeout(
        Duration::from_millis(100),
        watch_authorization(
            &store,
            &device,
            &forge_store::DeviceCertificate::from_der(b"certificate"),
            revocations,
            changes,
        ),
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn revocation_by_another_process_closes_a_passive_watcher() {
    let directory = tempfile::tempdir().unwrap();
    let store = forge_store::Store::open(directory.path()).unwrap();
    let device = store
        .add_device(
            "client".into(),
            forge_store::DeviceCertificate::from_der(b"certificate"),
        )
        .await
        .unwrap();
    let watcher = tokio::spawn({
        let store = store.clone();
        let device = device.clone();
        let revocations = store.subscribe_revocations();
        let changes = store.subscribe_device_changes();
        async move {
            watch_authorization(
                &store,
                &device,
                &forge_store::DeviceCertificate::from_der(b"certificate"),
                revocations,
                changes,
            )
            .await;
        }
    });
    store
        .add_device(
            "another client".into(),
            forge_store::DeviceCertificate::from_der(b"another certificate"),
        )
        .await
        .unwrap();
    tokio::task::yield_now().await;
    assert!(
        !watcher.is_finished(),
        "a paired device's stream stays open"
    );
    forge_store::admin::Admin::open(directory.path())
        .unwrap()
        .revoke_device(device.as_str())
        .unwrap()
        .unwrap();
    tokio::time::timeout(Duration::from_secs(10), watcher)
        .await
        .expect("a device revoked by `ae forge devices revoke` kept receiving events")
        .unwrap();
}

async fn next_settled(receiver: &mut mpsc::Receiver<Envelope>) -> u32 {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let envelope = receiver.recv().await.expect("event stream stayed open");
            if let Event::SettledThreads { count } = envelope.event {
                return count;
            }
        }
    })
    .await
    .expect("received Event::SettledThreads in time")
}

fn settled_test_app(dir: &std::path::Path) -> (App, forge_store::Store) {
    let store = forge_store::Store::open(dir).unwrap();
    let engines = forge_engines::Engines::new(dir);
    let hub = forge_runs::Hub::new(store.clone(), engines, dir.to_path_buf());
    let browsers =
        forge_browser::Broker::new(hub.clone(), "127.0.0.1:0".parse().unwrap(), "test".into());
    let app = App {
        hub,
        forge_version: "test".into(),
        shutdown: tokio_util::sync::CancellationToken::new(),
        tasks: tokio_util::task::TaskTracker::new(),
        repositories: Arc::new(crate::repository::Repositories::new().unwrap()),
        icons: Arc::default(),
        pair_limiter: Arc::default(),
        folders: Arc::default(),
        browsers,
        updates: Arc::new(crate::update::Updates::new(crate::update::Detached)),
        settled: Arc::default(),
    };
    (app, store)
}

fn spawn_stream(
    app: &App,
    path: String,
) -> (mpsc::Receiver<Envelope>, tokio::task::JoinHandle<()>) {
    let (tx, rx) = mpsc::channel(64);
    let app = app.clone();
    let handle = tokio::spawn(async move {
        let scope = Since::from_events_path(&path).unwrap();
        drop(forward(&app, &scope, &tx).await);
    });
    (rx, handle)
}

async fn new_thread(
    store: &forge_store::Store,
    project_id: artisan_api::ProjectId,
) -> artisan_api::Thread {
    store
        .create_thread(artisan_api::CreateThread {
            id: ThreadId::new(),
            project_id,
            config: artisan_api::EngineConfig::new(artisan_api::EngineId::Claude),
            title: None,
            parent_thread_id: None,
            spawned_by: None,
        })
        .await
        .unwrap()
}

async fn bump_activity(store: &forge_store::Store, thread_id: ThreadId) {
    store
        .insert_user_message(forge_store::NewItem {
            id: artisan_api::ItemId::new(),
            thread_id,
            run_id: None,
            parent_id: None,
            native_id: None,
            status: artisan_api::Status::Done,
            kind: artisan_api::ItemKind::UserMessage {
                text: "activity bump".into(),
                images: Vec::new(),
                steer: false,
                from_agent: None,
                sender: None,
            },
        })
        .await
        .unwrap();
}

async fn expect_all_settled(receivers: &mut [mpsc::Receiver<Envelope>], expected: u32) {
    for rx in receivers {
        assert_eq!(next_settled(rx).await, expected);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn settled_count_refreshes_lazily_and_coalesces_across_concurrent_subscribers() {
    use artisan_api::{CreateProject, ProjectId, UpdateThread};

    const SUBSCRIBERS: usize = 10;

    let dir = tempfile::tempdir().unwrap();
    let (app, store) = settled_test_app(dir.path());
    let project = store
        .create_project(CreateProject {
            id: ProjectId::new(),
            path: "/work".into(),
            name: None,
        })
        .await
        .unwrap();
    let thread1 = new_thread(&store, project.id.clone()).await;

    // With a settled=false subscriber active, thread updates never query settled_threads.
    let (mut plain_rx, plain_task) = spawn_stream(&app, format!("/events?since={}", store.head()));
    store
        .settle_thread(&thread1.id, store.head())
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if matches!(plain_rx.recv().await.unwrap().event, Event::Thread { .. }) {
                break;
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(app.settled.refreshes(), 0);
    drop(plain_rx);
    plain_task.abort();

    // Connect 10 concurrent settled=true subscribers: initial connect coalesces into 1 read.
    let since = store.head();
    let (mut receivers, mut tasks) = (Vec::with_capacity(SUBSCRIBERS), Vec::new());
    for _ in 0..SUBSCRIBERS {
        let (rx, task) = spawn_stream(&app, format!("/events?since={since}&settled=true"));
        receivers.push(rx);
        tasks.push(task);
    }
    expect_all_settled(&mut receivers, 1).await;
    assert_eq!(app.settled.refreshes(), 1);

    // 1. Activity bump: count 1 -> 0, one coalesced read.
    let before = app.settled.refreshes();
    bump_activity(&store, thread1.id.clone()).await;
    expect_all_settled(&mut receivers, 0).await;
    assert_eq!(app.settled.refreshes() - before, 1);

    // 2. Re-settle: count 0 -> 1, one coalesced read.
    let before = app.settled.refreshes();
    store
        .settle_thread(&thread1.id, store.head())
        .await
        .unwrap();
    expect_all_settled(&mut receivers, 1).await;
    assert_eq!(app.settled.refreshes() - before, 1);

    // 3. Archive: count 1 -> 0, one coalesced read.
    let before = app.settled.refreshes();
    store
        .update_thread(
            &thread1.id,
            UpdateThread {
                archived: Some(true),
                ..UpdateThread::default()
            },
        )
        .await
        .unwrap();
    expect_all_settled(&mut receivers, 0).await;
    assert_eq!(app.settled.refreshes() - before, 1);

    // 4. Create + settle a second thread, then remove via retention: count 0 -> 1 -> 0.
    let thread2 = new_thread(&store, project.id.clone()).await;
    store
        .settle_thread(&thread2.id, store.head())
        .await
        .unwrap();
    expect_all_settled(&mut receivers, 1).await;
    let before = app.settled.refreshes();
    let removed = store
        .remove_inactive_threads(i64::MAX, HashSet::new(), 100)
        .await
        .unwrap();
    assert!(removed.iter().any(|thread| thread.id == thread2.id));
    expect_all_settled(&mut receivers, 0).await;
    assert!(app.settled.refreshes() - before <= removed.len());

    // Disconnect all settled=true subscribers: subsequent thread updates do not refresh.
    drop(receivers);
    for task in tasks {
        task.abort();
        drop(task.await);
    }
    let after_disconnect = app.settled.refreshes();
    let thread3 = new_thread(&store, project.id).await;
    store
        .settle_thread(&thread3.id, store.head())
        .await
        .unwrap();
    assert_eq!(app.settled.refreshes(), after_disconnect);

    // A new settled=true subscriber refreshes lazily and sees the updated count (1).
    let (mut rx, rejoin) =
        spawn_stream(&app, format!("/events?since={}&settled=true", store.head()));
    assert_eq!(next_settled(&mut rx).await, 1);
    assert_eq!(app.settled.refreshes(), after_disconnect + 1);
    drop(rx);
    rejoin.abort();
}
