use super::layout::Spot;
use std::time::Duration;
use tokio::time::Instant;

pub(crate) const SETTLE: Duration = Duration::from_millis(500);
const ECHO: Duration = Duration::from_millis(900);
const REPEAT: Duration = Duration::from_secs(1);
const TOLERANCE: f64 = 2.0;

#[derive(Debug, Default)]
pub(crate) struct Presence {
    injected: Option<Instant>,
    aimed: Option<Spot>,
    active: bool,
    reported: Option<Instant>,
}

impl Presence {
    pub(crate) fn inject(&mut self, now: Instant) {
        self.injected = Some(now);
    }

    pub(crate) fn aim(&mut self, now: Instant, spot: Spot) {
        self.inject(now);
        self.aimed = Some(spot);
    }

    pub(crate) fn exact(&self, seen: Spot) -> Option<Spot> {
        self.aimed.filter(|aimed| {
            (aimed.x - seen.x).abs() <= TOLERANCE && (aimed.y - seen.y).abs() <= TOLERANCE
        })
    }

    pub(crate) const fn aimed(&self) -> Option<Spot> {
        self.aimed
    }

    pub(crate) fn nudge(&mut self, now: Instant) {
        self.inject(now);
        self.aimed = None;
    }

    fn echoing(&self, now: Instant) -> bool {
        self.injected
            .is_some_and(|injected| now.saturating_duration_since(injected) < ECHO)
    }

    pub(crate) fn resumed(&mut self, now: Instant) -> bool {
        self.active = true;
        self.report(now)
    }

    pub(crate) fn idled(&mut self) {
        self.active = false;
    }

    pub(crate) fn pointer(&mut self, now: Instant, spot: Spot) -> bool {
        if self.exact(spot).is_some() || self.echoing(now) {
            return false;
        }
        self.aimed = None;
        self.reported = Some(now);
        true
    }

    fn report(&mut self, now: Instant) -> bool {
        if !self.active || self.echoing(now) {
            return false;
        }
        let due = self
            .reported
            .is_none_or(|last| now.saturating_duration_since(last) >= REPEAT);
        if due {
            self.reported = Some(now);
        }
        due
    }

    pub(crate) fn tick(&mut self, now: Instant) -> bool {
        self.report(now)
    }

    pub(crate) const fn watching(&self) -> bool {
        self.active
    }
}

#[cfg(test)]
#[path = "../../../../../tests/shared/platform/linux/compositor/presence.rs"]
mod tests;
