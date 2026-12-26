use super::*;

#[tokio::test]
async fn reconnecting_to_one_conversation_skips_terminal_output_and_other_threads() {
    let started = Arc::new(Notify::new());
    let ready = Arc::clone(&started);
    let fixture = fixture(Arc::new(move |_, io| {
        ready.notify_one();
        Box::pin(async move {
            io.cancel.cancelled().await;
            Outcome::cancelled()
        })
    }))
    .await;
    let hub = &fixture.hub;
    let mut threads = vec![fixture.thread_id.clone()];
    for _ in 1..8 {
        threads.push(second_thread(&fixture, Permissions::Full).await);
    }
    let output = "x".repeat(256 * 1024);
    for thread in &threads {
        hub.send_message(thread, message("start")).await.unwrap();
        tokio::time::timeout(test_support::wait::LIVENESS, started.notified())
            .await
            .expect("the engine is ready to produce live output");
        for target in [
            LiveTarget::Text {
                item_id: ItemId::new(),
            },
            LiveTarget::Shell {
                item_id: ItemId::new(),
            },
        ] {
            hub.publish_live(thread, target, output.clone(), false);
        }
    }

    let (revision, all) = hub.distributed_live_snapshot().await.unwrap();
    let (shown_revision, shown) = hub
        .distributed_live_snapshot_for(LivePreviews::Conversation(&fixture.thread_id))
        .await
        .unwrap();
    let (workspace_revision, workspace) = hub
        .distributed_live_snapshot_for(LivePreviews::None)
        .await
        .unwrap();
    let bytes = |events: &[Event]| {
        events
            .iter()
            .filter_map(|event| {
                if let Event::Live { text, .. } = event {
                    Some(text.len())
                } else {
                    None
                }
            })
            .sum::<usize>()
    };
    assert_eq!(bytes(&all), threads.len() * 2 * output.len());
    assert_eq!(bytes(&shown), output.len());
    assert_eq!(bytes(&workspace), 0);
    assert_eq!(shown_revision, revision);
    assert_eq!(workspace_revision, revision);
    assert!(matches!(
        shown.as_slice(),
        [Event::Live { thread_id, target: LiveTarget::Text { .. }, text, append: false, coverage }]
            if thread_id == &fixture.thread_id && text == &output && coverage.is_complete(text.len())
    ));
    for thread in &threads {
        hub.cancel(thread).await.unwrap();
        fixture.settled_of(thread).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn reconnecting_clients_receive_live_previews_in_the_same_order() {
    let started = Arc::new(Notify::new());
    let engine_started = Arc::clone(&started);
    let fixture = fixture(Arc::new(move |_, mut io| {
        let started = Arc::clone(&engine_started);
        Box::pin(async move {
            started.notify_one();
            tokio::select! {
                _ = io.inbox.recv() => Outcome::done(),
                () = io.cancel.cancelled() => Outcome::cancelled(),
            }
        })
    }))
    .await;
    fixture
        .hub
        .send_message(&fixture.thread_id, message("start"))
        .await
        .unwrap();
    tokio::time::timeout(test_support::wait::LIVENESS, started.notified())
        .await
        .expect("the engine must start before publishing its live previews");
    for _ in 0..32 {
        fixture.hub.publish_live(
            &fixture.thread_id,
            LiveTarget::Shell {
                item_id: ItemId::new(),
            },
            "output".into(),
            false,
        );
    }
    let targets: Vec<LiveTarget> = fixture
        .hub
        .live_snapshot()
        .1
        .into_iter()
        .filter_map(|event| {
            if let Event::Live { target, .. } = event {
                Some(target)
            } else {
                None
            }
        })
        .collect();
    let mut ordered = targets.clone();
    ordered.sort();
    assert_eq!(targets.len(), 32);
    assert_eq!(
        targets, ordered,
        "the same live state must reach every reconnecting client in one order"
    );
    fixture.hub.cancel(&fixture.thread_id).await.unwrap();
    fixture.settled().await;
}
