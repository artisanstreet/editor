use std::time::Duration;
use tokio::time::Instant;

pub(crate) const LINGER: Duration = Duration::from_secs(30);
pub(crate) const DECLINED: Duration = Duration::from_secs(30);
pub(crate) const RETRY: Duration = Duration::from_secs(3);
pub(crate) const EXPLAIN: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Phase {
    Idle,
    Asking,
    Live,
    Lost { since: Instant },
    Refused { until: Instant },
    Shut,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Refusal {
    Declined,
    Broken,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Move {
    Ask,
    Abandon,
    Close,
    ReportStop,
    HandOver,
}

#[derive(Debug)]
pub(crate) struct Course {
    phase: Phase,
    locked: bool,
    viewers: usize,
    used: Option<Instant>,
    rearranged: Option<Instant>,
}

impl Course {
    pub(crate) const fn new(locked: bool) -> Self {
        Self {
            phase: if locked { Phase::Shut } else { Phase::Idle },
            locked,
            viewers: 0,
            used: None,
            rearranged: None,
        }
    }

    pub(crate) const fn phase(&self) -> Phase {
        self.phase
    }

    fn needed(&self, now: Instant) -> bool {
        self.viewers > 0
            || self
                .used
                .is_some_and(|used| now.saturating_duration_since(used) < LINGER)
    }

    fn start(&mut self, now: Instant) -> Option<Move> {
        if self.phase == Phase::Idle && !self.locked && self.needed(now) {
            self.phase = Phase::Asking;
            return Some(Move::Ask);
        }
        None
    }

    pub(crate) fn watched(&mut self, now: Instant, viewers: usize) -> Option<Move> {
        if viewers == 0 && self.viewers > 0 {
            self.used = Some(now);
        }
        self.viewers = viewers;
        self.start(now)
    }

    pub(crate) fn used(&mut self, now: Instant) -> Option<Move> {
        self.used = Some(now);
        self.start(now)
    }

    pub(crate) fn invited(&mut self, now: Instant) -> Option<Move> {
        if matches!(self.phase, Phase::Refused { .. }) {
            self.phase = Phase::Idle;
        }
        self.used(now)
    }

    pub(crate) fn rearranged(&mut self, now: Instant) {
        self.rearranged = Some(now);
    }

    pub(crate) fn granted(&mut self) {
        self.phase = Phase::Live;
    }

    pub(crate) fn refused(&mut self, now: Instant, refusal: Refusal) {
        let pause = match refusal {
            Refusal::Declined => DECLINED,
            Refusal::Broken => RETRY,
        };
        self.phase = Phase::Refused { until: now + pause };
    }

    pub(crate) fn closed(&mut self, now: Instant) -> Option<Move> {
        if self.locked {
            self.phase = Phase::Shut;
            return Some(Move::HandOver);
        }
        self.phase = Phase::Lost { since: now };
        None
    }

    pub(crate) fn lock(&mut self, locked: bool) -> Option<Move> {
        if self.locked == locked {
            return None;
        }
        self.locked = locked;
        match (self.phase, locked) {
            (Phase::Lost { .. }, true) => {
                self.phase = Phase::Shut;
                Some(Move::HandOver)
            }
            (Phase::Asking, true) => {
                self.phase = Phase::Shut;
                Some(Move::Abandon)
            }
            (Phase::Idle | Phase::Refused { .. }, true) => {
                self.phase = Phase::Shut;
                None
            }
            (Phase::Shut, false) => {
                self.phase = Phase::Idle;
                None
            }
            (Phase::Live | Phase::Shut, true)
            | (
                Phase::Idle
                | Phase::Asking
                | Phase::Live
                | Phase::Lost { .. }
                | Phase::Refused { .. },
                false,
            ) => None,
        }
    }

    pub(crate) fn stopped(&mut self, now: Instant) -> Option<Move> {
        self.viewers = 0;
        self.used = None;
        match self.phase {
            Phase::Live => {
                self.phase = Phase::Idle;
                Some(Move::Close)
            }
            Phase::Asking => {
                self.refused(now, Refusal::Declined);
                Some(Move::Abandon)
            }
            Phase::Idle | Phase::Lost { .. } | Phase::Refused { .. } | Phase::Shut => None,
        }
    }

    pub(crate) fn deadline(&self, now: Instant) -> Option<Instant> {
        match self.phase {
            Phase::Lost { since } => Some(since + EXPLAIN),
            Phase::Refused { until } => Some(until),
            Phase::Live if self.viewers == 0 => Some(self.used.map_or(now, |used| used + LINGER)),
            Phase::Idle | Phase::Asking | Phase::Live | Phase::Shut => None,
        }
    }

    pub(crate) fn tick(&mut self, now: Instant) -> Option<Move> {
        match self.phase {
            Phase::Lost { since } if now >= since + EXPLAIN => {
                self.phase = Phase::Idle;
                let displays_changed = self
                    .rearranged
                    .is_some_and(|at| at + EXPLAIN >= since && at <= since + EXPLAIN);
                if displays_changed {
                    return self.start(now);
                }
                self.viewers = 0;
                self.used = None;
                Some(Move::ReportStop)
            }
            Phase::Refused { until } if now >= until => {
                self.phase = Phase::Idle;
                self.start(now)
            }
            Phase::Live if !self.needed(now) => {
                self.phase = Phase::Idle;
                Some(Move::Close)
            }
            Phase::Idle => self.start(now),
            Phase::Asking
            | Phase::Live
            | Phase::Lost { .. }
            | Phase::Refused { .. }
            | Phase::Shut => None,
        }
    }
}

#[cfg(test)]
#[path = "../../../../../tests/shared/platform/linux/portal/course.rs"]
mod tests;
