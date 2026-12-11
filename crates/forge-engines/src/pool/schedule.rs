use artisan_api::{Seat, Timestamp};

const CACHE_STAYS_WARM: Timestamp = 60 * 60 * 1000;
const RESET_MARGIN: Timestamp = 60 * 60 * 1000;
const SESSION_HEADROOM: f64 = 95.0;
const SPENT: f64 = 100.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Week {
    Unstarted,
    Running { used: f64, resets_at: Timestamp },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Candidate {
    pub(crate) seat: Seat,
    pub(crate) week: Week,
    pub(crate) session_used: f64,
    pub(crate) resting_until: Option<Timestamp>,
}

impl Candidate {
    fn can_continue(&self, now: Timestamp) -> bool {
        self.resting_until.is_none_or(|until| until <= now)
            && self.session_used < SPENT
            && match self.week {
                Week::Unstarted => true,
                Week::Running { used, .. } => used < SPENT,
            }
    }

    fn can_start(&self, now: Timestamp) -> bool {
        self.can_continue(now) && self.session_used < SESSION_HEADROOM
    }

    const fn deadline(&self) -> Timestamp {
        match self.week {
            Week::Unstarted => Timestamp::MAX,
            Week::Running { resets_at, .. } => resets_at,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Activity {
    Running,
    IdleSince(Timestamp),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Binding {
    pub seat: Seat,
    pub activity: Activity,
}

impl Binding {
    fn warm(&self, now: Timestamp) -> bool {
        match self.activity {
            Activity::Running => true,
            Activity::IdleSince(since) => now.saturating_sub(since) < CACHE_STAYS_WARM,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MoveReason {
    Unbound,
    Unavailable,
    ColdAndExpiringSooner,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision {
    Stay(Seat),
    Move { to: Seat, reason: MoveReason },
    Exhausted,
}

impl Decision {
    #[must_use]
    pub fn seat(&self, binding: Option<&Binding>) -> Seat {
        match self {
            Self::Stay(seat) | Self::Move { to: seat, .. } => seat.clone(),
            Self::Exhausted => binding.map(|bound| bound.seat.clone()).unwrap_or_default(),
        }
    }
}

fn soonest(candidates: &[Candidate], fits: impl Fn(&Candidate) -> bool) -> Option<&Candidate> {
    candidates
        .iter()
        .filter(|candidate| fits(candidate))
        .min_by_key(|candidate| candidate.deadline())
}

#[must_use]
pub fn decide(binding: Option<&Binding>, candidates: &[Candidate], now: Timestamp) -> Decision {
    let bound = binding.and_then(|binding| {
        candidates
            .iter()
            .find(|candidate| candidate.seat == binding.seat)
            .filter(|candidate| candidate.can_continue(now))
            .map(|candidate| (binding, candidate))
    });
    let fresh = soonest(candidates, |candidate| candidate.can_start(now));
    match (bound, fresh) {
        (Some((binding, current)), _) if binding.warm(now) => Decision::Stay(current.seat.clone()),
        (Some((_, current)), Some(sooner))
            if sooner.seat != current.seat
                && sooner.deadline().saturating_add(RESET_MARGIN) < current.deadline() =>
        {
            Decision::Move {
                to: sooner.seat.clone(),
                reason: MoveReason::ColdAndExpiringSooner,
            }
        }
        (Some((_, current)), _) => Decision::Stay(current.seat.clone()),
        (None, picked) => {
            match picked.or_else(|| soonest(candidates, |candidate| candidate.can_continue(now))) {
                Some(picked) if binding.is_some_and(|bound| bound.seat == picked.seat) => {
                    Decision::Stay(picked.seat.clone())
                }
                Some(picked) => Decision::Move {
                    to: picked.seat.clone(),
                    reason: if binding.is_some() {
                        MoveReason::Unavailable
                    } else {
                        MoveReason::Unbound
                    },
                },
                None => Decision::Exhausted,
            }
        }
    }
}

#[cfg(test)]
#[path = "../../tests/pool/schedule.rs"]
mod tests;
