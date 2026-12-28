use super::*;
use std::path::PathBuf;

struct FakeClaude {
    job_gate: PathBuf,
    launches: std::sync::atomic::AtomicUsize,
}

impl FakeClaude {
    fn new(job_gate: PathBuf) -> Self {
        Self {
            job_gate,
            launches: std::sync::atomic::AtomicUsize::new(0),
        }
    }
}

impl FakeClaude {
    fn dress(&self, mut turn: Turn) -> Turn {
        turn.binary = resume::fake_engine();
        turn.launch.env.extend([
            (
                "ARTISAN_FAKE".to_owned(),
                "claude-background-shell".to_owned(),
            ),
            (
                "ARTISAN_TEST_JOB_GATE".to_owned(),
                self.job_gate.display().to_string(),
            ),
            (
                "ARTISAN_TEST_LAUNCH".to_owned(),
                self.launches.fetch_add(1, Ordering::Relaxed).to_string(),
            ),
        ]);
        turn
    }
}

impl Harness for FakeClaude {
    fn run(&self, turn: Turn, io: RunIo) -> BoxFuture<'static, Outcome> {
        forge_engines::harness(EngineId::Claude).run(self.dress(turn), io)
    }

    fn resume(&self, turn: Turn, io: RunIo) -> BoxFuture<'static, Outcome> {
        forge_engines::harness(EngineId::Claude).resume(self.dress(turn), io)
    }

    fn release(&self, thread: &ThreadId, lodging: forge_engines::Lodging) {
        forge_engines::harness(EngineId::Claude).release(thread, lodging);
    }

    fn lodges(&self, thread: &ThreadId, lodging: forge_engines::Lodging) -> bool {
        forge_engines::harness(EngineId::Claude).lodges(thread, lodging)
    }
}

fn replies(items: &[Item], text: &str) -> bool {
    items.iter().any(|item| {
        matches!(&item.kind, ItemKind::AssistantMessage { text: said, phase: Phase::Final }
            if said.inline().is_some_and(|said| said == text))
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn a_background_job_ends_the_turn_and_its_report_arrives_in_a_run_of_its_own() {
    let gates = tempfile::tempdir().unwrap();
    let job_gate = gates.path().join("job");
    let gate = std::fs::File::create(&job_gate).unwrap();
    gate.lock().unwrap();
    let harness: Arc<dyn Harness> = Arc::new(FakeClaude::new(job_gate));
    let fixture =
        fixture_with_engine_harness(EngineId::Claude, Arc::new(move |_| Arc::clone(&harness)))
            .await;
    fixture
        .hub
        .send_message(&fixture.thread_id, message("render them all"))
        .await
        .unwrap();

    let runs = fixture.settled_runs().await;
    let [first] = runs.as_slice() else {
        panic!("one run answers the message, got {runs:?}");
    };
    assert_eq!(
        first.status(),
        RunStatus::Done,
        "the reply ends the turn although its job still runs"
    );
    assert!(replies(
        &fixture.items().await,
        "The render runs in the background."
    ));
    let job = fixture.by_native("bash1").await;
    assert_eq!(
        job.status,
        Status::Running,
        "the background job outlives the turn that started it"
    );
    assert!(
        fixture.thread().await.background_work,
        "the thread still shows as working while its job runs"
    );

    gate.unlock().unwrap();
    fixture
        .wait_for(|items| replies(items, "The render finished."))
        .await;
    let runs = fixture.settled_runs().await;
    let woken = runs
        .iter()
        .find(|run| run.id != first.id)
        .unwrap_or_else(|| panic!("the job's report runs in a second run, got {runs:?}"));
    assert_eq!(
        woken.continuation,
        Some(artisan_api::Continuation::Background),
        "Claude started the second turn on its own"
    );
    assert_eq!(woken.status(), RunStatus::Done);
    let job = fixture.by_native("bash1").await;
    assert_eq!(job.status, Status::Done, "the job's end is recorded");
    assert_eq!(
        job.run_id.as_ref(),
        Some(&first.id),
        "the job stays in the turn that started it"
    );
    assert!(
        !fixture.thread().await.background_work,
        "the thread stops showing as working once the job's report is in"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn stopping_or_archiving_a_parked_thread_ends_its_background_jobs() {
    for archive in [false, true] {
        let gates = tempfile::tempdir().unwrap();
        let job_gate = gates.path().join("job");
        let gate = std::fs::File::create(&job_gate).unwrap();
        gate.lock().unwrap();
        let harness: Arc<dyn Harness> = Arc::new(FakeClaude::new(job_gate));
        let fixture =
            fixture_with_engine_harness(EngineId::Claude, Arc::new(move |_| Arc::clone(&harness)))
                .await;
        fixture
            .hub
            .send_message(&fixture.thread_id, message("render them all"))
            .await
            .unwrap();
        let original = fixture.settled_runs().await;
        assert!(
            fixture.thread().await.background_work,
            "the thread shows as working while its job runs"
        );

        if archive {
            fixture
                .hub
                .update_thread(
                    &fixture.thread_id,
                    artisan_api::UpdateThread {
                        archived: Some(true),
                        ..Default::default()
                    },
                )
                .await
                .unwrap();
        } else {
            fixture.hub.cancel(&fixture.thread_id).await.unwrap();
        }

        fixture
            .wait_for(|items| items.iter().all(|item| item.status != Status::Running))
            .await;
        assert_eq!(
            fixture.by_native("bash1").await.status,
            Status::Cancelled,
            "stopping the thread ends the job it left running"
        );
        assert!(
            !fixture.thread().await.background_work,
            "the stopped thread no longer shows as working"
        );
        fixture.settled().await;
        let latest = fixture
            .hub
            .store()
            .latest_run(&fixture.thread_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            latest.id, original[0].id,
            "ending the jobs starts no run of its own"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn stopping_forge_settles_the_jobs_a_parked_session_carried() {
    let gates = tempfile::tempdir().unwrap();
    let job_gate = gates.path().join("job");
    let gate = std::fs::File::create(&job_gate).unwrap();
    gate.lock().unwrap();
    let harness: Arc<dyn Harness> = Arc::new(FakeClaude::new(job_gate));
    let fixture =
        fixture_with_engine_harness(EngineId::Claude, Arc::new(move |_| Arc::clone(&harness)))
            .await;
    fixture
        .hub
        .send_message(&fixture.thread_id, message("render them all"))
        .await
        .unwrap();
    fixture.settled().await;
    assert_eq!(
        fixture.by_native("bash1").await.status,
        Status::Running,
        "the background job outlives the turn that started it"
    );

    fixture.hub.stop(test_support::wait::LIVENESS).await;

    assert_eq!(
        fixture.by_native("bash1").await.status,
        Status::Cancelled,
        "the job ends with Forge instead of showing as running"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_wake_request_whose_session_is_gone_starts_no_run() {
    let gates = tempfile::tempdir().unwrap();
    let job_gate = gates.path().join("job");
    let gate = std::fs::File::create(&job_gate).unwrap();
    gate.lock().unwrap();
    let harness: Arc<dyn Harness> = Arc::new(FakeClaude::new(job_gate));
    let fixture =
        fixture_with_engine_harness(EngineId::Claude, Arc::new(move |_| Arc::clone(&harness)))
            .await;
    fixture
        .hub
        .send_message(&fixture.thread_id, message("render them all"))
        .await
        .unwrap();
    fixture.settled().await;
    fixture.hub.cancel(&fixture.thread_id).await.unwrap();
    fixture
        .wait_for(|items| items.iter().all(|item| item.status != Status::Running))
        .await;

    let before = fixture.settled_runs().await;

    let store = fixture.hub.store();
    store.request_wake(fixture.thread_id.clone()).await.unwrap();
    fixture.hub.resume_pending();
    test_support::wait::eventually(
        "the stale wake request to be dropped",
        test_support::wait::LIVENESS,
        || async {
            store
                .continue_request(&fixture.thread_id)
                .await
                .unwrap()
                .is_none()
        },
    )
    .await;
    let ids =
        |runs: &[artisan_api::Run]| -> Vec<_> { runs.iter().map(|run| run.id.clone()).collect() };
    assert_eq!(ids(&fixture.settled_runs().await), ids(&before));
}
