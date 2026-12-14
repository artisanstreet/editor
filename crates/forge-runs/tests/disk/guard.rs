use super::*;
async fn fixture_on_disk(
    script: impl FnOnce(tokio::sync::watch::Receiver<u64>) -> Script,
    free: Arc<AtomicU64>,
) -> (Fixture, tokio::sync::watch::Receiver<u64>) {
    let (counted, probes) = tokio::sync::watch::channel(0);
    let harness: Arc<dyn Harness> = Arc::new(Scripted(script(probes.clone())));
    let probe = disk::Probe {
        free_space: Arc::new(move |_| {
            let available = free.load(Ordering::Relaxed);
            counted.send_modify(|probes| *probes += 1);
            Ok(available)
        }),
        every: Duration::from_millis(10),
    };
    let fixture = fixture_with_parts(
        EngineId::Claude,
        Arc::new(move |_| Arc::clone(&harness)),
        probe,
    )
    .await;
    (fixture, probes)
}

const PATHS_PER_CHECK: u64 = 2;

async fn two_more_checks(probes: &mut tokio::sync::watch::Receiver<u64>) -> bool {
    let seen = *probes.borrow_and_update();
    tokio::time::timeout(
        test_support::wait::LIVENESS,
        probes.wait_for(|probed| *probed >= seen + 2 * PATHS_PER_CHECK),
    )
    .await
    .is_ok_and(|probed| probed.is_ok())
}

async fn observed_disk(probes: &mut tokio::sync::watch::Receiver<u64>) {
    assert!(
        two_more_checks(probes).await,
        "the guard checks the disk twice more"
    );
}

const GIB: u64 = 1 << 30;

fn notices(items: &[Item]) -> Vec<String> {
    items
        .iter()
        .filter_map(|item| {
            if let ItemKind::Notice { text, .. } = &item.kind {
                text.inline().map(str::to_owned)
            } else {
                None
            }
        })
        .collect()
}

fn errors(items: &[Item]) -> Vec<String> {
    items
        .iter()
        .filter_map(|item| {
            if let ItemKind::Error { message, .. } = &item.kind {
                message.inline().map(str::to_owned)
            } else {
                None
            }
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_low_disk_tells_the_agent_once_to_free_space() {
    let free = Arc::new(AtomicU64::new(7 * GIB + GIB / 2));
    let (fixture, _probes) = fixture_on_disk(
        |probes| {
            Arc::new(move |_turn, mut io| {
                let mut probes = probes.clone();
                Box::pin(async move {
                    let Some(Input::Steer(steer)) = io.inbox.recv().await else {
                        return Outcome::failed("no steer");
                    };
                    if !two_more_checks(&mut probes).await {
                        return Outcome::failed("the guard stopped checking");
                    }
                    if io.inbox.try_recv().is_ok() {
                        return Outcome::failed("told twice");
                    }
                    io.emit(reply("m1", &steer.text)).await;
                    Outcome::done()
                })
            })
        },
        free,
    )
    .await;
    fixture
        .hub
        .send_message(&fixture.thread_id, message("build it"))
        .await
        .unwrap();
    let runs = fixture.settled().await;
    assert_eq!(runs[0].status(), RunStatus::Done, "{:?}", runs[0].error());
    let items = fixture.items().await;
    let told = texts(&items)
        .into_iter()
        .map(|(text, _)| text)
        .find(|text| text.starts_with("Disk low:"))
        .expect("the agent read the steer");
    assert!(told.contains("has 7.5 GiB free"), "{told}");
    assert!(told.contains("Never delete source, uncommitted or unmerged work"));
    assert!(items.iter().any(|item| matches!(
        item.kind,
        ItemKind::Notice {kind: artisan_api::NoticeKind::DiskLow { free_bytes }, ..} if free_bytes == 15 * GIB / 2
    ) && !item.folds_into_work()));
    let shown = notices(&items);
    assert_eq!(shown.len(), 1, "{shown:?}");
    assert!(
        shown[0].contains("7.5 GiB free") && shown[0].ends_with("below 3 GiB."),
        "{shown:?}"
    );
    assert!(
        !items.iter().any(|item| matches!(
            &item.kind,
            ItemKind::UserMessage { text, .. } if text.inline().is_some_and(|text| text.starts_with("Disk low"))
        )),
        "the steer is not shown as the user's message"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_full_disk_stops_the_run_and_says_why() {
    let free = Arc::new(AtomicU64::new(50 * GIB));
    let (fixture, mut probes) = fixture_on_disk(
        |_| {
            Arc::new(|_turn, io| {
                Box::pin(async move {
                    io.cancel.cancelled().await;
                    Outcome::cancelled()
                })
            })
        },
        Arc::clone(&free),
    )
    .await;
    fixture
        .hub
        .send_message(&fixture.thread_id, message("build it"))
        .await
        .unwrap();
    observed_disk(&mut probes).await;
    assert!(fixture.hub.is_live(&fixture.thread_id));
    free.store(2 * GIB, Ordering::Relaxed);
    let runs = fixture.settled().await;
    assert_eq!(runs[0].status(), RunStatus::Failed);
    let items = fixture.items().await;
    assert!(items.iter().any(|item| matches!(
        item.kind,
        ItemKind::Error {
            kind: artisan_api::ErrorKind::DiskFull,
            ..
        }
    )));
    let shown = errors(&items);
    assert_eq!(shown.len(), 1, "{shown:?}");
    assert!(
        shown[0].starts_with("Stopped: only 2 GiB free on "),
        "{shown:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_sent_on_a_full_disk_can_clean_it_up() {
    let free = Arc::new(AtomicU64::new(2 * GIB));
    let disk = Arc::clone(&free);
    let (fixture, _probes) = fixture_on_disk(
        |probes| {
            Arc::new(move |_turn, mut io| {
                let disk = Arc::clone(&disk);
                let mut probes = probes.clone();
                Box::pin(async move {
                    let Some(Input::Steer(_)) = io.inbox.recv().await else {
                        return Outcome::failed("no steer");
                    };
                    disk.store(40 * GIB, Ordering::Relaxed);
                    if !two_more_checks(&mut probes).await {
                        return Outcome::failed("the guard stopped checking");
                    }
                    io.emit(reply("m1", "freed 38 GiB")).await;
                    Outcome::done()
                })
            })
        },
        free,
    )
    .await;
    fixture
        .hub
        .send_message(&fixture.thread_id, message("clear the build caches"))
        .await
        .unwrap();
    let runs = fixture.settled().await;
    assert_eq!(runs[0].status(), RunStatus::Done, "{:?}", runs[0].error());
    let items = fixture.items().await;
    assert_eq!(errors(&items), <[String; 0]>::default());
    assert!(
        notices(&items)
            .iter()
            .any(|text| text.ends_with("below 1 GiB."))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_sent_on_a_full_disk_stops_if_it_keeps_filling_it() {
    let free = Arc::new(AtomicU64::new(2 * GIB));
    let (fixture, mut probes) = fixture_on_disk(
        |_| {
            Arc::new(|_turn, io| {
                Box::pin(async move {
                    io.cancel.cancelled().await;
                    Outcome::cancelled()
                })
            })
        },
        Arc::clone(&free),
    )
    .await;
    fixture
        .hub
        .send_message(&fixture.thread_id, message("build it"))
        .await
        .unwrap();
    observed_disk(&mut probes).await;
    assert!(fixture.hub.is_live(&fixture.thread_id));
    free.store(GIB / 2, Ordering::Relaxed);
    let runs = fixture.settled().await;
    assert_eq!(runs[0].status(), RunStatus::Failed);
    let shown = errors(&fixture.items().await);
    assert!(
        shown[0].starts_with("Stopped: only 0.5 GiB free on "),
        "{shown:?}"
    );
}

async fn a_run_on_a_disk_that_goes(from: u64, through: &[u64]) -> (RunStatus, Vec<String>) {
    let free = Arc::new(AtomicU64::new(from));
    let (fixture, mut probes) = fixture_on_disk(
        |_| {
            Arc::new(|_turn, io| {
                Box::pin(async move {
                    io.cancel.cancelled().await;
                    Outcome::cancelled()
                })
            })
        },
        Arc::clone(&free),
    )
    .await;
    fixture
        .hub
        .send_message(&fixture.thread_id, message("build it"))
        .await
        .unwrap();
    for &next in through {
        observed_disk(&mut probes).await;
        assert!(fixture.hub.is_live(&fixture.thread_id));
        free.store(next, Ordering::Relaxed);
    }
    let runs = tokio::time::timeout(test_support::wait::LIVENESS, fixture.settled())
        .await
        .expect("the guard stops the run");
    (runs[0].status(), errors(&fixture.items().await))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_sent_on_a_nearly_empty_disk_still_stops_before_it_runs_out() {
    let (status, shown) = a_run_on_a_disk_that_goes(GIB / 2, &[GIB / 10]).await;
    assert_eq!(status, RunStatus::Failed);
    assert!(
        shown[0].starts_with("Stopped: only 0.1 GiB free on "),
        "{shown:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_disk_that_recovered_stops_runs_at_the_normal_line_again() {
    let (status, shown) = a_run_on_a_disk_that_goes(2 * GIB, &[40 * GIB, 5 * GIB / 2]).await;
    assert_eq!(status, RunStatus::Failed);
    assert!(
        shown[0].starts_with("Stopped: only 2.5 GiB free on "),
        "{shown:?}"
    );
}
