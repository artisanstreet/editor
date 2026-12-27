use super::*;

#[test]
fn pruning_keeps_activity_at_the_cutoff_for_every_engine() {
    let home = tempfile::tempdir().unwrap();
    let history = History::open(&home.path().join("history.sqlite3")).unwrap();
    let cutoff = 2 * RETENTION;
    for engine in EngineId::ALL {
        let turns = [cutoff - 1, cutoff, cutoff + HOUR].map(|at| Activity {
            id: at.to_string(),
            at,
            model: "model".into(),
            weight: 1.0,
        });
        history
            .record_scan(engine, &home.path().join(engine.as_str()), 1, &turns, &[])
            .unwrap();
    }

    history.prune(cutoff + RETENTION).unwrap();
    for engine in EngineId::ALL {
        let kept = history.hourly_activity(engine, None, 0).unwrap();
        assert_eq!(
            kept,
            HourlyActivity::from([(cutoff / HOUR, 1.0), (cutoff / HOUR + 1, 1.0)])
        );
    }
}
