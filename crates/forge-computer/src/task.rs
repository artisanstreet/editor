use crate::{
    command::{Button, Direction},
    driver::{Answer, Driver, Gone},
    keys::Chord,
    screen::Point,
};
use forge_desktop::shared::{Computer, Effect, Ground, TaskFailure};
use serde_json::{Map, Value, json};
use std::sync::Arc;

const DRAG_MS: u32 = 400;
const NO_PLACE: &str = "The app doesn't say where this element is, so nothing was done. Look with a picture and use its coordinates.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum System {
    Windows,
    Macos,
    Linux,
}

impl System {
    pub(crate) const HERE: Self = if cfg!(windows) {
        Self::Windows
    } else if cfg!(target_os = "macos") {
        Self::Macos
    } else {
        Self::Linux
    };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Drawn {
    Native,
    Web,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Target {
    pub(crate) process: u64,
    pub(crate) window: u64,
    pub(crate) drawn: Drawn,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Whereabouts {
    Centre(Point),
    Unknown,
    Misreported,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Aim {
    Element {
        token: String,
        at: Whereabouts,
        pressable: bool,
    },
    Pixel(Point),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Act {
    Click {
        aim: Aim,
        button: Button,
        count: u8,
    },
    Type {
        text: String,
        into: Option<Aim>,
    },
    Set {
        token: String,
        value: String,
    },
    Keys(Chord),
    Scroll {
        aim: Aim,
        direction: Direction,
        amount: u16,
    },
    Drag {
        from: Point,
        to: Point,
    },
    Menu(Vec<String>),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Job {
    Ask {
        tool: &'static str,
        arguments: Value,
    },
    Act {
        target: Target,
        act: Act,
        after: Ground,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Task {
    pub(crate) agent: String,
    pub(crate) job: Job,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    Done {
        data: Value,
        picture: Option<String>,
    },
    Stale,
    Incomplete,
    Protected,
    Refused(String),
}

fn needs_foreground(system: System, drawn: Drawn, act: &Act) -> bool {
    match (system, act) {
        (System::Windows, Act::Drag { .. } | Act::Menu(_)) => true,
        (System::Windows, Act::Click { button, aim, .. }) => {
            *button != Button::Left || (drawn == Drawn::Web && matches!(aim, Aim::Pixel(_)))
        }
        (
            System::Windows,
            Act::Type { .. } | Act::Set { .. } | Act::Keys(_) | Act::Scroll { .. },
        )
        | (System::Macos | System::Linux, _) => false,
    }
}

fn goes_where_the_focus_is(after: Ground, act: &Act) -> bool {
    after == Ground::Foreground && matches!(act, Act::Type { into: None, .. } | Act::Keys(_))
}

const fn needs_a_place(act: &Act) -> bool {
    match act {
        Act::Click {
            aim:
                Aim::Element {
                    at: Whereabouts::Misreported,
                    pressable,
                    ..
                },
            button,
            count,
        } => !*pressable || !matches!(button, Button::Left) || *count != 1,
        Act::Scroll {
            aim:
                Aim::Element {
                    at: Whereabouts::Misreported,
                    ..
                },
            ..
        } => true,
        Act::Click { .. }
        | Act::Type { .. }
        | Act::Set { .. }
        | Act::Keys(_)
        | Act::Scroll { .. }
        | Act::Drag { .. }
        | Act::Menu(_) => false,
    }
}

const fn aims_wrong(act: &Act) -> bool {
    matches!(
        act,
        Act::Click {
            aim: Aim::Element {
                at: Whereabouts::Misreported,
                ..
            },
            ..
        } | Act::Type {
            into: Some(Aim::Element {
                at: Whereabouts::Misreported,
                ..
            }),
            ..
        }
    )
}

fn wants_foreground(code: &str) -> bool {
    matches!(
        code,
        "background_unavailable"
            | "background_occluded"
            | "target_focus_unconfirmed"
            | "target_occluded"
            | "window_minimized"
            | "window_not_key"
            | "would_require_activation"
            | "input_delivery_unavailable"
            | "foreground_required"
    )
}

fn stale(code: &str) -> bool {
    matches!(
        code,
        "stale_element_token"
            | "invalid_element_token"
            | "stale_revision"
            | "stale_geometry"
            | "screenshot_context_missing"
    )
}

fn point(arguments: &mut Map<String, Value>, at: Point) {
    arguments.insert("x".to_owned(), json!(at.x));
    arguments.insert("y".to_owned(), json!(at.y));
}

fn aimed(arguments: &mut Map<String, Value>, aim: &Aim) {
    match aim {
        Aim::Element { token, .. } => {
            arguments.insert("element_token".to_owned(), json!(token));
        }
        Aim::Pixel(at) => point(arguments, *at),
    }
}

const fn button(button: Button) -> &'static str {
    match button {
        Button::Left => "left",
        Button::Right => "right",
        Button::Middle => "middle",
    }
}

const fn direction(direction: Direction) -> &'static str {
    match direction {
        Direction::Up => "up",
        Direction::Down => "down",
        Direction::Left => "left",
        Direction::Right => "right",
    }
}

fn order(target: Target, ground: Ground, act: &Act) -> (&'static str, Value) {
    let mut arguments = Map::from_iter([
        ("pid".to_owned(), json!(target.process)),
        ("window_id".to_owned(), json!(target.window)),
        (
            "delivery_mode".to_owned(),
            json!(match ground {
                Ground::Background => "background",
                Ground::Foreground => "foreground",
            }),
        ),
    ]);
    let tool = match act {
        Act::Click {
            aim,
            button: Button::Right,
            ..
        } => {
            aimed(&mut arguments, aim);
            "right_click"
        }
        Act::Click {
            aim,
            button: Button::Left,
            count: 2,
        } => {
            aimed(&mut arguments, aim);
            "double_click"
        }
        Act::Click {
            aim,
            button: pressed,
            count,
        } => {
            aimed(&mut arguments, aim);
            arguments.insert("button".to_owned(), json!(button(*pressed)));
            arguments.insert("count".to_owned(), json!(count));
            "click"
        }
        Act::Type { text, into } => {
            if let Some(aim) = into {
                aimed(&mut arguments, aim);
            }
            arguments.insert("text".to_owned(), json!(text));
            "type_text"
        }
        Act::Set { token, value } => {
            arguments.insert("element_token".to_owned(), json!(token));
            arguments.insert("value".to_owned(), json!(value));
            "set_value"
        }
        Act::Keys(chord) if chord.plain() => {
            arguments.insert("key".to_owned(), json!(chord.key()));
            "press_key"
        }
        Act::Keys(chord) => {
            arguments.insert("keys".to_owned(), json!(chord.all()));
            "hotkey"
        }
        Act::Scroll {
            aim,
            direction: toward,
            amount,
        } => {
            match aim {
                Aim::Element {
                    at: Whereabouts::Centre(centre),
                    ..
                } => point(&mut arguments, *centre),
                Aim::Element {
                    at: Whereabouts::Unknown | Whereabouts::Misreported,
                    ..
                }
                | Aim::Pixel(_) => aimed(&mut arguments, aim),
            }
            arguments.insert("direction".to_owned(), json!(direction(*toward)));
            arguments.insert("amount".to_owned(), json!(amount));
            "scroll"
        }
        Act::Drag { from, to } => {
            for (name, value) in [
                ("from_x", from.x),
                ("from_y", from.y),
                ("to_x", to.x),
                ("to_y", to.y),
            ] {
                arguments.insert(name.to_owned(), json!(value));
            }
            arguments.insert("duration_ms".to_owned(), json!(DRAG_MS));
            "drag"
        }
        Act::Menu(path) => {
            arguments.insert("path".to_owned(), json!(path));
            "invoke_menu"
        }
    };
    (tool, Value::Object(arguments))
}

fn settled(answer: Answer, ground: Ground) -> Result<(Effect, Outcome), TaskFailure> {
    match answer {
        Answer::Done { data, picture } => {
            let effect = match data.get("effect").and_then(Value::as_str) {
                Some("confirmed") => Effect::Confirmed,
                Some(_) | None => Effect::Unconfirmed,
            };
            Ok((effect, Outcome::Done { data, picture }))
        }
        Answer::Failed { code, data, .. } if code.as_deref() == Some("sent_without_handback") => {
            Ok((
                Effect::Unconfirmed,
                Outcome::Done {
                    data,
                    picture: None,
                },
            ))
        }
        Answer::Failed { code, text, .. } => {
            let code = code.unwrap_or_default();
            if ground == Ground::Background && wants_foreground(&code) {
                return Err(TaskFailure::NeedsForeground);
            }
            Ok((
                Effect::Unconfirmed,
                match code.as_str() {
                    "type_text_incomplete" => Outcome::Incomplete,
                    "security_prompt_protected" => Outcome::Protected,
                    code if stale(code) => Outcome::Stale,
                    _ => Outcome::Refused(text),
                },
            ))
        }
    }
}

impl Pilot {
    async fn run(
        &self,
        agent: &str,
        target: Target,
        act: &Act,
        ground: Ground,
    ) -> Result<(Effect, Outcome), TaskFailure> {
        let (tool, arguments) = order(target, ground, act);
        settled(self.0.call(agent, tool, &arguments).await?, ground)
    }

    async fn take(
        &self,
        agent: &str,
        target: Target,
        act: &Act,
        ground: Ground,
    ) -> Result<(Effect, Outcome), TaskFailure> {
        match (self.run(agent, target, act, ground).await, act) {
            (
                Err(TaskFailure::NeedsForeground),
                Act::Type {
                    text,
                    into: Some(aim),
                },
            ) if System::HERE == System::Macos => {
                self.type_after_click(agent, target, text, aim).await
            }
            (settled, _) => settled,
        }
    }

    async fn type_after_click(
        &self,
        agent: &str,
        target: Target,
        text: &str,
        aim: &Aim,
    ) -> Result<(Effect, Outcome), TaskFailure> {
        let click = Act::Click {
            aim: match aim {
                Aim::Element {
                    at: Whereabouts::Centre(centre),
                    ..
                } => Aim::Pixel(*centre),
                Aim::Element {
                    at: Whereabouts::Unknown | Whereabouts::Misreported,
                    ..
                }
                | Aim::Pixel(_) => aim.clone(),
            },
            button: Button::Left,
            count: 1,
        };
        match self.run(agent, target, &click, Ground::Background).await? {
            (_, Outcome::Done { .. }) => {
                let typed = Act::Type {
                    text: text.to_owned(),
                    into: None,
                };
                self.run(agent, target, &typed, Ground::Background).await
            }
            refused => Ok(refused),
        }
    }
}

impl From<Gone> for TaskFailure {
    fn from(Gone: Gone) -> Self {
        Self::HelperGone
    }
}

#[derive(Debug)]
pub(crate) struct Pilot(pub(crate) Arc<Driver>);

impl Computer for Pilot {
    type Task = Task;
    type Outcome = Outcome;

    async fn perform(&self, task: &Task, ground: Ground) -> Result<(Effect, Outcome), TaskFailure> {
        let agent = &task.agent;
        match &task.job {
            Job::Ask { tool, arguments } => {
                settled(self.0.call(agent, tool, arguments).await?, ground)
            }
            Job::Act { target, act, after } => {
                if needs_a_place(act) {
                    return Ok((Effect::Unconfirmed, Outcome::Refused(NO_PLACE.to_owned())));
                }
                let taken = match ground {
                    Ground::Background
                        if needs_foreground(System::HERE, target.drawn, act)
                            || goes_where_the_focus_is(*after, act) =>
                    {
                        Err(TaskFailure::NeedsForeground)
                    }
                    Ground::Background | Ground::Foreground => {
                        self.take(agent, *target, act, ground).await
                    }
                };
                match taken {
                    Err(TaskFailure::NeedsForeground) if aims_wrong(act) => {
                        Ok((Effect::Unconfirmed, Outcome::Refused(NO_PLACE.to_owned())))
                    }
                    taken => taken,
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "../tests/task.rs"]
mod tests;
