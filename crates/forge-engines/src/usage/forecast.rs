use artisan_api::{ForecastBasis, ForecastLatest, Timestamp, UsageForecast};
use std::collections::BTreeMap;

pub(crate) const HOUR: i64 = 3_600_000;
const WEEK_HOURS: i64 = 168;
pub(crate) const HISTORY_WEEKS: i64 = 5;
const READING_GAP_LIMIT: i64 = 3 * HOUR;
const PACE_HALF_LIFE: f64 = 12.0 * 3_600_000.0;
const PACE_HOURS: i64 = 12;
const PACE_PRIOR_PERCENT: f64 = 0.5;
const PACE_BOUNDS: (f64, f64) = (0.25, 4.0);
const PATTERN_MIN_COVERED_HOURS: usize = 120;
const VARIANT_MIN_COVERED_HOURS: usize = 134;
const CALIBRATION_MIN_PERCENT: f64 = 1.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Reading {
    pub(crate) at: Timestamp,
    pub(crate) used_percent: f64,
    pub(crate) resets_at: Option<Timestamp>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Window {
    pub(crate) used_percent: f64,
    pub(crate) resets_at: Timestamp,
    pub(crate) span: i64,
}

impl Window {
    fn supports_pattern(self) -> bool {
        self.span >= WEEK_HOURS * HOUR
    }

    pub(crate) fn spent_or_past(self, now: Timestamp) -> bool {
        self.resets_at <= now || self.used_percent >= 100.0
    }
}

pub(crate) type HourlyActivity = BTreeMap<i64, f64>;

#[derive(Clone, Copy, Debug)]
struct Pace {
    lookback: i64,
    shortest: i64,
}

const SESSION_PACE: Pace = Pace {
    lookback: HOUR,
    shortest: HOUR / 3,
};

pub(super) enum Input {
    Predicted(UsageForecast),
    History(Vec<Reading>),
}

pub(super) fn input<E>(
    window: Window,
    mut newest: impl Iterator<Item = Result<Reading, E>>,
    now: Timestamp,
) -> Result<Input, E> {
    let mut readings = Vec::new();
    if !window.supports_pattern() {
        for row in newest.by_ref() {
            let reading = row?;
            readings.push(reading);
            if reading.at <= now - SESSION_PACE.lookback {
                break;
            }
        }
        if let Some(rate) = reading_rate(window, readings.iter().rev(), SESSION_PACE, now) {
            return Ok(Input::Predicted(project_pace(window, rate, now)));
        }
    }
    for row in newest {
        readings.push(row?);
    }
    readings.reverse();
    Ok(Input::History(readings))
}

#[must_use]
pub(crate) fn forecast(
    window: Window,
    readings: &[Reading],
    activity: &HourlyActivity,
    now: Timestamp,
) -> Option<UsageForecast> {
    if window.spent_or_past(now) {
        return None;
    }
    let remaining = 100.0 - window.used_percent;
    let series = Series::build(window, readings, activity, now);
    let pattern = window
        .supports_pattern()
        .then(|| series.profile())
        .flatten();
    match pattern {
        Some(profile) => Some(by_pattern(window, &series, &profile, remaining, now)),
        None => by_pace(window, readings, &series, now),
    }
}

fn by_pattern(
    window: Window,
    series: &Series,
    profile: &[f64; 168],
    remaining: f64,
    now: Timestamp,
) -> UsageForecast {
    let pace = series.pace(profile, now);
    let run = |rates: &[f64; 168]| simulate(rates, pace, remaining, now, window.resets_at);
    let Some(likely) = run(profile) else {
        return UsageForecast::Lasts {
            basis: ForecastBasis::Pattern,
        };
    };
    let variants: Vec<Option<Timestamp>> = series.weeks().iter().map(run).collect();
    let earliest = variants.iter().flatten().fold(likely, |a, b| a.min(*b));
    let latest = if variants.iter().any(Option::is_none) {
        ForecastLatest::MayLast
    } else {
        ForecastLatest::RunsOut(variants.iter().flatten().fold(likely, |a, b| a.max(*b)))
    };
    UsageForecast::RunsOut {
        basis: ForecastBasis::Pattern,
        likely,
        earliest,
        latest,
    }
}

fn by_pace(
    window: Window,
    readings: &[Reading],
    series: &Series,
    now: Timestamp,
) -> Option<UsageForecast> {
    let pace = if window.supports_pattern() {
        Pace {
            lookback: 6 * HOUR,
            shortest: HOUR,
        }
    } else {
        SESSION_PACE
    };
    let per_ms = reading_rate(window, readings.iter(), pace, now)
        .or_else(|| series.recent_rate(pace.lookback))?;
    Some(project_pace(window, per_ms, now))
}

fn project_pace(window: Window, per_ms: f64, now: Timestamp) -> UsageForecast {
    let remaining = 100.0 - window.used_percent;
    let runs_out = (per_ms > 0.0)
        .then(|| now + to_ms(remaining / per_ms))
        .filter(|at| *at < window.resets_at);
    match runs_out {
        Some(at) => UsageForecast::RunsOut {
            basis: ForecastBasis::Pace,
            likely: at,
            earliest: at,
            latest: ForecastLatest::RunsOut(at),
        },
        None => UsageForecast::Lasts {
            basis: ForecastBasis::Pace,
        },
    }
}

fn reading_rate<'a>(
    window: Window,
    readings: impl DoubleEndedIterator<Item = &'a Reading>,
    pace: Pace,
    now: Timestamp,
) -> Option<f64> {
    let mut current = readings
        .filter(|reading| reading.at >= now - pace.lookback && reading.at <= now)
        .filter(|reading| {
            reading
                .resets_at
                .is_some_and(|reset| reset.abs_diff(window.resets_at) < HOUR.unsigned_abs())
        });
    let first = current.next()?;
    let last = current.next_back()?;
    let elapsed = last.at - first.at;
    (elapsed >= pace.shortest)
        .then(|| (last.used_percent - first.used_percent).max(0.0) / to_f64(elapsed))
}

struct Series {
    start_hour: i64,
    now_hour: i64,
    hours: Vec<Option<f64>>,
}

impl Series {
    fn build(
        window: Window,
        readings: &[Reading],
        activity: &HourlyActivity,
        now: Timestamp,
    ) -> Self {
        let now_hour = now.div_euclid(HOUR);
        let start_hour = now_hour - HISTORY_WEEKS * WEEK_HOURS;
        let length = usize::try_from(now_hour - start_hour + 1)
            .expect("invariant: the history horizon is a positive number of hours");
        let mut hours = vec![None; length];
        let mut exhausted = vec![false; length];
        let mut measured_percent = 0.0;
        let mut measured_activity = 0.0;
        let mut shares = Vec::new();
        for interval in intervals(readings) {
            let (from, until, used) = match interval {
                Interval::Used { from, until, used } => (from, until, used),
                Interval::Exhausted { from, until } => {
                    for hour in from.div_euclid(HOUR)..=(until - 1).div_euclid(HOUR) {
                        if let Some(at) = index(start_hour, now_hour, hour) {
                            exhausted[at] = true;
                        }
                    }
                    continue;
                }
            };
            shares.clear();
            shares.extend(hourly_shares(from, until, activity));
            let active: f64 = shares.iter().map(|(_, _, weight)| weight).sum();
            if active > 0.0 {
                measured_percent += used;
                measured_activity += active;
            }
            let overlap: i64 = shares.iter().map(|(_, ms, _)| ms).sum();
            for &(hour, ms, weight) in &shares {
                let share = if active > 0.0 {
                    weight / active
                } else {
                    to_f64(ms) / to_f64(overlap)
                };
                if let Some(slot) = index(start_hour, now_hour, hour).map(|at| &mut hours[at]) {
                    *slot = Some(used.mul_add(share, slot.unwrap_or(0.0)));
                }
            }
        }
        for (slot, blocked) in hours.iter_mut().zip(&exhausted) {
            if *blocked {
                *slot = None;
            }
        }
        let percent_per_weight = calibration(measured_percent, measured_activity)
            .or_else(|| current_window_calibration(window, activity, now));
        if let (Some(scale), Some(first)) = (percent_per_weight, activity.keys().next()) {
            for hour in (*first).max(start_hour)..=now_hour {
                let at = index(start_hour, now_hour, hour)
                    .expect("invariant: the hour lies inside the history horizon");
                if hours[at].is_none() && !exhausted[at] {
                    hours[at] = Some(activity.get(&hour).copied().unwrap_or(0.0) * scale);
                }
            }
        }
        Self {
            start_hour,
            now_hour,
            hours,
        }
    }

    fn at(&self, hour: i64) -> Option<f64> {
        index(self.start_hour, self.now_hour, hour).and_then(|at| self.hours[at])
    }

    fn profile(&self) -> Option<[f64; 168]> {
        let complete = self.start_hour..self.now_hour - PACE_HOURS;
        let covered = complete
            .clone()
            .filter(|hour| self.at(*hour).is_some())
            .count();
        let first = complete.clone().find(|hour| self.at(*hour).is_some())?;
        if covered < PATTERN_MIN_COVERED_HOURS || first > self.now_hour - WEEK_HOURS {
            return None;
        }
        let mut sums = [0.0; 168];
        let mut weights = [0.0; 168];
        let mut daily_sums = [0.0; 24];
        let mut daily_weights = [0.0; 24];
        for hour in complete {
            let Some(used) = self.at(hour) else { continue };
            let weight = 0.5_f64.powf(to_f64(self.now_hour - hour) / to_f64(WEEK_HOURS));
            let (slot, daily) = (bucket(hour), bucket(hour) % 24);
            sums[slot] = used.mul_add(weight, sums[slot]);
            weights[slot] += weight;
            daily_sums[daily] = used.mul_add(weight, daily_sums[daily]);
            daily_weights[daily] += weight;
        }
        let overall = daily_sums.iter().sum::<f64>() / daily_weights.iter().sum::<f64>();
        let raw: [f64; 168] = std::array::from_fn(|slot| {
            if weights[slot] > 0.0 {
                sums[slot] / weights[slot]
            } else if daily_weights[slot % 24] > 0.0 {
                daily_sums[slot % 24] / daily_weights[slot % 24]
            } else {
                overall
            }
        });
        Some(smooth(&raw))
    }

    fn weeks(&self) -> Vec<[f64; 168]> {
        (1..=HISTORY_WEEKS)
            .filter_map(|age| {
                let hours =
                    self.now_hour - age * WEEK_HOURS..self.now_hour - (age - 1) * WEEK_HOURS;
                let covered = hours
                    .clone()
                    .filter(|hour| self.at(*hour).is_some())
                    .count();
                if covered < VARIANT_MIN_COVERED_HOURS {
                    return None;
                }
                let mut rates = [0.0; 168];
                for hour in hours {
                    rates[bucket(hour)] = self.at(hour).unwrap_or(0.0);
                }
                Some(smooth(&rates))
            })
            .collect()
    }

    fn pace(&self, profile: &[f64; 168], now: Timestamp) -> f64 {
        let elapsed = to_f64(now - self.now_hour * HOUR) / to_f64(HOUR);
        let (actual, expected) = (self.now_hour - PACE_HOURS..=self.now_hour)
            .filter_map(|hour| {
                let used = self.at(hour)?;
                let fraction = if hour == self.now_hour { elapsed } else { 1.0 };
                Some((used, profile[bucket(hour)] * fraction))
            })
            .fold((0.0, 0.0), |(a, e), (used, expected)| {
                (a + used, e + expected)
            });
        ((actual + PACE_PRIOR_PERCENT) / (expected + PACE_PRIOR_PERCENT))
            .clamp(PACE_BOUNDS.0, PACE_BOUNDS.1)
    }

    fn recent_rate(&self, lookback: i64) -> Option<f64> {
        let hours = (lookback / HOUR).max(1);
        let (used, covered) = (self.now_hour - hours..self.now_hour)
            .filter_map(|hour| self.at(hour))
            .fold((0.0, 0_i64), |(used, covered), hour| {
                (used + hour, covered + 1)
            });
        (covered > 0).then(|| used / to_f64(covered * HOUR))
    }
}

#[derive(Clone, Copy, Debug)]
enum Interval {
    Used {
        from: Timestamp,
        until: Timestamp,
        used: f64,
    },
    Exhausted {
        from: Timestamp,
        until: Timestamp,
    },
}

fn intervals(readings: &[Reading]) -> impl Iterator<Item = Interval> {
    readings.windows(2).filter_map(|pair| {
        let (before, after) = (pair[0], pair[1]);
        if after.at <= before.at || after.at - before.at > READING_GAP_LIMIT {
            return None;
        }
        let reset_between = match (before.resets_at, after.resets_at) {
            (Some(old), Some(new)) => new > old + HOUR && old < after.at,
            (None | Some(_), None) | (None, Some(_)) => false,
        };
        if reset_between {
            let reset = before
                .resets_at
                .expect("invariant: a reset between readings has an old reset time");
            let from = reset.max(before.at);
            return (from < after.at).then_some(Interval::Used {
                from,
                until: after.at,
                used: after.used_percent,
            });
        }
        Some(if before.used_percent >= 100.0 {
            Interval::Exhausted {
                from: before.at,
                until: after.at,
            }
        } else {
            Interval::Used {
                from: before.at,
                until: after.at,
                used: (after.used_percent - before.used_percent).max(0.0),
            }
        })
    })
}

fn hourly_shares(
    from: Timestamp,
    until: Timestamp,
    activity: &HourlyActivity,
) -> impl Iterator<Item = (i64, i64, f64)> {
    (from.div_euclid(HOUR)..=(until - 1).div_euclid(HOUR)).map(move |hour| {
        let overlap = until.min((hour + 1) * HOUR) - from.max(hour * HOUR);
        let weight = activity.get(&hour).copied().unwrap_or(0.0) * to_f64(overlap) / to_f64(HOUR);
        (hour, overlap, weight)
    })
}

fn calibration(percent: f64, activity: f64) -> Option<f64> {
    (percent >= CALIBRATION_MIN_PERCENT && activity > 0.0).then_some(percent / activity)
}

fn current_window_calibration(
    window: Window,
    activity: &HourlyActivity,
    now: Timestamp,
) -> Option<f64> {
    let start = window.resets_at - window.span;
    let active: f64 = activity
        .range(start.div_euclid(HOUR)..=now.div_euclid(HOUR))
        .map(|(_, weight)| weight)
        .sum();
    calibration(window.used_percent, active)
}

fn simulate(
    rates: &[f64; 168],
    pace: f64,
    remaining: f64,
    now: Timestamp,
    reset: Timestamp,
) -> Option<Timestamp> {
    let mut at = now;
    let mut spent = 0.0;
    while at < reset {
        let hour = at.div_euclid(HOUR);
        let until = ((hour + 1) * HOUR).min(reset);
        let span = until - at;
        let multiplier = (pace - 1.0).mul_add(0.5_f64.powf(to_f64(at - now) / PACE_HALF_LIFE), 1.0);
        let used = rates[bucket(hour)] * multiplier * to_f64(span) / to_f64(HOUR);
        if used > 0.0 && spent + used >= remaining {
            return Some(at + to_ms((remaining - spent) / used * to_f64(span)));
        }
        spent += used;
        at = until;
    }
    None
}

fn smooth(raw: &[f64; 168]) -> [f64; 168] {
    std::array::from_fn(|slot| {
        let before = raw[(slot + 167) % 168];
        let after = raw[(slot + 1) % 168];
        0.25_f64.mul_add(before + after, 0.5 * raw[slot])
    })
}

fn bucket(hour: i64) -> usize {
    usize::try_from(hour.rem_euclid(WEEK_HOURS)).expect("invariant: rem_euclid by 168 fits a usize")
}

fn index(start_hour: i64, now_hour: i64, hour: i64) -> Option<usize> {
    (start_hour..=now_hour).contains(&hour).then(|| {
        usize::try_from(hour - start_hour).expect("invariant: the hour is past the horizon start")
    })
}

#[expect(
    clippy::cast_precision_loss,
    reason = "usage spans are weeks of milliseconds, far inside f64's exact integer range"
)]
const fn to_f64(value: i64) -> f64 {
    value as f64
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "forecast offsets are bounded by the window span, far inside i64"
)]
fn to_ms(value: f64) -> i64 {
    value.round() as i64
}

#[cfg(test)]
#[path = "../../tests/usage/forecast.rs"]
mod tests;
