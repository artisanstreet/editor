use crate::command::{Button, Spot, Step};
use forge_desktop::shared::{Effect, Ground};

const CHANGES: usize = 120;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum StepReport {
    Done { ground: Ground, effect: Effect },
    Differs { ground: Ground, now: String },
    Incomplete { now: String },
    Waited,
    Failed(String),
}

impl StepReport {
    pub(super) const fn stops(&self) -> bool {
        match self {
            Self::Done { .. } | Self::Waited => false,
            Self::Differs { .. } | Self::Incomplete { .. } | Self::Failed(_) => true,
        }
    }

    pub(super) const fn ground(&self) -> Option<Ground> {
        match self {
            Self::Done { ground, .. } | Self::Differs { ground, .. } => Some(*ground),
            Self::Incomplete { .. } | Self::Waited | Self::Failed(_) => None,
        }
    }

    pub(super) fn or_incomplete(self) -> Self {
        match self {
            Self::Differs { now, .. } => Self::Incomplete { now },
            Self::Done {
                effect: Effect::Unconfirmed,
                ..
            } => Self::Incomplete { now: String::new() },
            Self::Done { .. } | Self::Incomplete { .. } | Self::Waited | Self::Failed(_) => self,
        }
    }

    fn words(&self) -> String {
        let place = |ground: &Ground| match ground {
            Ground::Background => "in the background",
            Ground::Foreground => "in the foreground",
        };
        match self {
            Self::Done {
                ground,
                effect: Effect::Confirmed,
            } => format!("done {}, confirmed", place(ground)),
            Self::Done {
                ground,
                effect: Effect::Unconfirmed,
            } => format!(
                "sent {}, the app didn't confirm it; check the result below",
                place(ground)
            ),
            Self::Differs { ground, now } => format!(
                "sent {}, but the field reads {now:?}. Check it before you type again",
                place(ground)
            ),
            Self::Incomplete { now } if now.is_empty() => {
                "only part of the text may have arrived, and the field can't be read. Look before you type again".to_owned()
            }
            Self::Incomplete { now } => format!(
                "only part of the text arrived; the field reads {now:?}. Don't send the whole text again"
            ),
            Self::Waited => "done".to_owned(),
            Self::Failed(reason) => format!("FAILED: {reason}"),
        }
    }
}

fn spot(spot: &Spot) -> String {
    match spot {
        Spot::Ref(id) => id.to_string(),
        Spot::At(at) => format!("{}, {}", at.x, at.y),
    }
}

fn describe(step: &Step) -> String {
    match step {
        Step::Click { on, button, count } => {
            let kind = match (button, count) {
                (Button::Left, 1) => "click",
                (Button::Left, 2) => "double click",
                (Button::Left, _) => "triple click",
                (Button::Right, _) => "right click",
                (Button::Middle, _) => "middle click",
            };
            format!("{kind} {}", spot(on))
        }
        Step::Type { text, on } => {
            let letters = text.chars().count();
            on.map_or_else(
                || format!("type {letters} characters"),
                |on| format!("type {letters} characters in {on}"),
            )
        }
        Step::Set { on, .. } => format!("set {on}"),
        Step::Keys { keys } => format!("press {keys}"),
        Step::Scroll { on, .. } => format!("scroll at {}", spot(on)),
        Step::Drag { from, to } => format!("drag {} to {}", spot(from), spot(to)),
        Step::Menu { path } => format!("menu {}", path.join(", ")),
        Step::Wait { .. } => "wait".to_owned(),
    }
}

pub(super) fn steps(asked: &[Step], ran: &[StepReport]) -> String {
    let mut lines: Vec<String> = asked
        .iter()
        .zip(ran)
        .enumerate()
        .map(|(position, (step, report))| {
            format!("{}. {}: {}.", position + 1, describe(step), report.words())
        })
        .collect();
    let left = asked.len() - ran.len();
    if left > 0 {
        lines.push(format!(
            "Stopped there. {left} later {} not run.",
            if left == 1 { "step was" } else { "steps were" }
        ));
    }
    lines.join("\n")
}

pub(super) fn changes(changes: &[String]) -> String {
    if changes.is_empty() {
        return "Nothing readable changed.".to_owned();
    }
    let left = changes.len().saturating_sub(CHANGES);
    let mut text = changes
        .iter()
        .take(CHANGES)
        .cloned()
        .collect::<Vec<_>>()
        .join("\n");
    if left > 0 {
        text = format!("{text}\n({left} more changes. Use look for everything.)");
    }
    text
}
