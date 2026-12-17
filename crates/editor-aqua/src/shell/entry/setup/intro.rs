use crate::ui::chrome::glide::CubicBezier;
use aqua::Instant;
use std::time::Duration;

const EASE: CubicBezier = CubicBezier::new(0.22, 1.0, 0.36, 1.0);
const ENTER: Duration = Duration::from_millis(600);
const HOLD: Duration = Duration::from_millis(1_400);
const LEAVE: Duration = Duration::from_millis(250);
const REVEAL: Duration = Duration::from_millis(500);
const LEAVING: Duration = ENTER.saturating_add(HOLD);
const GREETED: Duration = LEAVING.saturating_add(LEAVE);
const FINISHED: Duration = GREETED.saturating_add(REVEAL);
const RISE: f32 = 16.0;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum Intro {
    #[default]
    Waiting,
    Playing {
        since: Instant,
        reduced: bool,
    },
    Finished,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Presence {
    pub(super) opacity: f32,
    pub(super) shift: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Wake {
    NextFrame,
    After(Duration),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Scene {
    pub(super) greeting: Presence,
    pub(super) choice: Presence,
}

impl Default for Scene {
    fn default() -> Self {
        Self {
            greeting: Presence::HIDDEN,
            choice: Presence::SHOWN,
        }
    }
}

impl Presence {
    const SHOWN: Self = Self {
        opacity: 1.0,
        shift: 0.0,
    };
    const HIDDEN: Self = Self {
        opacity: 0.0,
        shift: 0.0,
    };

    fn entering(elapsed: Duration, duration: Duration) -> Self {
        let shown = eased(elapsed, duration);
        Self {
            opacity: shown,
            shift: RISE * (1.0 - shown),
        }
    }

    fn leaving(elapsed: Duration) -> Self {
        let gone = eased(elapsed, LEAVE);
        Self {
            opacity: 1.0 - gone,
            shift: -RISE * gone,
        }
    }
}

fn eased(elapsed: Duration, duration: Duration) -> f32 {
    crate::measure::narrow(EASE.sample(elapsed.as_secs_f64() / duration.as_secs_f64()))
}

impl Intro {
    pub(super) const fn play(self, now: Instant, reduced: bool) -> Self {
        match self {
            Self::Waiting => Self::Playing {
                since: now,
                reduced,
            },
            Self::Playing { .. } | Self::Finished => self,
        }
    }

    pub(super) fn settle(self, now: Instant) -> Self {
        match self {
            Self::Playing { since, reduced }
                if now.saturating_duration_since(since)
                    >= if reduced { GREETED } else { FINISHED } =>
            {
                Self::Finished
            }
            Self::Waiting | Self::Playing { .. } | Self::Finished => self,
        }
    }

    pub(super) fn greeted(self, now: Instant) -> bool {
        match self {
            Self::Waiting => false,
            Self::Playing { since, .. } => now.saturating_duration_since(since) >= GREETED,
            Self::Finished => true,
        }
    }

    pub(super) fn wake(self, now: Instant) -> Option<Wake> {
        let Self::Playing { since, reduced } = self else {
            return None;
        };
        let elapsed = now.saturating_duration_since(since);
        Some(if reduced {
            Wake::After(GREETED.saturating_sub(elapsed))
        } else if (ENTER..LEAVING).contains(&elapsed) {
            Wake::After(LEAVING.saturating_sub(elapsed))
        } else {
            Wake::NextFrame
        })
    }

    pub(super) fn scene(self, now: Instant) -> Scene {
        Scene {
            greeting: self.greeting(now),
            choice: self.choice(now),
        }
    }

    fn greeting(self, now: Instant) -> Presence {
        match self {
            Self::Waiting | Self::Finished => Presence::HIDDEN,
            Self::Playing { reduced: true, .. } => Presence::SHOWN,
            Self::Playing { since, .. } => {
                let elapsed = now.saturating_duration_since(since);
                if elapsed < LEAVING {
                    Presence::entering(elapsed, ENTER)
                } else {
                    Presence::leaving(elapsed.saturating_sub(LEAVING))
                }
            }
        }
    }

    fn choice(self, now: Instant) -> Presence {
        match self {
            Self::Waiting | Self::Finished | Self::Playing { reduced: true, .. } => Presence::SHOWN,
            Self::Playing { since, .. } => Presence::entering(
                now.saturating_duration_since(since).saturating_sub(GREETED),
                REVEAL,
            ),
        }
    }
}
