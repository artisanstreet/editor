use super::*;
use artisan_api::AccountId;

const HOUR: Timestamp = 60 * 60 * 1000;
const NOW: Timestamp = 1_000 * HOUR;

fn pooled(name: &str) -> Seat {
    Seat::Pooled {
        account: AccountId::new(name.to_owned()),
    }
}

fn account(seat: Seat, session_used: f64, week_used: f64, resets_in_hours: Timestamp) -> Candidate {
    Candidate {
        seat,
        week: Week::Running {
            used: week_used,
            resets_at: NOW + resets_in_hours * HOUR,
        },
        session_used,
        resting_until: None,
    }
}

fn bound(seat: Seat, idle_for: Timestamp) -> Binding {
    Binding {
        seat,
        activity: Activity::IdleSince(NOW - idle_for),
    }
}

#[test]
fn a_new_thread_takes_the_account_whose_week_resets_first() {
    let candidates = [
        account(Seat::Primary, 10.0, 30.0, 120),
        account(pooled("pro"), 10.0, 80.0, 20),
    ];
    assert_eq!(
        decide(None, &candidates, NOW),
        Decision::Move {
            to: pooled("pro"),
            reason: MoveReason::Unbound
        }
    );
}

#[test]
fn an_unstarted_week_is_only_opened_when_every_started_one_is_unavailable() {
    let unstarted = Candidate {
        seat: pooled("fresh"),
        week: Week::Unstarted,
        session_used: 0.0,
        resting_until: None,
    };
    let started = account(Seat::Primary, 97.0, 40.0, 100);
    assert_eq!(
        decide(
            None,
            &[unstarted.clone(), account(Seat::Primary, 10.0, 40.0, 100)],
            NOW
        )
        .seat(None),
        Seat::Primary
    );
    assert_eq!(
        decide(None, &[unstarted, started], NOW).seat(None),
        pooled("fresh")
    );
}

#[test]
fn a_warm_thread_rides_its_account_to_the_real_limit() {
    let candidates = [
        account(Seat::Primary, 99.0, 50.0, 120),
        account(pooled("pro"), 0.0, 10.0, 2),
    ];
    let warm = Binding {
        seat: Seat::Primary,
        activity: Activity::Running,
    };
    assert_eq!(
        decide(Some(&warm), &candidates, NOW),
        Decision::Stay(Seat::Primary)
    );
    assert_eq!(
        decide(
            Some(&bound(Seat::Primary, 10 * 60 * 1000)),
            &candidates,
            NOW
        ),
        Decision::Stay(Seat::Primary)
    );
}

#[test]
fn a_cold_thread_moves_once_to_an_account_expiring_more_than_an_hour_sooner() {
    let candidates = [
        account(Seat::Primary, 10.0, 50.0, 120),
        account(pooled("pro"), 0.0, 10.0, 6),
    ];
    let moved = decide(Some(&bound(Seat::Primary, 2 * HOUR)), &candidates, NOW);
    assert_eq!(
        moved,
        Decision::Move {
            to: pooled("pro"),
            reason: MoveReason::ColdAndExpiringSooner
        }
    );
    assert_eq!(
        decide(Some(&bound(pooled("pro"), 2 * HOUR)), &candidates, NOW),
        Decision::Stay(pooled("pro"))
    );
}

#[test]
fn a_cold_thread_stays_when_the_other_reset_is_within_the_margin() {
    let candidates = [
        Candidate {
            week: Week::Running {
                used: 50.0,
                resets_at: NOW + 20 * HOUR + HOUR / 2,
            },
            ..account(Seat::Primary, 10.0, 50.0, 20)
        },
        account(pooled("pro"), 0.0, 10.0, 20),
    ];
    assert_eq!(
        decide(Some(&bound(Seat::Primary, 3 * HOUR)), &candidates, NOW),
        Decision::Stay(Seat::Primary)
    );
}

#[test]
fn a_limited_or_resting_account_hands_the_thread_to_the_next() {
    let mut candidates = [
        account(Seat::Primary, 100.0, 60.0, 4),
        account(pooled("pro"), 20.0, 30.0, 50),
    ];
    let warm = Binding {
        seat: Seat::Primary,
        activity: Activity::Running,
    };
    assert_eq!(
        decide(Some(&warm), &candidates, NOW),
        Decision::Move {
            to: pooled("pro"),
            reason: MoveReason::Unavailable
        }
    );
    candidates[0].session_used = 10.0;
    candidates[0].resting_until = Some(NOW + HOUR);
    assert_eq!(
        decide(Some(&warm), &candidates, NOW).seat(Some(&warm)),
        pooled("pro")
    );
    assert_eq!(
        decide(Some(&warm), &candidates, NOW + HOUR).seat(Some(&warm)),
        Seat::Primary
    );
}

#[test]
fn every_account_spent_keeps_the_thread_where_it_was() {
    let candidates = [
        account(Seat::Primary, 100.0, 60.0, 4),
        account(pooled("pro"), 20.0, 100.0, 50),
    ];
    let binding = bound(pooled("pro"), HOUR);
    let decision = decide(Some(&binding), &candidates, NOW);
    assert_eq!(decision, Decision::Exhausted);
    assert_eq!(decision.seat(Some(&binding)), pooled("pro"));
}
