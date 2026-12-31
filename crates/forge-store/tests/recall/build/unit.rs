use super::StepClock;
use crate::tests::{assert_rebuilt, count, ledger_to_rebuild};
use crate::{DataLock, Environment, Pacing, RetryPace, Store};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use test_support::wait::{LIVENESS, wait_until};

const BACKLOG: usize = 200;
const READS_BEFORE_ROWS: usize = 2;
const HELD_AFTER_ROWS: usize = 8;

#[tokio::test(flavor = "multi_thread")]
async fn a_write_that_arrives_during_a_rebuild_step_waits_for_one_row_and_not_for_the_step() {
    let dir = tempfile::tempdir().expect("create the data folder");
    ledger_to_rebuild(dir.path(), BACKLOG).await;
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

    let indexed_when_written =
        tokio::spawn(count(&store, include_str!("../../lib/indexed_items.sql")));
    wait_until("the write to queue behind the held row", LIVENESS, || {
        store.inner.jobs.capacity() < store.inner.jobs.max_capacity()
    });
    open.send(()).expect("the held row waits for the gate");

    assert_eq!(
        indexed_when_written.await.expect("the write finishes"),
        i64::try_from(HELD_AFTER_ROWS + 1).expect("a small count"),
        "the step ends after the row it had begun, although its time never runs out"
    );
    assert_rebuilt(&store).await;
    assert_eq!(
        count(&store, include_str!("../../lib/indexed_items.sql")).await,
        i64::try_from(BACKLOG).expect("a small backlog")
    );
}
