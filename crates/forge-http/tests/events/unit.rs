use super::*;

impl EnvelopeSink for mpsc::Sender<Envelope> {
    async fn send(&self, envelope: Outgoing) -> Result<(), SinkError> {
        Self::send(self, Envelope::clone(&envelope))
            .await
            .map_err(|_unread| SinkError::Gone)
    }
}

fn live(text: &str, revision: u64) -> Envelope {
    Envelope {
        seq: None,
        live_revision: revision,
        edits: None,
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
    queue.send(envelope.clone().into()).await.unwrap();
    tokio::time::timeout(
        Duration::from_millis(10),
        queue.send(envelope.clone().into()),
    )
    .await
    .unwrap_err();
    drop(receiver.recv().await.unwrap());
    queue.send(envelope.into()).await.unwrap();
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
    queue
        .send(live(&"x".repeat(QUEUE_BYTES), 1).into())
        .await
        .expect_err("the client resets instead");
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
        if let Event::Live { text, append, .. } = &envelope.event {
            if *append {
                rendered.push_str(text);
            } else {
                rendered.clone_from(text);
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
    let app = crate::relay::tests::app_with(hub);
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

async fn send_activity_with_an_unchanged_count(
    store: &forge_store::Store,
    id: &ThreadId,
    events: &mut mpsc::Receiver<Envelope>,
) {
    for n in 1..=8 {
        bump_activity(store, id.clone()).await;
        let seq = store
            .set_setting("marker".to_owned(), n.into())
            .await
            .unwrap();
        test_support::wait::within(
            "activity and marker delivery",
            test_support::wait::LIVENESS,
            async {
                loop {
                    let event = events.recv().await.unwrap();
                    assert!(!matches!(event.event, Event::SettledThreads { .. }));
                    if event.seq == Some(seq) {
                        break;
                    }
                }
            },
        )
        .await;
    }
}

#[tokio::test]
async fn the_activity_feed_wakes_for_unread_root_threads_but_skips_their_children() {
    let directory = tempfile::tempdir().unwrap();
    let store = forge_store::Store::open(directory.path()).unwrap();
    let project = store
        .create_project(artisan_api::CreateProject {
            id: artisan_api::ProjectId::new(),
            path: "/work".into(),
            name: None,
        })
        .await
        .unwrap();
    let root = new_thread(&store, project.id).await;
    let activity = Since::from_events_path("/events?view=activity").unwrap();
    let changes = store.follow(move |event| activity.sends(event));
    let child = store
        .create_thread(artisan_api::CreateThread {
            id: ThreadId::new(),
            project_id: root.project_id,
            config: root.config,
            title: None,
            parent_thread_id: Some(root.id.clone()),
            spawned_by: None,
        })
        .await
        .unwrap();
    store.mark_unread(&child.id).await.unwrap().unwrap();
    assert_eq!(store.activity().await.unwrap().unread, 0);
    store.mark_unread(&root.id).await.unwrap().unwrap();
    let first = tokio::time::timeout(test_support::wait::LIVENESS, changes.next())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(first, Change::Event(change) if matches!(
        &change.event, Event::Thread { thread } if thread.id == root.id && thread.is_unread()
    )));
    assert_eq!(store.activity().await.unwrap().unread, 1);
}

#[tokio::test]
async fn settled_counts_skip_unsettled_activity_and_children_but_track_restored_threads() {
    use artisan_api::{CreateProject, ProjectId, UpdateThread};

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
    let thread = new_thread(&store, project.id).await;
    let (mut events, streaming) =
        spawn_stream(&app, format!("/events?since={}&settled=true", store.head()));
    assert_eq!(next_settled(&mut events).await, 0);
    let refreshes = app.settled.refreshes();
    send_activity_with_an_unchanged_count(&store, &thread.id, &mut events).await;
    assert_eq!(app.settled.refreshes() - refreshes, 0);
    store.settle_thread(&thread.id, store.head()).await.unwrap();
    assert_eq!(next_settled(&mut events).await, 1);
    for (archived, expected) in [(true, 0), (false, 1)] {
        store
            .update_thread(
                &thread.id,
                UpdateThread {
                    archived: Some(archived),
                    ..UpdateThread::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(next_settled(&mut events).await, expected);
    }
    let refreshes = app.settled.refreshes();
    let child = store
        .create_thread(artisan_api::CreateThread {
            id: ThreadId::new(),
            project_id: thread.project_id,
            config: thread.config,
            title: None,
            parent_thread_id: Some(thread.id.clone()),
            spawned_by: None,
        })
        .await
        .unwrap();
    store.settle_thread(&child.id, store.head()).await.unwrap();
    send_activity_with_an_unchanged_count(&store, &child.id, &mut events).await;
    assert_eq!(app.settled.refreshes() - refreshes, 0);
    bump_activity(&store, thread.id).await;
    assert_eq!(next_settled(&mut events).await, 0);
    streaming.abort();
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

    let since = store.head();
    let (mut receivers, mut tasks) = (Vec::with_capacity(SUBSCRIBERS), Vec::new());
    for _ in 0..SUBSCRIBERS {
        let (rx, task) = spawn_stream(&app, format!("/events?since={since}&settled=true"));
        receivers.push(rx);
        tasks.push(task);
    }
    expect_all_settled(&mut receivers, 1).await;
    assert_eq!(app.settled.refreshes(), 1);

    let before = app.settled.refreshes();
    bump_activity(&store, thread1.id.clone()).await;
    expect_all_settled(&mut receivers, 0).await;
    assert_eq!(app.settled.refreshes() - before, 1);

    let before = app.settled.refreshes();
    store
        .settle_thread(&thread1.id, store.head())
        .await
        .unwrap();
    expect_all_settled(&mut receivers, 1).await;
    assert_eq!(app.settled.refreshes() - before, 1);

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

    let (mut rx, rejoin) =
        spawn_stream(&app, format!("/events?since={}&settled=true", store.head()));
    assert_eq!(next_settled(&mut rx).await, 1);
    assert_eq!(app.settled.refreshes(), after_disconnect + 1);
    drop(rx);
    rejoin.abort();
}

#[tokio::test]
async fn every_stream_that_sends_an_event_unchanged_shares_one_encoding_of_it() {
    let directory = tempfile::tempdir().unwrap();
    let store = forge_store::Store::open(directory.path()).unwrap();
    let mut changes = store.subscribe();
    store.publish_live(live("shared", 0).event);
    let published = changes.recv().await.unwrap();
    let mut queued = Vec::new();
    for _ in 0..2 {
        let (sender, mut receiver) = mpsc::channel(1);
        let queue = Queue {
            sender,
            bytes: Arc::new(Semaphore::new(QUEUE_BYTES)),
        };
        queue
            .send(Outgoing::Shared(Arc::clone(&published)))
            .await
            .unwrap();
        queued.push(receiver.recv().await.unwrap().data);
    }
    assert!(Arc::ptr_eq(&queued[0], &queued[1]));
}

async fn next_within(receiver: &mut mpsc::Receiver<Envelope>, what: &str) -> Envelope {
    test_support::wait::within(what, test_support::wait::LIVENESS, receiver.recv())
        .await
        .expect("the stream stays open")
}

async fn until_engines_are_sent(receiver: &mut mpsc::Receiver<Envelope>) {
    let last = *artisan_api::EngineId::ALL
        .last()
        .expect("invariant: Forge knows at least one engine");
    loop {
        let envelope = next_within(receiver, "the engine statuses").await;
        if matches!(&envelope.event, Event::Engine { status, .. } if status.engine == last) {
            return;
        }
    }
}

fn setting(envelope: &Envelope) -> Option<(Seq, String, serde_json::Value)> {
    if let (Some(seq), Event::Setting { key, value }) = (envelope.seq, &envelope.event) {
        Some((seq, key.clone(), value.clone()))
    } else {
        None
    }
}

#[tokio::test]
async fn a_commit_reaches_a_stream_without_another_read_of_the_store() {
    let dir = tempfile::tempdir().unwrap();
    let (app, store) = settled_test_app(dir.path());
    let (mut receiver, streaming) = spawn_stream(&app, format!("/events?since={}", store.head()));
    until_engines_are_sent(&mut receiver).await;
    let reads = store.read_count();

    store.set_setting("theme".into(), 1.into()).await.unwrap();

    let committed = next_within(&mut receiver, "the committed setting").await;
    assert_eq!(
        setting(&committed),
        Some((store.head(), "theme".to_owned(), 1.into()))
    );
    assert_eq!(store.read_count(), reads);
    streaming.abort();
}

#[tokio::test]
async fn a_stalled_activity_reader_does_not_hold_back_other_readers_or_its_reconnection() {
    use test_support::wait::{LIVENESS, eventually, within};

    let dir = tempfile::tempdir().unwrap();
    let (app, store) = settled_test_app(dir.path());
    let project = store
        .create_project(artisan_api::CreateProject {
            id: artisan_api::ProjectId::new(),
            path: "/work".into(),
            name: None,
        })
        .await
        .unwrap();
    let thread = new_thread(&store, project.id.clone()).await;
    let path = "/events?since=0&view=activity";
    let (sender, mut stalled) = mpsc::channel(1);
    let slow = app.clone();
    let sending = tokio::spawn(async move {
        let scope = Since::from_events_path(path).unwrap();
        forward(&slow, &scope, &sender).await
    });
    next_within(&mut stalled, "the stalled reader's hello").await;
    eventually("a full activity queue", LIVENESS, || async {
        stalled.capacity() == 0
    })
    .await;

    let (mut active, reading) = spawn_stream(&app, path.into());
    next_within(&mut active, "the other reader's hello").await;
    let first = next_within(&mut active, "the initial activity").await;
    assert!(matches!(first.event, Event::Activity { activity } if activity.unread == 0));
    store.mark_unread(&thread.id).await.unwrap();
    let updated = next_within(&mut active, "the other reader's count").await;
    assert!(matches!(updated.event, Event::Activity { activity } if activity.unread == 1));
    drop(stalled);
    let disconnected = within("the stalled reader's disconnect", LIVENESS, sending)
        .await
        .unwrap();
    assert!(matches!(
        disconnected,
        Err(ForwardError::Send {
            source: SinkError::Gone,
            ..
        })
    ));
    reading.abort();

    store.remove_project(&project.id).await.unwrap();
    let (mut resumed, reconnecting) = spawn_stream(&app, path.into());
    next_within(&mut resumed, "the reconnected reader's hello").await;
    let latest = next_within(&mut resumed, "the remaining activity").await;
    assert!(matches!(latest.event, Event::Activity { activity } if activity.unread == 0));
    reconnecting.abort();
}

#[tokio::test]
async fn a_reader_that_stalls_continues_from_the_store_without_a_reset() {
    const SETTINGS: u64 = 700;
    let dir = tempfile::tempdir().unwrap();
    let (app, store) = settled_test_app(dir.path());
    let (mut receiver, streaming) = spawn_stream(&app, format!("/events?since={}", store.head()));
    until_engines_are_sent(&mut receiver).await;

    for value in 0..2_u64 {
        for number in 0..SETTINGS {
            store
                .set_setting(
                    format!("setting-{number}"),
                    (value * SETTINGS + number).into(),
                )
                .await
                .unwrap();
        }
    }
    test_support::wait::eventually(
        "a stalled reader to leave what it has yet to read in the store",
        test_support::wait::LIVENESS,
        || async { store.unread_events() == 0 },
    )
    .await;

    let mut latest = HashMap::new();
    let mut last = 0;
    while last < store.head() {
        let envelope = next_within(&mut receiver, "the rest of the settings").await;
        let (seq, key, value) = setting(&envelope).expect("nothing but settings changed");
        assert!(seq > last, "seq {seq} arrived after {last}");
        last = seq;
        latest.insert(key, value);
    }
    let expected: HashMap<_, _> = (0..SETTINGS)
        .map(|number| (format!("setting-{number}"), (SETTINGS + number).into()))
        .collect();
    assert_eq!(latest, expected);
    streaming.abort();
}

#[tokio::test]
async fn a_conversation_stream_leaves_out_live_output_it_never_draws() {
    let dir = tempfile::tempdir().unwrap();
    let (app, store) = settled_test_app(dir.path());
    let since = store.head();
    let (mut conversation, drawing) = spawn_stream(
        &app,
        format!("/events?since={since}&summary=true&thread=thread&deltas=true"),
    );
    let (mut everything, watching) = spawn_stream(&app, format!("/events?since={since}"));
    until_engines_are_sent(&mut conversation).await;
    until_engines_are_sent(&mut everything).await;

    let item_id = artisan_api::ItemId::from("item");
    let targets = [
        LiveTarget::Shell {
            item_id: item_id.clone(),
        },
        LiveTarget::Progress {
            item_id: item_id.clone(),
        },
        LiveTarget::Text { item_id },
    ];
    for target in targets.clone() {
        store.publish_live(Event::Live {
            thread_id: ThreadId("thread".into()),
            target,
            text: "output".into(),
            append: true,
            coverage: artisan_api::LiveCoverage { start: 0, total: 6 },
        });
    }

    let target = |envelope: Envelope| {
        if let Event::Live { target, .. } = envelope.event {
            Some(target)
        } else {
            None
        }
    };
    assert_eq!(
        target(next_within(&mut conversation, "the live text").await),
        Some(targets[2].clone())
    );
    for expected in targets {
        assert_eq!(
            target(next_within(&mut everything, "every live target").await),
            Some(expected)
        );
    }
    drawing.abort();
    watching.abort();
}

#[tokio::test]
async fn a_stalled_reader_is_not_reset_by_live_text_of_threads_it_does_not_show() {
    const RENAMES: u64 = 100;
    const DELTAS: u64 = 9_000;
    let dir = tempfile::tempdir().unwrap();
    let (app, store) = settled_test_app(dir.path());
    let project = store
        .create_project(artisan_api::CreateProject {
            id: artisan_api::ProjectId::new(),
            path: "/work".into(),
            name: None,
        })
        .await
        .unwrap();
    let shown = new_thread(&store, project.id.clone()).await.id;
    let busy = new_thread(&store, project.id).await.id;
    let since = store.head();
    let streams = [
        format!("/events?since={since}&view=sidebar"),
        format!("/events?since={since}&summary=true&thread={shown}&deltas=true"),
    ]
    .map(|path| spawn_stream(&app, path));

    let rename = |title: String| {
        store.update_thread(
            &shown,
            artisan_api::UpdateThread {
                title: Some(title),
                ..artisan_api::UpdateThread::default()
            },
        )
    };
    for number in 0..RENAMES {
        rename(format!("title {number}")).await.unwrap();
    }
    test_support::wait::eventually(
        "both stalled readers to leave the renames in the store",
        test_support::wait::LIVENESS,
        || async { store.unread_events() == 0 },
    )
    .await;
    for total in 1..=DELTAS {
        store.publish_live(Event::Live {
            thread_id: busy.clone(),
            target: LiveTarget::Text {
                item_id: artisan_api::ItemId::from("item"),
            },
            text: "x".into(),
            append: true,
            coverage: artisan_api::LiveCoverage { start: 0, total },
        });
    }
    rename("last title".into()).await.unwrap();

    for (mut receiver, streaming) in streams {
        loop {
            let envelope = next_within(&mut receiver, "the thread's last title").await;
            assert!(
                !matches!(envelope.event, Event::Reset | Event::Live { .. }),
                "{envelope:?}"
            );
            if matches!(&envelope.event, Event::Thread { thread } if thread.title.as_deref() == Some("last title"))
            {
                assert_eq!(envelope.seq, Some(store.head()));
                break;
            }
        }
        streaming.abort();
    }
}
