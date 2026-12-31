use artisan_api::Steer;
use std::time::Duration;
use web_time::Instant;

const SETTLE: Duration = Duration::from_millis(500);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum SteerHint {
    #[default]
    NoRun,
    Steady(Steer),
    Changing {
        shown: Steer,
        next: Steer,
        settles_at: Instant,
    },
}

impl SteerHint {
    #[must_use]
    pub(crate) fn observe(self, current: Option<Steer>, now: Instant) -> Self {
        match (self, current) {
            (_, None) => Self::NoRun,
            (Self::NoRun, Some(current)) => Self::Steady(current),
            (Self::Steady(shown) | Self::Changing { shown, .. }, Some(current))
                if shown == current =>
            {
                Self::Steady(shown)
            }
            (Self::Steady(shown), Some(next)) => Self::Changing {
                shown,
                next,
                settles_at: now + SETTLE,
            },
            (changing @ Self::Changing { .. }, Some(_)) => changing.settle(now),
        }
    }

    #[must_use]
    pub(crate) fn settle(self, now: Instant) -> Self {
        match self {
            Self::Changing {
                next, settles_at, ..
            } if now >= settles_at => Self::Steady(next),
            Self::NoRun | Self::Steady(_) | Self::Changing { .. } => self,
        }
    }

    #[must_use]
    pub(crate) const fn deadline(self) -> Option<Instant> {
        match self {
            Self::Changing { settles_at, .. } => Some(settles_at),
            Self::NoRun | Self::Steady(_) => None,
        }
    }

    #[must_use]
    pub(crate) const fn shown(self) -> Steer {
        match self {
            Self::NoRun => Steer::Queue,
            Self::Steady(shown) | Self::Changing { shown, .. } => shown,
        }
    }
}

#[cfg(test)]
#[path = "../../tests/composer/steer_hint.rs"]
mod tests;
