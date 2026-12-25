use crate::{
    outline::Ref,
    screen::{Area, Point},
};
use forge_runs::Refused;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::time::Duration;

const ITEMS: usize = 300;
const ITEMS_MAX: usize = 3000;
const STEPS_MAX: usize = 30;
const TEXT_MAX: usize = 20_000;
const SCROLL_MAX: u16 = 50;
const WAIT: Duration = Duration::from_secs(5);
const WAIT_MAX: Duration = Duration::from_secs(20);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub(crate) struct WindowId(u32);

impl WindowId {
    pub(crate) const fn new(number: u32) -> Self {
        Self(number)
    }
}

impl std::fmt::Display for WindowId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "w{}", self.0)
    }
}

impl From<WindowId> for String {
    fn from(id: WindowId) -> Self {
        id.to_string()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{0:?} isn't a window. Windows look like w3 and come from windows or open.")]
pub(crate) struct NotAWindow(String);

impl TryFrom<String> for WindowId {
    type Error = NotAWindow;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        match text.trim().strip_prefix('w').map(str::parse) {
            Some(Ok(number)) => Ok(Self(number)),
            Some(Err(_)) | None => Err(NotAWindow(text)),
        }
    }
}

impl Serialize for Ref {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Ref {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub(crate) enum Spot {
    Ref(Ref),
    At(Point),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Button {
    #[default]
    Left,
    Right,
    Middle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Direction {
    Up,
    Down,
    Left,
    Right,
}

const fn once() -> u8 {
    1
}

const fn notches() -> u16 {
    5
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Step {
    Click {
        on: Spot,
        #[serde(default)]
        button: Button,
        #[serde(default = "once")]
        count: u8,
    },
    Type {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        on: Option<Ref>,
    },
    Set {
        on: Ref,
        value: String,
    },
    Keys {
        keys: String,
    },
    Scroll {
        on: Spot,
        direction: Direction,
        #[serde(default = "notches")]
        amount: u16,
    },
    Drag {
        from: Spot,
        to: Spot,
    },
    Menu {
        path: Vec<String>,
    },
    Wait {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        #[serde(default)]
        gone: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ms: Option<u64>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Detail {
    All,
    Changes,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "clipboard", rename_all = "snake_case")]
pub(crate) enum Clipboard {
    Read {},
    Write { text: String },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "command", rename_all = "snake_case")]
pub(crate) enum Command {
    Windows {
        app: Option<String>,
    },
    Find {
        app: String,
    },
    Open {
        app: String,
        with: Vec<String>,
    },
    Name {
        window: WindowId,
    },
    Look {
        window: WindowId,
        detail: Detail,
        query: Option<String>,
        items: usize,
        picture: bool,
        area: Option<Area>,
    },
    Act {
        window: WindowId,
        steps: Vec<Step>,
        picture: bool,
    },
    Screen {
        display: Option<String>,
        area: Option<Area>,
    },
    Clipboard(Clipboard),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Request {
    Run(Command),
    Handoff { message: String },
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Call {
    pub(crate) host: Option<String>,
    pub(crate) request: Request,
}

#[derive(Deserialize)]
struct WindowsArgs {
    app: Option<String>,
}

#[derive(Deserialize)]
struct OpenArgs {
    app: String,
    #[serde(default)]
    with: Vec<String>,
}

#[derive(Deserialize)]
struct LookArgs {
    window: WindowId,
    query: Option<String>,
    #[serde(default)]
    changes: bool,
    max_items: Option<usize>,
    screenshot: Option<bool>,
    area: Option<Area>,
}

#[derive(Deserialize)]
struct ActArgs {
    window: WindowId,
    steps: Vec<Step>,
    screenshot: Option<bool>,
}

#[derive(Deserialize)]
struct ScreenArgs {
    display: Option<String>,
    area: Option<Area>,
}

#[derive(Deserialize)]
struct ClipboardArgs {
    text: Option<String>,
}

#[derive(Deserialize)]
struct HandoffArgs {
    message: String,
}

fn read<T: DeserializeOwned>(tool: &str, arguments: Value) -> Result<T, Refused> {
    serde_json::from_value(arguments).map_err(|error| Refused(format!("{tool}: {error}")))
}

fn filled(text: Option<String>) -> Option<String> {
    text.map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty())
}

fn needed(text: &str, what: &str) -> Result<String, Refused> {
    filled(Some(text.to_owned())).ok_or_else(|| Refused(format!("{what} is empty")))
}

impl Step {
    pub(crate) fn uses_picture(&self) -> bool {
        match self {
            Self::Drag { .. } => true,
            Self::Click { .. }
            | Self::Scroll { .. }
            | Self::Type { .. }
            | Self::Set { .. }
            | Self::Keys { .. }
            | Self::Menu { .. }
            | Self::Wait { .. } => self.by_sight(),
        }
    }

    pub(crate) fn by_sight(&self) -> bool {
        match self {
            Self::Click { on, .. } | Self::Scroll { on, .. } => matches!(on, Spot::At(_)),
            Self::Drag { from, to } => matches!(from, Spot::At(_)) || matches!(to, Spot::At(_)),
            Self::Type { .. }
            | Self::Set { .. }
            | Self::Keys { .. }
            | Self::Menu { .. }
            | Self::Wait { .. } => false,
        }
    }

    pub(crate) fn patience(&self) -> Duration {
        match self {
            Self::Wait { text, ms, .. } => ms
                .map_or(
                    if text.is_some() { WAIT } else { Duration::ZERO },
                    Duration::from_millis,
                )
                .min(WAIT_MAX),
            Self::Click { .. }
            | Self::Type { .. }
            | Self::Set { .. }
            | Self::Keys { .. }
            | Self::Scroll { .. }
            | Self::Drag { .. }
            | Self::Menu { .. } => Duration::ZERO,
        }
    }

    fn check(&self) -> Result<(), &'static str> {
        match self {
            Self::Click { count, .. } if !(1..=3).contains(count) => Err("count is 1, 2 or 3"),
            Self::Type { text, .. } | Self::Set { value: text, .. } if text.len() > TEXT_MAX => {
                Err("text is longer than 20000 bytes; split it, or use the clipboard")
            }
            Self::Type { text, .. } if text.is_empty() => Err("text is empty"),
            Self::Keys { keys } => crate::keys::Chord::parse(keys).map(drop),
            Self::Scroll { amount, .. } if !(1..=SCROLL_MAX).contains(amount) => {
                Err("amount is between 1 and 50")
            }
            Self::Menu { path } if path.is_empty() => Err("path is empty"),
            Self::Wait {
                text: None,
                ms: None,
                ..
            } => Err("wait needs text or ms"),
            Self::Wait {
                text: None,
                gone: true,
                ..
            } => Err("gone needs text"),
            Self::Click { .. }
            | Self::Type { .. }
            | Self::Set { .. }
            | Self::Scroll { .. }
            | Self::Drag { .. }
            | Self::Menu { .. }
            | Self::Wait { .. } => Ok(()),
        }
    }
}

fn steps(steps: Vec<Step>) -> Result<Vec<Step>, Refused> {
    if steps.is_empty() {
        return Err(Refused("steps is empty".to_owned()));
    }
    if steps.len() > STEPS_MAX {
        return Err(Refused(format!(
            "{} steps is too many; send at most {STEPS_MAX} at a time",
            steps.len()
        )));
    }
    for (position, step) in steps.iter().enumerate() {
        step.check()
            .map_err(|reason| Refused(format!("step {}: {reason}. Nothing ran.", position + 1)))?;
    }
    Ok(steps)
}

impl Call {
    pub(crate) fn parse(tool: &str, mut arguments: Value) -> Result<Self, Refused> {
        let host = match arguments
            .as_object_mut()
            .and_then(|given| given.remove("host"))
        {
            None | Some(Value::Null) => None,
            Some(Value::String(name)) => filled(Some(name)),
            Some(Value::Bool(_) | Value::Number(_) | Value::Array(_) | Value::Object(_)) => {
                return Err(Refused("host is the name of a computer".to_owned()));
            }
        };
        Ok(Self {
            host,
            request: Request::parse(tool, arguments)?,
        })
    }
}

impl Request {
    fn parse(tool: &str, arguments: Value) -> Result<Self, Refused> {
        let arguments = if arguments.is_null() {
            Value::Object(serde_json::Map::new())
        } else {
            arguments
        };
        Ok(Self::Run(match tool {
            "windows" => Command::Windows {
                app: filled(read::<WindowsArgs>(tool, arguments)?.app),
            },
            "open" => {
                let OpenArgs { app, with } = read(tool, arguments)?;
                Command::Open {
                    app: needed(&app, "app")?,
                    with,
                }
            }
            "look" => {
                let asked: LookArgs = read(tool, arguments)?;
                Command::Look {
                    window: asked.window,
                    detail: if asked.changes {
                        Detail::Changes
                    } else {
                        Detail::All
                    },
                    query: filled(asked.query),
                    items: asked.max_items.unwrap_or(ITEMS).clamp(1, ITEMS_MAX),
                    picture: asked.area.is_some() || asked.screenshot.unwrap_or(true),
                    area: asked.area,
                }
            }
            "act" => {
                let asked: ActArgs = read(tool, arguments)?;
                let steps = steps(asked.steps)?;
                Command::Act {
                    window: asked.window,
                    picture: asked
                        .screenshot
                        .unwrap_or_else(|| steps.iter().any(Step::uses_picture)),
                    steps,
                }
            }
            "screen" => {
                let ScreenArgs { display, area } = read(tool, arguments)?;
                Command::Screen {
                    display: filled(display),
                    area,
                }
            }
            "clipboard" => Command::Clipboard(match read::<ClipboardArgs>(tool, arguments)?.text {
                Some(text) => Clipboard::Write { text },
                None => Clipboard::Read {},
            }),
            "handoff" => {
                return Ok(Self::Handoff {
                    message: needed(&read::<HandoffArgs>(tool, arguments)?.message, "message")?,
                });
            }
            other => return Err(Refused(format!("There is no tool called {other}."))),
        }))
    }
}

#[cfg(test)]
#[path = "../tests/command.rs"]
mod tests;
