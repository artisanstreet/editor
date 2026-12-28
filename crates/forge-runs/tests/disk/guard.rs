use super::*;
async fn fixture_on_disk(
    watchers: usize,
    script: impl FnOnce(tokio::sync::watch::Receiver<u64>) -> Script,
    free: Arc<AtomicU64>,
) -> (Fixture, tokio::sync::watch::Receiver<u64>) {
    let watchers = u64::try_from(watchers).unwrap();
    let (counted, probes) = tokio::sync::watch::channel(0_u64);
    let harness: Arc<dyn Harness> = Arc::new(Scripted(script(probes.clone())));
    let probe = disk::Probe {
        free_space: Arc::new(move |_| {
            let available = free.load(Ordering::Relaxed);
            let mut initial_sample = None;
            counted.send_modify(|probes| {
                *probes += 1;
                if watchers > 1 && *probes <= watchers * PATHS_PER_CHECK {
                    initial_sample = Some(probes.next_multiple_of(watchers));
                }
            });
            if let Some(target) = initial_sample {
                test_support::wait::wait_until(
                    "each run to sample the same path before any checks the next",
                    test_support::wait::LIVENESS,
                    || *counted.borrow() >= target,
                );
            }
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

fn notices(items: &[Item]) -> Vec<u64> {
    items
        .iter()
        .filter_map(|item| {
            if let ItemKind::Notice {
                kind: artisan_api::NoticeKind::DiskLow { free_bytes },
                ..
            } = &item.kind
            {
                Some(*free_bytes)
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
        1,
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
    let runs = fixture.settled_runs().await;
    assert_eq!(runs[0].status(), RunStatus::Done, "{:?}", runs[0].error());
    let items = fixture.items().await;
    let told = texts(&items)
        .into_iter()
        .map(|(text, _)| text)
        .find(|text| text.starts_with("<artisan_editor>"))
        .expect("the agent read the steer");
    assert!(told.contains("yours is the only running thread"), "{told}");
    assert!(
        told.contains("has less than 10 GiB left (7.5 GiB free). Below 3 GiB,"),
        "{told}"
    );
    assert!(told.contains("Never delete source, uncommitted or unmerged work"));
    assert!(items.iter().any(|item| matches!(
        item.kind,
        ItemKind::Notice {kind: artisan_api::NoticeKind::DiskLow { free_bytes }, ..} if free_bytes == 15 * GIB / 2
    ) && !item.folds_into_work()));
    assert_eq!(notices(&items), [7 * GIB + GIB / 2]);
    assert!(
        !items.iter().any(|item| matches!(
            &item.kind,
            ItemKind::UserMessage { text, .. } if text.inline().is_some_and(|text| text.contains("<artisan_editor>"))
        )),
        "the steer is not shown as the user's message"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_full_disk_stops_the_run_and_says_why() {
    let free = Arc::new(AtomicU64::new(50 * GIB));
    let (fixture, mut probes) = fixture_on_disk(
        1,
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
    let runs = fixture.settled_runs().await;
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
        1,
        |probes| {
            Arc::new(move |_turn, mut io| {
                let disk = Arc::clone(&disk);
                let mut probes = probes.clone();
                Box::pin(async move {
                    let Some(Input::Steer(steer)) = io.inbox.recv().await else {
                        return Outcome::failed("no steer");
                    };
                    if !steer.text.contains("Below 1 GiB,") {
                        return Outcome::failed(steer.text);
                    }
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
    let runs = fixture.settled_runs().await;
    assert_eq!(runs[0].status(), RunStatus::Done, "{:?}", runs[0].error());
    let items = fixture.items().await;
    assert_eq!(errors(&items), <[String; 0]>::default());
    assert_eq!(notices(&items), [2 * GIB]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_sent_on_a_full_disk_stops_if_it_keeps_filling_it() {
    let free = Arc::new(AtomicU64::new(2 * GIB));
    let (fixture, mut probes) = fixture_on_disk(
        1,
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
    let runs = fixture.settled_runs().await;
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
        1,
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
    let runs = tokio::time::timeout(test_support::wait::LIVENESS, fixture.settled_runs())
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

#[derive(Clone, Copy)]
enum Reading {
    Reads,
    EndsUnread,
}

struct Crowd {
    fixture: Fixture,
    threads: Vec<ThreadId>,
    asked: tokio::sync::watch::Receiver<Vec<String>>,
    probes: tokio::sync::watch::Receiver<u64>,
    free: Arc<AtomicU64>,
}

impl Crowd {
    async fn working(threads: usize, first: Reading) -> Self {
        let free = Arc::new(AtomicU64::new(50 * GIB));
        let (asks, asked) = tokio::sync::watch::channel(Vec::new());
        let (fixture, probes) = fixture_on_disk(
            threads,
            |_| {
                Arc::new(move |_turn, mut io| {
                    let asks = asks.clone();
                    Box::pin(async move {
                        loop {
                            tokio::select! {
                                () = io.cancel.cancelled() => return Outcome::cancelled(),
                                Some(input) = io.inbox.recv() => {
                                    let Input::Steer(steer) = input else {
                                        return Outcome::failed("not a steer");
                                    };
                                    let unread = matches!(first, Reading::EndsUnread)
                                        && asks.borrow().is_empty();
                                    if !unread {
                                        io.emit(EngineEvent::InputAccepted { id: steer.id }).await;
                                    }
                                    asks.send_modify(|asks| asks.push(steer.text));
                                    if unread {
                                        return Outcome::done();
                                    }
                                }
                            }
                        }
                    })
                })
            },
            Arc::clone(&free),
        )
        .await;
        let store = fixture.hub.store();
        let first_thread = store.thread(&fixture.thread_id).await.unwrap().unwrap();
        let mut ids = vec![fixture.thread_id.clone()];
        for _ in 1..threads {
            let thread = store
                .create_thread(CreateThread {
                    id: ThreadId::new(),
                    project_id: first_thread.project_id.clone(),
                    config: first_thread.config.clone(),
                    title: None,
                    parent_thread_id: None,
                    spawned_by: None,
                })
                .await
                .unwrap();
            ids.push(thread.id);
        }
        for thread in &ids {
            fixture
                .hub
                .send_message(thread, message("build it"))
                .await
                .unwrap();
        }
        let crowd = Self {
            fixture,
            threads: ids,
            asked,
            probes,
            free,
        };
        crowd.running(threads).await;
        crowd
    }

    async fn running(&self, threads: usize) {
        test_support::wait::eventually(
            "the threads to run",
            test_support::wait::LIVENESS,
            || async move { self.fixture.hub.lock().iter().count() == threads },
        )
        .await;
    }

    async fn asked(&mut self, times: usize) {
        tokio::time::timeout(
            test_support::wait::LIVENESS,
            self.asked.wait_for(|asked| asked.len() >= times),
        )
        .await
        .expect("an agent is asked to free space")
        .expect("the agents are running");
    }

    async fn everyone_checks_again(&mut self) {
        let checks = u64::try_from(self.threads.len()).unwrap() * 2 * PATHS_PER_CHECK;
        let seen = *self.probes.borrow_and_update();
        tokio::time::timeout(
            test_support::wait::LIVENESS,
            self.probes.wait_for(|probed| *probed >= seen + checks),
        )
        .await
        .expect("the threads keep checking the disk")
        .expect("the probe is alive");
    }

    async fn cards(&self) -> usize {
        let mut cards = 0;
        for thread in &self.threads {
            cards += notices(&self.fixture.items_of(thread).await).len();
        }
        cards
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn one_of_many_running_agents_is_asked_each_time_the_disk_runs_low() {
    let mut crowd = Crowd::working(8, Reading::Reads).await;
    for time in 1..=2 {
        crowd.free.store(7 * GIB, Ordering::Relaxed);
        crowd.asked(time).await;
        crowd.everyone_checks_again().await;
        assert_eq!(crowd.asked.borrow().len(), time);
        crowd.free.store(11 * GIB, Ordering::Relaxed);
        crowd.everyone_checks_again().await;
        crowd.free.store(9 * GIB, Ordering::Relaxed);
        crowd.everyone_checks_again().await;
        assert_eq!(
            crowd.asked.borrow().len(),
            time,
            "a disk hovering around the warning line asks nobody else"
        );
        crowd.free.store(40 * GIB, Ordering::Relaxed);
        crowd.everyone_checks_again().await;
    }
    assert!(crowd.asked.borrow()[0].contains("only recipient among 8 running threads"));
    assert_eq!(crowd.cards().await, 2);
    crowd.fixture.hub.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn another_agent_is_asked_when_the_first_ends_before_reading_the_request() {
    let mut crowd = Crowd::working(3, Reading::EndsUnread).await;
    crowd.free.store(7 * GIB, Ordering::Relaxed);
    crowd.asked(2).await;
    crowd.running(2).await;
    crowd.everyone_checks_again().await;
    assert_eq!(crowd.asked.borrow().len(), 2);
    crowd.fixture.hub.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_full_disk_stops_every_running_thread() {
    let mut crowd = Crowd::working(3, Reading::Reads).await;
    crowd.everyone_checks_again().await;
    crowd.free.store(2 * GIB, Ordering::Relaxed);
    for thread in &crowd.threads {
        let runs = crowd.fixture.settled_runs_of(thread).await;
        assert_eq!(runs[0].status(), RunStatus::Failed);
        let shown = errors(&crowd.fixture.items_of(thread).await);
        assert!(
            shown[0].starts_with("Stopped: only 2 GiB free on "),
            "{shown:?}"
        );
    }
}
