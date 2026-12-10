use super::{HOUR, HourlyActivity, Reading, Window, forecast};
use artisan_api::{ForecastBasis, ForecastLatest, Timestamp, UsageForecast};

const WEEK: i64 = 168 * HOUR;
const NOW: Timestamp = 20_000 * WEEK + 12 * HOUR;

fn daytime(hour: i64, rate: f64) -> f64 {
    if (9..21).contains(&hour.rem_euclid(24)) {
        rate
    } else {
        0.0
    }
}

fn readings(reset: Timestamp, rate: impl Fn(i64) -> f64) -> Vec<Reading> {
    let mut period = reset - 5 * WEEK;
    let mut used = 0.0_f64;
    let mut out = Vec::new();
    let mut at = reset - 6 * WEEK;
    while at <= NOW {
        if at >= period {
            used = 0.0;
            period += WEEK;
        }
        out.push(Reading {
            at,
            used_percent: used.min(100.0),
            resets_at: Some(period),
        });
        used += rate(at.div_euclid(HOUR));
        at += HOUR;
    }
    out
}

fn week(used_percent: f64, resets_at: Timestamp) -> Window {
    Window {
        used_percent,
        resets_at,
        span: WEEK,
    }
}

fn runs_out(
    forecast: Option<UsageForecast>,
) -> (ForecastBasis, Timestamp, Timestamp, ForecastLatest) {
    match forecast {
        Some(UsageForecast::RunsOut {
            basis,
            likely,
            earliest,
            latest,
        }) => (basis, likely, earliest, latest),
        other => panic!("expected a run-out forecast, got {other:?}"),
    }
}

#[test]
fn a_burst_after_a_quiet_start_runs_out_far_sooner_than_the_window_average() {
    let started = NOW - 37 * HOUR;
    let reset = started + WEEK;
    let history = readings(reset, |hour| {
        if hour * HOUR >= NOW - 14 * HOUR {
            29.0 / 14.0
        } else if hour * HOUR >= started {
            0.0
        } else {
            daytime(hour, 1.5)
        }
    });
    let used = history
        .last()
        .expect("the history has a reading now")
        .used_percent;
    assert!((used - 29.0).abs() < 0.01, "the burst used 29%, got {used}");
    let window_average = started + 37 * HOUR * 100 / 29;

    let (basis, likely, earliest, latest) = runs_out(forecast(
        week(used, reset),
        &history,
        &HourlyActivity::new(),
        NOW,
    ));

    assert_eq!(basis, ForecastBasis::Pattern);
    assert!(
        likely > NOW + 12 * HOUR && likely < NOW + 48 * HOUR,
        "a heavy user mid-burst runs out within two days, got {}h from now (the window average said {}h)",
        (likely - NOW) / HOUR,
        (window_average - NOW) / HOUR,
    );
    assert!(
        likely < window_average,
        "the forecast beats the window average"
    );
    assert!(
        earliest <= likely,
        "the earliest run-out is no later than the likely one"
    );
    assert!(
        matches!(latest, ForecastLatest::RunsOut(at) if at >= likely),
        "every past week ran out too, so the latest is a time: {latest:?}"
    );
}

#[test]
fn usage_runs_out_during_the_hours_the_user_works() {
    let started = NOW - 37 * HOUR;
    let reset = started + WEEK;
    let history = readings(reset, |hour| {
        if hour * HOUR >= started {
            daytime(hour, 3.0)
        } else {
            daytime(hour, 1.5)
        }
    });
    let used = history
        .last()
        .expect("the history has a reading now")
        .used_percent;

    let (_, likely, _, _) = runs_out(forecast(
        week(used, reset),
        &history,
        &HourlyActivity::new(),
        NOW,
    ));

    let hour_of_day = likely.div_euclid(HOUR).rem_euclid(24);
    assert!(
        (8..=21).contains(&hour_of_day),
        "nobody runs out at night when they never work at night, got {hour_of_day}:00"
    );
}

#[test]
fn a_light_week_lasts_until_the_reset() {
    let started = NOW - 37 * HOUR;
    let reset = started + WEEK;
    let history = readings(reset, |hour| daytime(hour, 0.5));
    let used = history
        .last()
        .expect("the history has a reading now")
        .used_percent;

    assert_eq!(
        forecast(week(used, reset), &history, &HourlyActivity::new(), NOW),
        Some(UsageForecast::Lasts {
            basis: ForecastBasis::Pattern
        })
    );
}

#[test]
fn a_week_off_in_the_history_means_the_limit_may_last() {
    let started = NOW - 37 * HOUR;
    let reset = started + WEEK;
    let holiday = (NOW - 3 * WEEK)..(NOW - 2 * WEEK);
    let history = readings(reset, |hour| {
        if holiday.contains(&(hour * HOUR)) {
            0.0
        } else {
            daytime(hour, 1.5)
        }
    });
    let used = history
        .last()
        .expect("the history has a reading now")
        .used_percent;

    let (_, likely, earliest, latest) = runs_out(forecast(
        week(used, reset),
        &history,
        &HourlyActivity::new(),
        NOW,
    ));

    assert!(
        earliest <= likely,
        "the range starts at or before the likely time"
    );
    assert_eq!(latest, ForecastLatest::MayLast);
}

#[test]
fn without_a_week_of_history_the_forecast_follows_the_current_pace() {
    let reset = NOW + 5 * 24 * HOUR;
    let history: Vec<Reading> = [(3, 21.0), (2, 24.0), (1, 27.0), (0, 30.0)]
        .into_iter()
        .map(|(hours_ago, used_percent)| Reading {
            at: NOW - hours_ago * HOUR,
            used_percent,
            resets_at: Some(reset),
        })
        .collect();

    let (basis, likely, earliest, latest) = runs_out(forecast(
        week(30.0, reset),
        &history,
        &HourlyActivity::new(),
        NOW,
    ));

    let expected = NOW + 70 * HOUR / 3;
    assert_eq!(basis, ForecastBasis::Pace);
    assert!(
        (likely - expected).abs() < 60_000,
        "3% an hour leaves 70% for 23h20m"
    );
    assert_eq!(
        (earliest, latest),
        (likely, ForecastLatest::RunsOut(likely))
    );
}

#[test]
fn a_single_reading_is_not_enough_to_forecast() {
    let reset = NOW + 5 * 24 * HOUR;
    let history = [Reading {
        at: NOW,
        used_percent: 30.0,
        resets_at: Some(reset),
    }];

    assert_eq!(
        forecast(week(30.0, reset), &history, &HourlyActivity::new(), NOW),
        None
    );
}

#[test]
fn engine_logs_alone_give_a_pattern_forecast_on_the_first_day() {
    let started = NOW - 37 * HOUR;
    let reset = started + WEEK;
    let activity: HourlyActivity = (NOW.div_euclid(HOUR) - 4 * 168..NOW.div_euclid(HOUR))
        .filter_map(|hour| {
            let weight = if hour * HOUR >= NOW - 14 * HOUR {
                2.0
            } else if hour * HOUR >= started {
                0.0
            } else {
                daytime(hour, 1.0)
            };
            (weight > 0.0).then_some((hour, weight))
        })
        .collect();
    let history = [Reading {
        at: NOW,
        used_percent: 29.0,
        resets_at: Some(reset),
    }];

    let (basis, likely, _, _) = runs_out(forecast(week(29.0, reset), &history, &activity, NOW));

    assert_eq!(basis, ForecastBasis::Pattern);
    assert!(
        likely < reset,
        "the calibrated logs run out before the reset"
    );
}

#[test]
fn a_spent_or_past_window_has_no_forecast() {
    let history = readings(NOW + 3 * 24 * HOUR, |hour| daytime(hour, 1.5));
    assert_eq!(
        forecast(
            week(100.0, NOW + HOUR),
            &history,
            &HourlyActivity::new(),
            NOW
        ),
        None
    );
    assert_eq!(
        forecast(
            week(40.0, NOW - HOUR),
            &history,
            &HourlyActivity::new(),
            NOW
        ),
        None
    );
}
