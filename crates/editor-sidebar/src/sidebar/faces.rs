use aqua_core::{InputEvent, PointerButton, Rect, Transform2D};
use web_time::Instant;

const GRAB_DECISION_DISTANCE: f32 = 8.0;
const FLIP_MAX_SLOPE: f32 = 0.35;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Gesture {
    Idle,
    Pending {
        contact: u64,
        origin: aqua_core::Point,
    },
    Dragging {
        contact: u64,
        origin: aqua_core::Point,
        last: Instant,
        progressed: f32,
        speed: f32,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum GestureStep {
    Pass,
    Hold,
    Track {
        progress: f32,
        interrupt: Option<u64>,
    },
    Settle(f32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GestureHandling {
    Pass,
    Handled,
    CancelPress(u64),
}

impl Gesture {
    pub fn offer(
        &mut self,
        input: &InputEvent,
        bounds: Rect,
        now: Instant,
        at_rest: bool,
    ) -> GestureStep {
        let (pointer, released) = match input {
            InputEvent::PointerDown(pointer, PointerButton::Primary) => {
                if at_rest && bounds.contains(pointer.position) {
                    *self = Self::Pending {
                        contact: pointer.contact,
                        origin: pointer.position,
                    };
                }
                return GestureStep::Pass;
            }
            InputEvent::Focused(false) | InputEvent::PointerCancel { .. } => {
                let was_dragging = matches!(*self, Self::Dragging { .. });
                *self = Self::Idle;
                return if was_dragging {
                    GestureStep::Settle(0.0)
                } else {
                    GestureStep::Pass
                };
            }
            InputEvent::PointerMove(pointer) => (pointer, pointer.buttons & 1 == 0),
            InputEvent::PointerUp(pointer, PointerButton::Primary) => (pointer, true),
            InputEvent::PointerDown(..)
            | InputEvent::PointerUp(..)
            | InputEvent::Scroll { .. }
            | InputEvent::KeyDown(_)
            | InputEvent::KeyUp(_)
            | InputEvent::ModifiersChanged(_)
            | InputEvent::TextInput { .. }
            | InputEvent::Ime(_)
            | InputEvent::ImeReplace { .. }
            | InputEvent::ImeSelect { .. }
            | InputEvent::Focused(_) => return GestureStep::Pass,
        };
        let contact = pointer.contact;
        let (origin, sample) = match *self {
            Self::Pending {
                contact: owner,
                origin,
            } if owner == contact => {
                let dx = (pointer.position.x - origin.x).abs();
                let dy = (pointer.position.y - origin.y).abs();
                if released {
                    *self = Self::Idle;
                    return GestureStep::Pass;
                }
                if dx.hypot(dy) < GRAB_DECISION_DISTANCE {
                    return GestureStep::Hold;
                }
                if dy > dx * FLIP_MAX_SLOPE {
                    *self = Self::Idle;
                    return GestureStep::Pass;
                }
                (origin, None)
            }
            Self::Dragging {
                contact: owner,
                origin,
                last,
                progressed,
                speed,
            } if owner == contact => (origin, Some((last, progressed, speed))),
            Self::Idle | Self::Pending { .. } | Self::Dragging { .. } => return GestureStep::Pass,
        };
        let progress = ((pointer.position.x - origin.x) / bounds.w.max(1.0)).clamp(-1.0, 1.0);
        let speed = sample.map_or(0.0, |(last, old, previous)| {
            let elapsed = now.saturating_duration_since(last).as_secs_f32();
            if elapsed > 0.11 {
                0.0
            } else if elapsed > 0.004 && (progress - old).abs() > f32::EPSILON {
                (progress - old) / elapsed
            } else {
                previous
            }
        });
        if released {
            *self = Self::Idle;
            let target = if progress.abs() >= 0.25 || (progress.abs() >= 0.07 && speed.abs() > 0.9)
            {
                progress.signum()
            } else {
                0.0
            };
            return GestureStep::Settle(target);
        }
        *self = Self::Dragging {
            contact,
            origin,
            last: now,
            progressed: progress,
            speed,
        };
        GestureStep::Track {
            progress,
            interrupt: sample.is_none().then_some(contact),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Face {
    #[default]
    Working,
    Settled,
}

impl Face {
    #[must_use]
    const fn other(self) -> Self {
        match self {
            Self::Working => Self::Settled,
            Self::Settled => Self::Working,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Turn {
    Rest(Face),
    Drag {
        from: Face,
        progress: f32,
    },
    Settle {
        from: Face,
        progress: f32,
        target: f32,
        started: Instant,
    },
}

impl Default for Turn {
    fn default() -> Self {
        Self::Rest(Face::Working)
    }
}

impl Turn {
    #[must_use]
    pub fn drag(self, progress: f32) -> Self {
        Self::Drag {
            from: self.origin(),
            progress: progress.clamp(-1.0, 1.0),
        }
    }

    #[must_use]
    pub fn settle(self, target: f32, now: Instant) -> Self {
        Self::Settle {
            from: self.origin(),
            progress: self.progress(now),
            target,
            started: now,
        }
    }

    #[must_use]
    pub fn advance(self, now: Instant, reduced: bool) -> Self {
        match self {
            Self::Settle {
                from,
                target,
                started,
                ..
            } if reduced || now.saturating_duration_since(started).as_millis() >= 325 => {
                Self::Rest(if target == 0.0 { from } else { from.other() })
            }
            Self::Rest(_) | Self::Drag { .. } | Self::Settle { .. } => self,
        }
    }

    pub const fn origin(self) -> Face {
        match self {
            Self::Rest(face) | Self::Drag { from: face, .. } | Self::Settle { from: face, .. } => {
                face
            }
        }
    }

    #[expect(
        clippy::cast_possible_truncation,
        reason = "the duration is normalized to 0..1"
    )]
    fn progress(self, now: Instant) -> f32 {
        match self {
            Self::Rest(_) => 0.0,
            Self::Drag { progress, .. } => progress,
            Self::Settle {
                progress,
                target,
                started,
                ..
            } => {
                let t =
                    (now.saturating_duration_since(started).as_secs_f64() / 0.325).min(1.0) as f32;
                (target - progress).mul_add(1.0 - (1.0 - t).powi(3), progress)
            }
        }
    }

    pub fn face(self, now: Instant) -> Face {
        if self.progress(now).abs() >= 0.5 {
            self.origin().other()
        } else {
            self.origin()
        }
    }

    pub fn placeholder(self, now: Instant, settled: Option<u32>) -> String {
        let fraction = match self.origin() {
            Face::Working => self.progress(now).abs(),
            Face::Settled => 1.0 - self.progress(now).abs(),
        };
        let kind = settled.map_or_else(|| "settled".to_owned(), |count| format!("{count} settled"));
        let letters = u16::try_from(kind.chars().count())
            .expect("invariant: a settled count label is a few letters long");
        let reach = fraction.mul_add(f32::from(letters), 0.01);
        let typed = (0..=letters)
            .rev()
            .find(|typed| f32::from(*typed) <= reach)
            .unwrap_or(0);
        let shown: String = kind.chars().take(usize::from(typed)).collect();
        match shown.trim_end() {
            "" => "Search threads".to_owned(),
            shown => format!("Search {shown} threads"),
        }
    }

    pub fn panels(self, now: Instant, width: f32) -> [Option<(Face, Transform2D, f32)>; 2] {
        const MIN_VISIBLE_SCALE: f32 = 1e-4;
        let progress = self.progress(now);
        let angle = progress.abs() * std::f32::consts::FRAC_PI_2;
        let (back, front) = angle.sin_cos();
        let joint = f32::midpoint(1.0 - front, back);
        let (front_x, back_x) = if progress >= 0.0 {
            (joint, joint - back)
        } else {
            (1.0 - joint - front, 1.0 - joint)
        };
        let pane = |side: Face, edge: f32, x: f32, opacity: f32| {
            (edge > MIN_VISIBLE_SCALE).then(|| {
                (
                    side,
                    Transform2D::scale(edge, 1.0).then(Transform2D::translate(x * width, 0.0)),
                    opacity,
                )
            })
        };
        [
            pane(self.origin(), front, front_x, 0.58f32.mul_add(-back, 1.0)),
            pane(
                self.origin().other(),
                back,
                back_x,
                0.58f32.mul_add(-front, 1.0),
            ),
        ]
    }
}
