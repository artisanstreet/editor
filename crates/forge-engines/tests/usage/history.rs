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
