use super::StepClock;
use crate::error::AtStep as _;
use crate::{DataLock, Environment, Pacing, RecallIndex, RetryPace, Store};
use artisan_api::{
    CreateProject, CreateThread, EngineConfig, EngineId, ItemId, ItemKind, Phase, ProjectId,
    Status, ThreadId,
};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use test_support::wait::{LIVENESS, wait_until};

const BACKLOG: usize = 200;
const READS_BEFORE_ROWS: usize = 2;
const HELD_AFTER_ROWS: usize = 8;

async fn backlog(dir: &std::path::Path) {
    let store = Store::open(dir).expect("open the store");
    let project = store
        .create_project(CreateProject {
            id: ProjectId::new(),
            path: "/work/app".into(),
            name: None,
        })
        .await
        .expect("create a project");
    let thread = store
        .create_thread(CreateThread {
            id: ThreadId::new(),
            project_id: project.id,
            config: EngineConfig::new(EngineId::Claude),
            title: Some("Ledger".into()),
            parent_thread_id: None,
            spawned_by: None,
        })
        .await
        .expect("create a thread")
        .id;
    for number in 0..BACKLOG {
        store
            .upsert_item(crate::NewItem {
                id: ItemId::new(),
                thread_id: thread.clone(),
                run_id: None,
                parent_id: None,
                native_id: None,
                status: Status::Done,
                kind: ItemKind::AssistantMessage {
                    text: format!("ledger entry {number}").into(),
                    phase: Phase::Final,
                },
            })
            .await
            .expect("save a ledger entry");
    }
    drop(store);
    rusqlite::Connection::open(dir.join("forge.sqlite3"))
        .expect("open the database beside the store")
        .execute_batch(include_str!("../forget_index.sql"))
        .expect("make the next start rebuild the recall index");
}

fn indexed_items(store: &Store) -> impl Future<Output = i64> + use<> {
    let store = store.clone();
    async move {
        store
            .write(|tx| {
                tx.query_row(include_str!("../../lib/indexed_items.sql"), [], |row| {
                    row.get::<_, i64>(0)
                })
                .at("count the indexed items")
            })
            .await
            .expect("count the indexed items")
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_write_that_arrives_during_a_rebuild_step_waits_for_one_row_and_not_for_the_step() {
    let dir = tempfile::tempdir().expect("create the data folder");
    backlog(dir.path()).await;
    let (reached, reaching) = std::sync::mpsc::channel();
    let (open, opening) = std::sync::mpsc::channel::<()>();
    let gate = Mutex::new((reached, opening));
    let reads = AtomicUsize::new(0);
    let still = Instant::now();
    let clock = StepClock::new(move || {
        if reads.fetch_add(1, Ordering::SeqCst) == READS_BEFORE_ROWS + HELD_AFTER_ROWS - 1 {
            let (reached, opening) = &*gate.lock().expect("the clock never panics");
            reached.send(()).expect("the test waits for the step");
            opening
                .recv_timeout(LIVENESS)
                .expect("the test opens the gate");
        }
        still
    });
    let lock = DataLock::acquire(dir.path()).expect("hold the data folder");
    let store = Store::open_restoring_in(
        &lock,
        Environment {
            recall: Pacing {
                retry: RetryPace {
                    first: Duration::ZERO,
                    last: Duration::ZERO,
                },
                step: LIVENESS,
                clock,
            },
            ..Environment::system()
        },
    )
    .expect("Forge starts and rebuilds the recall index in the background");
    tokio::task::spawn_blocking(move || reaching.recv_timeout(LIVENESS))
        .await
        .expect("wait for the held row")
        .expect("the first step reaches the held row");

    let indexed_when_written = tokio::spawn(indexed_items(&store));
    wait_until("the write to queue behind the held row", LIVENESS, || {
        store.inner.jobs.capacity() < store.inner.jobs.max_capacity()
    });
    open.send(()).expect("the held row waits for the gate");

    assert_eq!(
        indexed_when_written.await.expect("the write finishes"),
        i64::try_from(HELD_AFTER_ROWS + 1).expect("a small count"),
        "the step ends after the row it had begun, although its time never runs out"
    );
    let mut index = store.recall_index();
    let ended = *tokio::time::timeout(
        LIVENESS,
        index.wait_for(|index| *index != RecallIndex::Building),
    )
    .await
    .expect("the rebuild ends in time")
    .expect("the rebuild reports how it ended");
    assert_eq!(ended, RecallIndex::Built);
    assert_eq!(
        indexed_items(&store).await,
        i64::try_from(BACKLOG).expect("a small backlog")
    );
}
