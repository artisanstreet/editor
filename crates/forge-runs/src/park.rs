use crate::Hub;
use artisan_api::{Continuation, Run, Timestamp, UsageLimits};
use forge_engines::credentials::Stored;
use forge_engines::pool::schedule::{Activity, Binding, Decision, decide};
use forge_engines::{Outcome, Retry};
use forge_store::{CONTINUE_AFTER_USAGE_LIMIT_KEY, Park, RETRY_WHEN_OVERLOADED_KEY};
use std::time::Duration;

const SIGN_IN_RETRIES: [Duration; 4] = [
    Duration::from_secs(5),
    Duration::from_secs(15),
    Duration::from_secs(45),
    Duration::from_secs(120),
];
const FIRST_RETRY: Duration = Duration::from_secs(15);
const LONGEST_RETRY: Duration = FIRST_RETRY.saturating_mul(20);
const UNKNOWN_RESET: Duration = FIRST_RETRY.saturating_mul(60);
const RESET_SLACK: Duration = FIRST_RETRY.saturating_mul(2);

pub(crate) async fn plan(hub: &Hub, run: &Run, outcome: &Outcome) -> Option<Park> {
    let now = hub.store().now();
    match outcome.retry()? {
        Retry::Overloaded => {
            if !hub.enabled(RETRY_WHEN_OVERLOADED_KEY).await {
                return None;
            }
            let delay = match hub
                .store()
                .continuation_chain(run.thread_id.clone(), Continuation::Overloaded, 16)
                .await
            {
                Ok(tries) => retry_delay(tries),
                Err(error) => {
                    tracing::warn!(thread = %run.thread_id, run = %run.id, "count the overload retries; retrying after the longest wait: {}", diagnostics::chain(&error));
                    LONGEST_RETRY
                }
            };
            Some(Park {
                continuation: Continuation::Overloaded,
                due_at: now + millis(delay),
            })
        }
        Retry::SignedOut => {
            if !signed_in_before(hub, run).await {
                return None;
            }
            let tries = match hub
                .store()
                .continuation_chain(run.thread_id.clone(), Continuation::Overloaded, 16)
                .await
            {
                Ok(tries) => tries,
                Err(error) => {
                    tracing::warn!(thread = %run.thread_id, run = %run.id, "count the sign-in retries: {}", diagnostics::chain(&error));
                    return None;
                }
            };
            let delay = SIGN_IN_RETRIES.get(tries)?;
            tracing::info!(thread = %run.thread_id, run = %run.id, engine = %run.engine, seat = ?run.seat, tries, "the provider refused a saved login; the turn waits for a renewed one");
            Some(Park {
                continuation: Continuation::Overloaded,
                due_at: now + millis(*delay),
            })
        }
        Retry::UsageLimit { resets_at } => {
            let engines = hub.engines();
            let resets_at = match resets_at {
                Some(resets_at) => Some(resets_at),
                None => engines
                    .refresh_seat_usage(run.engine, &run.seat)
                    .await
                    .and_then(|limits| exhausted_reset(&limits, now)),
            };
            let resets = usage_due(resets_at, now);
            engines.rest(run.engine, run.seat.clone(), resets);
            if !hub.enabled(CONTINUE_AFTER_USAGE_LIMIT_KEY).await {
                return None;
            }
            let elsewhere = matches!(
                decide(
                    Some(&Binding {
                        seat: run.seat.clone(),
                        activity: Activity::Running,
                    }),
                    &engines.candidates(run.engine),
                    now,
                ),
                Decision::Move { .. }
            );
            tracing::info!(thread = %run.thread_id, run = %run.id, engine = %run.engine, seat = ?run.seat, rests_until = resets, elsewhere, "a usage limit rests the account");
            Some(Park {
                continuation: Continuation::UsageLimit,
                due_at: if elsewhere { now } else { resets },
            })
        }
    }
}

async fn signed_in_before(hub: &Hub, run: &Run) -> bool {
    match hub.engines().seat_credential(run.engine, &run.seat).await {
        Ok(Stored::Present(_) | Stored::Revoked) => true,
        Ok(Stored::Absent) => false,
        Err(error) => {
            tracing::warn!(thread = %run.thread_id, run = %run.id, "look for the login the provider refused: {}", diagnostics::chain(&error));
            false
        }
    }
}

fn retry_delay(tries: usize) -> Duration {
    let doublings =
        u32::try_from(tries.min(8)).expect("invariant: at most eight doublings fit in u32");
    (FIRST_RETRY * 2_u32.pow(doublings)).min(LONGEST_RETRY)
}

fn usage_due(resets_at: Option<Timestamp>, now: Timestamp) -> Timestamp {
    match resets_at {
        Some(resets_at) if resets_at > now => resets_at + millis(RESET_SLACK),
        _ => now + millis(UNKNOWN_RESET),
    }
}

fn exhausted_reset(limits: &UsageLimits, now: Timestamp) -> Option<Timestamp> {
    limits
        .windows
        .iter()
        .filter(|window| window.used_percent >= 100.0)
        .filter_map(|window| window.resets_at)
        .filter(|resets_at| *resets_at > now)
        .max()
}

fn millis(duration: Duration) -> Timestamp {
    Timestamp::try_from(duration.as_millis()).unwrap_or(Timestamp::MAX)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Parked {
    Due(Timestamp),
    Nothing,
    Unreadable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Wake {
    After(Duration),
    Never,
}

fn wake(parked: Parked, now: Timestamp, unclaimed_at: Option<Timestamp>) -> Wake {
    match parked {
        Parked::Nothing | Parked::Unreadable => Wake::Never,
        Parked::Due(due_at) if unclaimed_at.is_some_and(|looked| due_at <= looked) => Wake::Never,
        Parked::Due(due_at) => Wake::After(Duration::from_millis(
            u64::try_from(due_at - now).unwrap_or(0),
        )),
    }
}

async fn next_parked(hub: &Hub) -> Parked {
    if hub
        .generation()
        .is_some_and(|generation| !generation.accepting())
    {
        return Parked::Nothing;
    }
    match hub.store().next_parked().await {
        Ok(Some(due_at)) => Parked::Due(due_at),
        Ok(None) => Parked::Nothing,
        Err(error) => {
            tracing::error!("read the next parked turn: {}", diagnostics::chain(&error));
            Parked::Unreadable
        }
    }
}

pub(crate) async fn until_next(
    hub: &Hub,
    unclaimed_at: Option<Timestamp>,
) -> (impl Future<Output = ()> + use<>, bool) {
    let parked = next_parked(hub).await;
    let wake = wake(parked, hub.store().now(), unclaimed_at);
    let waiting = async move {
        match wake {
            Wake::After(wait) => tokio::time::sleep(wait).await,
            Wake::Never => std::future::pending().await,
        }
    };
    (waiting, parked != Parked::Unreadable)
}

#[cfg(test)]
#[path = "../tests/park/unit.rs"]
mod tests;
