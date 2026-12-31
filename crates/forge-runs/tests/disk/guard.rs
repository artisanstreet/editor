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
        disk_of: Arc::new(disk::DiskId::holding),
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
    assert!(told.contains("7.5 GiB free"), "{told}");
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
    let shown = disk_failure(50 * GIB, &[2 * GIB]).await;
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
    let shown = disk_failure(2 * GIB, &[GIB / 2]).await;
    assert!(
        shown[0].starts_with("Stopped: only 0.5 GiB free on "),
        "{shown:?}"
    );
}

async fn disk_failure(from: u64, through: &[u64]) -> Vec<String> {
    let free = Arc::new(AtomicU64::new(from));
    let (fixture, mut probes) = fixture_on_disk(1, |_| until_cancelled(), Arc::clone(&free)).await;
    fixture.send("build it").await;
    for &next in through {
        observed_disk(&mut probes).await;
        assert!(fixture.hub.is_live(&fixture.thread_id));
        free.store(next, Ordering::Relaxed);
    }
    let runs = tokio::time::timeout(test_support::wait::LIVENESS, fixture.settled_runs())
        .await
        .expect("the guard stops the run");
    assert_eq!(runs[0].status(), RunStatus::Failed);
    let items = fixture.items().await;
    assert!(items.iter().any(|item| matches!(
        item.kind,
        ItemKind::Error {
            kind: artisan_api::ErrorKind::DiskFull,
            ..
        }
    )));
    errors(&items)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_sent_on_a_nearly_empty_disk_still_stops_before_it_runs_out() {
    let shown = disk_failure(GIB / 2, &[GIB / 10]).await;
    assert!(
        shown[0].starts_with("Stopped: only 0.1 GiB free on "),
        "{shown:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_disk_that_recovered_stops_runs_at_the_normal_line_again() {
    let shown = disk_failure(2 * GIB, &[40 * GIB, 5 * GIB / 2]).await;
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

#[cfg(unix)]
fn numbered_disk(number: u8) -> disk::DiskId {
    disk::DiskId::Device(u64::from(number))
}

#[cfg(windows)]
fn numbered_disk(number: u8) -> disk::DiskId {
    disk::DiskId(PathBuf::from(format!("disk {number}")))
}

struct TwoDisks {
    watch: disk::Watch,
    project: Arc<AtomicU64>,
    data: Arc<AtomicU64>,
    folders: [tempfile::TempDir; 2],
}

impl TwoDisks {
    fn with_free(project: u64, data: u64) -> Self {
        let folders = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
        let [project_folder, data_folder] = folders.each_ref().map(|dir| dir.path().to_path_buf());
        let (project, data) = (
            Arc::new(AtomicU64::new(project)),
            Arc::new(AtomicU64::new(data)),
        );
        let (project_free, data_free) = (Arc::clone(&project), Arc::clone(&data));
        let (measured, identified) = (project_folder.clone(), project_folder.clone());
        let probe = disk::Probe {
            free_space: Arc::new(move |path| {
                Ok(if path == measured {
                    project_free.load(Ordering::Relaxed)
                } else {
                    data_free.load(Ordering::Relaxed)
                })
            }),
            disk_of: Arc::new(move |path| Ok(numbered_disk(u8::from(path == identified)))),
            every: Duration::from_millis(10),
        };
        Self {
            watch: disk::Watch::new(probe, project_folder, data_folder),
            project,
            data,
            folders,
        }
    }

    async fn full(&mut self) -> Option<(PathBuf, u64)> {
        self.watch
            .check()
            .await
            .into_iter()
            .find_map(|finding| match finding {
                disk::Finding::Full { path, free } => Some((path, free)),
                disk::Finding::Low(_) | disk::Finding::Recovered(..) => None,
            })
    }
}

#[tokio::test]
async fn a_low_project_disk_without_forge_data_asks_for_space_and_stops_only_when_exhausted() {
    let mut disks = TwoDisks::with_free(2 * GIB, 50 * GIB);
    let folder = disks.folders[0].path().to_path_buf();
    let asked = disks
        .watch
        .check()
        .await
        .into_iter()
        .find_map(|finding| match finding {
            disk::Finding::Low(shortage) => Some(disk::steer(&shortage, 1)),
            disk::Finding::Full { .. } | disk::Finding::Recovered(..) => None,
        })
        .expect("the agent is asked to free space");
    assert!(asked.contains("Below 0.25 GiB,"), "{asked}");
    assert!(asked.contains(&folder.display().to_string()), "{asked}");
    disks.project.store(GIB / 2, Ordering::Relaxed);
    assert_eq!(disks.full().await, None);
    disks.project.store(GIB / 10, Ordering::Relaxed);
    assert_eq!(disks.full().await, Some((folder, GIB / 10)));
}

#[tokio::test]
async fn a_low_project_disk_leaves_the_stop_line_of_the_forge_disk_alone() {
    let mut disks = TwoDisks::with_free(GIB, 50 * GIB);
    let folder = disks.folders[1].path().to_path_buf();
    assert_eq!(disks.full().await, None);
    disks.data.store(5 * GIB / 2, Ordering::Relaxed);
    assert_eq!(disks.full().await, Some((folder, 5 * GIB / 2)));
}

#[cfg(target_os = "linux")]
#[test]
fn btrfs_subvolumes_mounted_from_one_disk_are_the_same_disk() {
    let mounts = "166 85 0:78 /@home /home rw,noatime - btrfs /dev/sde rw,subvol=/@home\n\
                  167 166 0:78 /@projects /home/me/projects rw,noatime shared:9 - btrfs /dev/sde rw\n\
                  168 85 8:48 / /mnt/games rw,noatime - ext4 /dev/sdd rw\n";
    let device = |mount| disk::identity::device_of_mount(mounts, mount).expect("a listed mount");
    assert_eq!(device(166), device(167));
    assert_ne!(device(166), device(168));
}

#[cfg(target_os = "macos")]
#[test]
fn apfs_volumes_in_one_container_are_the_same_disk() {
    let container = disk::identity::apfs_container;
    assert_eq!(
        container("apfs", "/dev/disk3s1s1"),
        container("apfs", "/dev/disk3s5")
    );
    assert_ne!(
        container("apfs", "/dev/disk3s5"),
        container("apfs", "/dev/disk13s5")
    );
    assert_eq!(container("exfat", "/dev/disk4s1"), None);
}
