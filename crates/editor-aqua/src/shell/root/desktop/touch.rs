use super::pointer::Clicks;
use aqua_core::Point;
use artisan_api::desktop::shared::{Button, ButtonChange, Phase};

const HOLD: f64 = 0.5;
const SLOP: f32 = 10.0;
const DOUBLE_REACH: f32 = 28.0;
const DOUBLE_TAP: f64 = 0.3;
const SCROLL_START: f32 = 8.0;
const PINCH_START: f32 = 18.0;
const QUICK: f64 = 0.35;
const GLIDE: f32 = 1.4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Style {
    Contacts,
    Clicks,
    Trackpad,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Spot {
    Finger(Point),
    Pointer,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Step {
    Move(Point),
    Nudge {
        x: f32,
        y: f32,
    },
    Button {
        spot: Spot,
        button: Button,
        change: ButtonChange,
    },
    Wheel {
        spot: Spot,
        x: f32,
        y: f32,
    },
    Magnify {
        around: Point,
        ratio: f32,
    },
    Pan {
        x: f32,
        y: f32,
    },
    Contact {
        at: Point,
        phase: Phase,
    },
}

#[derive(Clone, Copy, Debug)]
struct Finger {
    contact: u64,
    at: Point,
}

#[derive(Clone, Copy, Debug)]
enum One {
    Beside,
    Waiting,
    Gliding,
    Dragging,
    Touching,
}

#[derive(Clone, Copy, Debug)]
enum Two {
    Undecided,
    Scrolling,
    Magnifying,
}

#[derive(Clone, Debug, Default)]
enum Stage {
    #[default]
    Idle,
    One {
        finger: Finger,
        from: Point,
        since: f64,
        doing: One,
    },
    Two {
        fingers: [Finger; 2],
        from: [Point; 2],
        since: f64,
        inside: bool,
        doing: Two,
    },
    Spent(Vec<u64>),
}

#[derive(Debug, Default)]
pub(super) struct Touch {
    stage: Stage,
    clicks: Clicks,
    tapped: Option<(f64, Point)>,
}

impl Finger {
    fn release(self, style: Style, doing: One) -> Vec<Step> {
        match doing {
            One::Touching => vec![Step::Contact {
                at: self.at,
                phase: Phase::Cancel,
            }],
            One::Dragging => vec![left(ButtonChange::Up, spot(style, self.at))],
            One::Beside | One::Waiting | One::Gliding => Vec::new(),
        }
    }
}

fn distance(a: Point, b: Point) -> f32 {
    (a.x - b.x).hypot(a.y - b.y)
}

fn middle(a: Point, b: Point) -> Point {
    Point::new(f32::midpoint(a.x, b.x), f32::midpoint(a.y, b.y))
}

const fn left(change: ButtonChange, spot: Spot) -> Step {
    Step::Button {
        spot,
        button: Button::Left,
        change,
    }
}

const ONCE: ButtonChange = ButtonChange::Down {
    clicks: std::num::NonZeroU8::MIN,
};

fn right_click(spot: Spot) -> Vec<Step> {
    [ONCE, ButtonChange::Up]
        .map(|change| Step::Button {
            spot,
            button: Button::Right,
            change,
        })
        .into()
}

impl Touch {
    pub(super) fn cancel(&mut self) {
        self.stage = Stage::Idle;
        self.tapped = None;
    }

    pub(super) fn interrupt(&mut self, style: Style) -> Vec<Step> {
        let steps = match &self.stage {
            Stage::One { finger, doing, .. } => finger.release(style, *doing),
            Stage::Idle | Stage::Two { .. } | Stage::Spent(_) => Vec::new(),
        };
        self.cancel();
        steps
    }

    pub(super) fn holds(&self, contact: u64) -> bool {
        match &self.stage {
            Stage::Idle => false,
            Stage::One { finger, .. } => finger.contact == contact,
            Stage::Two { fingers, .. } => fingers.iter().any(|finger| finger.contact == contact),
            Stage::Spent(contacts) => contacts.contains(&contact),
        }
    }

    pub(super) fn deadline(&self) -> Option<f64> {
        match self.stage {
            Stage::One {
                since,
                doing: One::Waiting,
                ..
            } => Some(since + HOLD),
            Stage::One { .. } | Stage::Idle | Stage::Two { .. } | Stage::Spent(_) => None,
        }
    }

    pub(super) fn tick(&mut self, style: Style, now: f64) -> Vec<Step> {
        if self.deadline().is_none_or(|at| now < at) {
            return Vec::new();
        }
        let Stage::One { finger, doing, .. } = &mut self.stage else {
            unreachable!("invariant: only one waiting finger has a deadline")
        };
        match style {
            Style::Trackpad => {
                *doing = One::Dragging;
                vec![left(ONCE, Spot::Pointer)]
            }
            Style::Clicks | Style::Contacts => {
                let finger = *finger;
                self.stage = Stage::Spent(vec![finger.contact]);
                right_click(Spot::Finger(finger.at))
            }
        }
    }

    pub(super) fn down(
        &mut self,
        style: Style,
        contact: u64,
        at: Point,
        inside: impl Fn(Point) -> bool,
        now: f64,
    ) -> Vec<Step> {
        let finger = Finger { contact, at };
        match std::mem::take(&mut self.stage) {
            Stage::Idle => {
                let doing = match style {
                    Style::Trackpad => One::Waiting,
                    Style::Contacts | Style::Clicks if !inside(at) => One::Beside,
                    Style::Contacts => One::Touching,
                    Style::Clicks => One::Waiting,
                };
                self.stage = Stage::One {
                    finger,
                    from: at,
                    since: now,
                    doing,
                };
                if matches!(doing, One::Touching) {
                    vec![Step::Contact {
                        at,
                        phase: Phase::Down,
                    }]
                } else {
                    Vec::new()
                }
            }
            Stage::One {
                finger: first,
                since,
                doing,
                ..
            } => {
                let steps = first.release(style, doing);
                self.stage = Stage::Two {
                    fingers: [first, finger],
                    from: [first.at, at],
                    since,
                    inside: style == Style::Trackpad || inside(middle(first.at, at)),
                    doing: Two::Undecided,
                };
                steps
            }
            Stage::Two { fingers, .. } => {
                self.stage = Stage::Spent(vec![fingers[0].contact, fingers[1].contact, contact]);
                Vec::new()
            }
            Stage::Spent(mut contacts) => {
                contacts.push(contact);
                self.stage = Stage::Spent(contacts);
                Vec::new()
            }
        }
    }

    pub(super) fn moved(&mut self, style: Style, contact: u64, at: Point, now: f64) -> Vec<Step> {
        match &mut self.stage {
            Stage::One {
                finger,
                from,
                doing,
                ..
            } if finger.contact == contact => {
                let last = std::mem::replace(&mut finger.at, at);
                let nudge = Step::Nudge {
                    x: (at.x - last.x) * GLIDE,
                    y: (at.y - last.y) * GLIDE,
                };
                match doing {
                    One::Beside => Vec::new(),
                    One::Waiting if distance(*from, at) <= SLOP => Vec::new(),
                    One::Waiting if style == Style::Trackpad => {
                        let armed = self.tapped.take().is_some_and(|(tapped, place)| {
                            now - tapped <= DOUBLE_TAP + QUICK
                                && distance(place, *from) <= DOUBLE_REACH
                        });
                        if armed {
                            *doing = One::Dragging;
                            vec![left(ONCE, Spot::Pointer), nudge]
                        } else {
                            *doing = One::Gliding;
                            vec![nudge]
                        }
                    }
                    One::Waiting => {
                        *doing = One::Dragging;
                        vec![left(ONCE, Spot::Finger(*from)), Step::Move(at)]
                    }
                    One::Gliding => vec![nudge],
                    One::Dragging if style == Style::Trackpad => vec![nudge],
                    One::Dragging => vec![Step::Move(at)],
                    One::Touching => vec![Step::Contact {
                        at,
                        phase: Phase::Move,
                    }],
                }
            }
            Stage::Two {
                fingers,
                from,
                inside,
                doing,
                ..
            } => {
                let Some(finger) = fingers.iter_mut().find(|finger| finger.contact == contact)
                else {
                    return Vec::new();
                };
                let last = std::mem::replace(&mut finger.at, at);
                let [a, b] = fingers.map(|finger| finger.at);
                let (before_a, before_b) = if fingers[0].contact == contact {
                    (last, b)
                } else {
                    (a, last)
                };
                let centre = middle(a, b);
                let before = middle(before_a, before_b);
                if matches!(doing, Two::Undecided) {
                    let apart = (distance(a, b) - distance(from[0], from[1])).abs();
                    let travelled = distance(centre, middle(from[0], from[1]));
                    if apart >= PINCH_START && apart > travelled {
                        *doing = Two::Magnifying;
                    } else if travelled >= SCROLL_START && travelled > apart {
                        *doing = Two::Scrolling;
                    }
                }
                let by = (centre.x - before.x, centre.y - before.y);
                match doing {
                    Two::Undecided => Vec::new(),
                    Two::Scrolling if !*inside => Vec::new(),
                    Two::Scrolling => vec![Step::Wheel {
                        spot: spot(style, centre),
                        x: -by.0,
                        y: -by.1,
                    }],
                    Two::Magnifying => vec![
                        Step::Magnify {
                            around: centre,
                            ratio: distance(a, b).max(1.0) / distance(before_a, before_b).max(1.0),
                        },
                        Step::Pan { x: by.0, y: by.1 },
                    ],
                }
            }
            Stage::One { .. } | Stage::Idle | Stage::Spent(_) => Vec::new(),
        }
    }

    pub(super) fn up(&mut self, style: Style, contact: u64, at: Point, now: f64) -> Vec<Step> {
        match std::mem::take(&mut self.stage) {
            Stage::One {
                finger,
                from,
                since,
                doing,
            } => {
                if finger.contact != contact {
                    self.stage = Stage::One {
                        finger,
                        from,
                        since,
                        doing,
                    };
                    return Vec::new();
                }
                match doing {
                    One::Waiting => {
                        let spot = spot(style, from);
                        let clicks = self.clicks.press(Button::Left, from, now, DOUBLE_REACH);
                        self.tapped = Some((now, from));
                        vec![
                            left(ButtonChange::Down { clicks }, spot),
                            left(ButtonChange::Up, spot),
                        ]
                    }
                    One::Beside | One::Gliding => Vec::new(),
                    One::Dragging => vec![left(ButtonChange::Up, spot(style, at))],
                    One::Touching => vec![Step::Contact {
                        at,
                        phase: Phase::Up,
                    }],
                }
            }
            Stage::Two {
                fingers,
                from,
                since,
                inside,
                doing,
            } => {
                let Some(other) = fingers.iter().find(|finger| finger.contact != contact) else {
                    unreachable!("invariant: two fingers have different contacts")
                };
                self.stage = Stage::Spent(vec![other.contact]);
                if inside && matches!(doing, Two::Undecided) && now - since <= QUICK {
                    right_click(spot(style, middle(from[0], from[1])))
                } else {
                    Vec::new()
                }
            }
            Stage::Spent(mut contacts) => {
                contacts.retain(|held| *held != contact);
                if !contacts.is_empty() {
                    self.stage = Stage::Spent(contacts);
                }
                Vec::new()
            }
            Stage::Idle => Vec::new(),
        }
    }
}

const fn spot(style: Style, at: Point) -> Spot {
    match style {
        Style::Trackpad => Spot::Pointer,
        Style::Contacts | Style::Clicks => Spot::Finger(at),
    }
}

#[cfg(test)]
#[path = "../../../../tests/shell/root/desktop/touch.rs"]
mod tests;
