use super::*;

#[test]
fn pruning_keeps_the_cutoff_in_every_forecast_window() {
    let home = tempfile::tempdir().unwrap();
    let history = History::open(&home.path().join("history.sqlite3")).unwrap();
    let cutoff = 2 * RETENTION;
    let window = forecast::Window {
        used_percent: 10.0,
        resets_at: cutoff + 168 * HOUR,
        span: 168 * HOUR,
    };
    let keys =
        [None, Some("opus"), Some("Opus")].map(|scope| WindowKey::new(UsageCadence::Week, scope));
    for engine in EngineId::ALL {
        for key in &keys {
            let readings = [cutoff - 1, cutoff, cutoff + HOUR].map(|at| KeyedReading {
                key: key.clone(),
                reading: Reading {
                    at,
                    used_percent: window.used_percent,
                    resets_at: Some(window.resets_at),
                },
            });
            history.record_readings(engine, &readings).unwrap();
        }
    }

    history.prune(cutoff + RETENTION).unwrap();
    for engine in EngineId::ALL {
        for key in &keys {
            let input = history
                .forecast_input(engine, key, window, 0, cutoff + HOUR)
                .unwrap();
            let forecast::Input::History(kept) = input else {
                panic!("weekly forecasts need usage history");
            };
            assert_eq!(
                kept.iter().map(|r| r.at).collect::<Vec<_>>(),
                [cutoff, cutoff + HOUR]
            );
        }
    }
}

#[test]
fn a_failed_checkpoint_leaves_the_whole_group_available_for_rescan() {
    let home = tempfile::tempdir().unwrap();
    let history = History::open(&home.path().join("history.sqlite3")).unwrap();
    history
        .connection()
        .execute_batch(include_str!("history/reject_checkpoint.sql"))
        .unwrap();
    let engine = EngineId::Claude;
    let logs = ["first", "refused"].map(|name| ScannedLog {
        path: name.into(),
        offset: 100,
        activity: vec![Activity {
            id: name.to_owned(),
            at: HOUR,
            model: "sonnet".into(),
            weight: 1.0,
        }],
        readings: Vec::new(),
    });
    let offsets = || {
        history
            .scanned_offsets(engine, logs.iter().map(|log| log.path.as_path()))
            .unwrap()
    };
    let error = history.record_scans(engine, &logs).unwrap_err();
    assert!(
        matches!(error,HistoryError::RecordActivity{ ref path,.. } if *path==logs[1].path),
        "{error:?}"
    );
    assert_eq!(offsets(), [0, 0]);
    assert!(history.hourly_activity(engine, None, 0).unwrap().is_empty());
    history.record_scans(engine, &logs[..1]).unwrap();
    assert_eq!(offsets(), [100, 0]);
    assert_eq!(
        history.hourly_activity(engine, None, 0).unwrap(),
        HourlyActivity::from([(1, 1.0)])
    );
}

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
            .record_scans(
                engine,
                &[ScannedLog {
                    path: home.path().join(engine.as_str()),
                    offset: 1,
                    activity: turns.into(),
                    readings: Vec::new(),
                }],
            )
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
