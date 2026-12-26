use artisan_api::{EngineId, Run, RunId, RunState, Seat, ThreadId, Usage};
use rusqlite::{Connection, params};

#[test]
fn the_stream_cursor_filters_the_existing_window_without_backfilling_from_older_runs() {
    let mut conn = Connection::open_in_memory().unwrap();
    crate::schema::migrate(
        &mut conn,
        &crate::schema::Upgrade::of(&crate::Environment::system()),
    )
    .unwrap();
    let mut save = conn
        .prepare(include_str!("../../src/sql/runs/save.sql"))
        .unwrap();
    for seq in 1..=crate::threads::LIVE_RUNS as u64 + 1 {
        let run = Run {
            id: RunId::new(),
            thread_id: ThreadId::new(),
            engine: EngineId::Claude,
            config: None,
            model: None,
            state: RunState::Running,
            usage: Usage::default(),
            session_id: None,
            seq,
            input_cutoff: 0,
            started_at: 100,
            continuation: None,
            seat: Seat::Primary,
        };
        save.execute(params![
            run.id.as_str(),
            run.thread_id.as_str(),
            seq,
            "running",
            super::to_body(&run).unwrap()
        ])
        .unwrap();
    }
    assert!(super::stream_seed(&conn, 0).unwrap().active_runs.is_empty());
    let seed = super::stream_seed(&conn, 2).unwrap();
    assert_eq!(
        seed.active_runs
            .iter()
            .map(|run| run.seq)
            .collect::<Vec<_>>(),
        [2]
    );
    let all = super::stream_seed(&conn, u64::MAX).unwrap();
    assert_eq!(all.active_runs.len(), crate::threads::LIVE_RUNS);
}
