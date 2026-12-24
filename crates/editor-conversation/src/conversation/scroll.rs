use super::adapter::ScrollDirective;
use super::controller::Conversation;
use super::viewport::Input;
use aqua::Instant;
use aqua_ui::collection::{CollectionRevealAlignment, FollowMode, FollowState};
use aqua_ui::element::Key;
use aqua_ui::tree::hash_key;
use std::time::Duration;

#[derive(Debug, Default)]
pub enum SmoothScroll {
    #[default]
    Idle,
    Tail {
        frame: Instant,
    },
    Row {
        destination: f32,
        frame: Instant,
    },
    Reflowed,
    Settling {
        until: Instant,
    },
}

const REFLOW_SETTLE: Duration = Duration::from_millis(400);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step {
    Idle,
    FollowTail,
    ReleaseTail,
    Scroll {
        offset: f32,
        continue_animation: bool,
    },
}

impl SmoothScroll {
    #[must_use]
    pub const fn active(&self) -> bool {
        !matches!(self, Self::Idle)
    }

    #[must_use]
    pub const fn reflowing(&self) -> bool {
        matches!(self, Self::Reflowed | Self::Settling { .. })
    }

    pub fn cancel(&mut self) {
        *self = Self::Idle;
    }

    const fn hold(native_following: bool) -> Step {
        if native_following {
            Step::Idle
        } else {
            Step::FollowTail
        }
    }

    #[must_use]
    pub fn reflow(&mut self) -> bool {
        match self {
            Self::Row { .. } => false,
            Self::Idle | Self::Tail { .. } | Self::Reflowed | Self::Settling { .. } => {
                *self = Self::Reflowed;
                true
            }
        }
    }

    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "the flags are independent frame conditions from separate owners; the step is the one place that combines them"
    )]
    #[expect(
        clippy::too_many_arguments,
        reason = "the scroll stepper reads every follow, landing and disclosure flag of the current frame"
    )]
    pub fn step(
        &mut self,
        following: bool,
        reduced_motion: bool,
        landing: bool,
        disclosing: bool,
        native_following: bool,
        current: f32,
        maximum: f32,
        now: Instant,
    ) -> Step {
        if reduced_motion || landing || disclosing {
            self.cancel();
            return if following && !native_following {
                Step::FollowTail
            } else {
                Step::Idle
            };
        }
        let max = maximum.max(0.0);
        let current = current.clamp(-max, 0.0);
        let (target, elapsed) = match self {
            Self::Row { destination, frame } => (
                destination.clamp(-max, 0.0),
                now.saturating_duration_since(std::mem::replace(frame, now)),
            ),
            Self::Tail { .. } | Self::Idle | Self::Reflowed | Self::Settling { .. }
                if !following =>
            {
                self.cancel();
                return Step::Idle;
            }
            Self::Reflowed => {
                *self = Self::Settling {
                    until: now + REFLOW_SETTLE,
                };
                return Self::hold(native_following);
            }
            Self::Settling { until } => {
                if now >= *until {
                    self.cancel();
                }
                return Self::hold(native_following);
            }
            Self::Tail { frame } => (
                -max,
                now.saturating_duration_since(std::mem::replace(frame, now)),
            ),
            Self::Idle => {
                *self = Self::Tail { frame: now };
                (-max, Duration::ZERO)
            }
        };
        let distance = target - current;
        if distance.abs() <= 0.25 {
            self.cancel();
            if distance == 0.0 {
                return if native_following {
                    Step::ReleaseTail
                } else {
                    Step::Idle
                };
            }
            return Step::Scroll {
                offset: target,
                continue_animation: false,
            };
        }
        let fraction = 1.0 - (-elapsed.as_secs_f32() / 0.09).exp();
        Step::Scroll {
            offset: distance.mul_add(fraction, current),
            continue_animation: true,
        }
    }
}

pub fn wants_older(viewport_height: f32, scroll_offset: f32) -> bool {
    viewport_height > 0.0 && -scroll_offset < (3.0 * viewport_height).max(1200.0)
}

pub(crate) fn scrolled(
    conversation: &Conversation,
    visible: std::ops::Range<usize>,
    at_end: bool,
) -> Option<Input> {
    let view = conversation.view.as_ref()?;
    if at_end {
        return Some(Input::BottomReached);
    }
    let anchor = conversation
        .rows
        .iter()
        .skip(visible.start)
        .find_map(|(row, _)| row.anchor().and_then(|id| view.position_of(id)))
        .or(view.viewport.oldest)?;
    let through = conversation
        .rows
        .iter()
        .skip(visible.start)
        .take(visible.len())
        .filter_map(|(row, _)| row.last_anchor())
        .filter_map(|id| view.position_of(id))
        .max()
        .map_or(anchor, |through| through.max(anchor));
    Some(Input::ScrolledAway { anchor, through })
}

const TRANSCRIPT: &str = "conversation-transcript";

pub fn following_tail(ui: &aqua::UiApp) -> bool {
    ui.is_collection_following_tail(TRANSCRIPT) == Some(true)
}

pub fn enter_tail(ui: &mut aqua::UiApp) -> bool {
    ui.collection_follow_state(TRANSCRIPT).is_some()
        && !following_tail(ui)
        && ui.set_collection_follow_mode(TRANSCRIPT, FollowMode::Tail)
}

pub fn leave_tail(ui: &mut aqua::UiApp) -> bool {
    ui.collection_follow_state(TRANSCRIPT)
        .is_some_and(|state| state != FollowState::Normal)
        && ui.set_collection_follow_mode(TRANSCRIPT, FollowMode::Normal)
}

pub fn pause_tail(ui: &mut aqua::UiApp) -> bool {
    following_tail(ui) && ui.pause_collection_following_tail(TRANSCRIPT)
}

fn distance_from_end(ui: &aqua::UiApp) -> Option<f32> {
    let tree = ui.tree();
    let list = tree.sole_node_with_key(hash_key(Key::from(TRANSCRIPT)))?;
    Some(tree.scroll_limit(list).y - tree.scroll_offset(list)?.y)
}

fn hold_end(ui: &mut aqua::UiApp, smooth: &mut SmoothScroll, x: f32) -> Option<bool> {
    let distance = distance_from_end(ui)?;
    let mut moved = enter_tail(ui);
    if let Err(error) = ui.layout() {
        tracing::warn!(%error, "could not measure the transcript after its work folded away");
        return Some(moved);
    }
    if distance <= 1.0 {
        return Some(smooth.reflow() || moved);
    }
    let tree = ui.tree();
    let list = tree
        .sole_node_with_key(hash_key(Key::from(TRANSCRIPT)))
        .expect("invariant: the measured conversation-transcript is still mounted");
    let end = tree.scroll_limit(list).y;
    moved |= leave_tail(ui);
    moved |= ui.scroll_collection_to(
        TRANSCRIPT,
        aqua_core::Point::new(x, (end - distance).max(0.0)),
    );
    Some(moved)
}

pub fn apply_step(ui: &mut aqua::UiApp, step: Step, x: f32) -> bool {
    match step {
        Step::Idle => false,
        Step::FollowTail => enter_tail(ui),
        Step::ReleaseTail => leave_tail(ui),
        Step::Scroll { offset, .. } => {
            let left = leave_tail(ui);
            ui.scroll_collection_to(TRANSCRIPT, aqua_core::Point::new(x, -offset)) || left
        }
    }
}

pub fn apply_directive(
    ui: &mut aqua::UiApp,
    smooth: &mut SmoothScroll,
    directive: &ScrollDirective,
    now: Instant,
    x: f32,
) -> Option<bool> {
    match directive {
        ScrollDirective::FollowEnd => {
            smooth.cancel();
            Some(enter_tail(ui))
        }
        ScrollDirective::HoldEnd => hold_end(ui, smooth, x),
        ScrollDirective::Stay => {
            smooth.cancel();
            let left = leave_tail(ui);
            if left && let Err(error) = ui.layout() {
                tracing::warn!(%error, "could not rest the transcript on the rows being read");
            }
            Some(left)
        }
        ScrollDirective::EaseToEnd => {
            let left = leave_tail(ui);
            if !matches!(smooth, SmoothScroll::Tail { .. }) {
                *smooth = SmoothScroll::Tail { frame: now };
            }
            Some(left)
        }
        ScrollDirective::ToRow { index, animate } => {
            let target = ui.collection_item_target_aligned(
                TRANSCRIPT,
                *index,
                CollectionRevealAlignment::Nearest,
            )?;
            let left = leave_tail(ui);
            if *animate {
                *smooth = SmoothScroll::Row {
                    destination: -target.y,
                    frame: now,
                };
                Some(left)
            } else {
                smooth.cancel();
                Some(
                    ui.scroll_collection_to(TRANSCRIPT, aqua_core::Point::new(x, target.y)) || left,
                )
            }
        }
    }
}
