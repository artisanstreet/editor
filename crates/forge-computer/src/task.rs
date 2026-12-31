use crate::{
    command::{Button, Direction},
    driver::{Answer, Driver, Gone},
    keys::Chord,
    screen::{Area, Point},
};
use forge_desktop::shared::{Computer, Effect, Ground, TaskFailure};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::{
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

const DRAG_MS: u32 = 400;
const COME_FORWARD: Duration = Duration::from_millis(200);
const NOTCHES_IN_A_PAGE: u16 = 3;
const NO_FOCUS: &str = "The keyboard focus didn't reach this, so nothing was sent. Aim at the field itself, or click it by its coordinates first.";
const NO_PLACE: &str = "The app doesn't say where this element is, so nothing was done. Look with a picture and use its coordinates.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum System {
    Windows,
    Macos,
    Linux,
}

impl Act {
    pub(crate) const fn aim(&mut self) -> Option<&mut Aim> {
        match self {
            Self::Click { aim, .. }
            | Self::Scroll { aim, .. }
            | Self::Type {
                into: Some(aim), ..
            } => Some(aim),
            Self::Type { into: None, .. }
            | Self::Set { .. }
            | Self::Keys(_)
            | Self::Drag { .. }
            | Self::Menu(_) => None,
        }
    }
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Next {
    Anything,
    GoesToFocus,
    ChoosesFromIt,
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
        within: Option<String>,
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
        next: Next,
    },
    HandBack,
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
    NoSuchMenu(String),
    NoDirectWay(String),
    ByHand,
    Refused(String),
}

fn needs_foreground(system: System, drawn: Drawn, act: &Act) -> bool {
    match (system, act) {
        (System::Windows, Act::Drag { .. } | Act::Menu(_) | Act::Keys(_))
        | (System::Linux, Act::Menu(_)) => true,
        (System::Windows, Act::Click { button, aim, .. }) => {
            *button != Button::Left || (drawn == Drawn::Web && matches!(aim, Aim::Pixel(_)))
        }
        (System::Windows, Act::Type { into, .. }) => into.is_none(),
        (System::Windows, Act::Scroll { within, .. }) => within.is_none(),
        (System::Linux, Act::Set { token, .. }) => token.is_empty(),
        (System::Linux, Act::Click { aim, button, count }) => {
            !matches!(
                aim,
                Aim::Element {
                    pressable: true,
                    ..
                }
            ) || *button != Button::Left
                || *count != 1
        }
        (System::Macos, Act::Keys(chord)) => drawn == Drawn::Web && !chord.plain(),
        (System::Windows, Act::Set { .. }) | (System::Macos | System::Linux, _) => false,
    }
}

fn sleeps_while_covered(system: System, drawn: Drawn, act: &Act) -> bool {
    system == System::Macos && drawn == Drawn::Web && matches!(act, Act::Set { .. })
}

fn raised_first(system: System, drawn: Drawn, next: Next) -> bool {
    match system {
        System::Windows => true,
        System::Macos => drawn == Drawn::Web || next == Next::ChoosesFromIt,
        System::Linux => false,
    }
}

fn must_keep_the_focus(system: System, next: Next, act: &Act) -> bool {
    match next {
        Next::Anything => false,
        Next::GoesToFocus => {
            system != System::Macos && matches!(act, Act::Click { .. } | Act::Type { .. })
        }
        Next::ChoosesFromIt => true,
    }
}

fn goes_where_the_focus_is(after: Ground, act: &Act) -> bool {
    after == Ground::Foreground && matches!(act, Act::Type { into: None, .. } | Act::Keys(_))
}

fn goes_by_hand(system: System, act: &Act) -> bool {
    match (system, act) {
        (
            System::Linux,
            Act::Click {
                aim:
                    Aim::Element {
                        at: Whereabouts::Unknown | Whereabouts::Misreported,
                        pressable: true,
                        ..
                    },
                button: Button::Left,
                count: 1,
            },
        )
        | (System::Windows | System::Macos, _) => false,
        (System::Linux, Act::Set { token, .. }) => token.is_empty(),
        (
            System::Linux,
            Act::Click { .. }
            | Act::Type { .. }
            | Act::Keys(_)
            | Act::Scroll { .. }
            | Act::Drag { .. }
            | Act::Menu(_),
        ) => true,
    }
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

const fn pages(notches: u16) -> u16 {
    notches.div_ceil(NOTCHES_IN_A_PAGE)
}

fn scrolled_at(
    arguments: &mut Map<String, Value>,
    aim: &Aim,
    list: Option<&str>,
    notches: u16,
) -> u16 {
    if let Some(token) = list {
        arguments.insert("element_token".to_owned(), json!(token));
        return pages(notches);
    }
    if let Aim::Element {
        at: Whereabouts::Centre(centre),
        ..
    } = aim
    {
        point(arguments, *centre);
    } else {
        aimed(arguments, aim);
    }
    notches
}

fn order(system: System, target: Target, ground: Ground, act: &Act) -> (&'static str, Value) {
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
            count: 1,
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
            if system == System::Macos {
                arguments.remove("delivery_mode");
            }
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
            within,
            direction: toward,
            amount,
        } => {
            let list = within
                .as_deref()
                .filter(|_| system == System::Windows && ground == Ground::Background);
            let amount = scrolled_at(&mut arguments, aim, list, *amount);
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
                    "menu_path_unavailable" => Outcome::NoSuchMenu(text),
                    "set_value_unavailable" => Outcome::NoDirectWay(text),
                    "foreground_unavailable" => Outcome::Refused(NO_FOCUS.to_owned()),
                    code if stale(code) => Outcome::Stale,
                    _ => Outcome::Refused(text),
                },
            ))
        }
    }
}

impl Pilot {
    pub(crate) fn new(driver: Arc<Driver>) -> Self {
        Self {
            driver,
            front: Mutex::new(Front::AsFound),
        }
    }

    fn front(&self) -> MutexGuard<'_, Front> {
        self.front.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn raise(&self, agent: &str, target: Target) -> Result<(), TaskFailure> {
        if *self.front() != Front::AsFound {
            return Ok(());
        }
        let arguments = json!({ "pid": target.process, "window_id": target.window });
        match self
            .driver
            .call(agent, "bring_to_front", &arguments)
            .await?
        {
            Answer::Done { data, .. } => {
                if let Some(back_to) = window_before(&data).filter(|back| *back != target.window) {
                    *self.front() = Front::Lent { back_to };
                    tokio::time::sleep(COME_FORWARD).await;
                }
            }
            Answer::Failed { text, .. } => {
                tracing::info!(window = target.window, text, "keep a window in front");
            }
        }
        Ok(())
    }

    fn lend(&self, back_to: u64) {
        let mut front = self.front();
        if *front == Front::AsFound {
            *front = Front::Lent { back_to };
        }
    }

    pub(crate) fn lent(&self) -> bool {
        *self.front() != Front::AsFound
    }

    pub(crate) fn system(&self) -> System {
        self.driver.system()
    }

    pub(crate) async fn face(&self, agent: &str, target: Target) -> Result<Vec<Area>, FaceFailure> {
        let arguments = json!({ "pid": target.process, "window_id": target.window });
        match self
            .driver
            .call(agent, "bring_to_front", &arguments)
            .await?
        {
            Answer::Done { data, .. } => {
                if let Some(back_to) = window_before(&data).filter(|back| *back != target.window) {
                    self.lend(back_to);
                    tokio::time::sleep(COME_FORWARD).await;
                }
                let raised: Raised = serde_json::from_value(data).map_err(|error| {
                    tracing::warn!(%error, window = target.window, "read what is above a window");
                    FaceFailure::Stayed
                })?;
                Ok(raised.above)
            }
            Answer::Failed { code, text, .. } => {
                tracing::info!(window = target.window, text, "bring a window to the front");
                Err(match code.as_deref() {
                    Some("front_needs_sign_in") => FaceFailure::NeedsSignIn(text),
                    Some(_) | None => FaceFailure::Stayed,
                })
            }
        }
    }

    async fn hand_back(&self, agent: &str, back_to: u64) -> Result<(), TaskFailure> {
        *self.front() = Front::AsFound;
        let arguments = json!({ "pid": 0, "window_id": back_to });
        if let Answer::Failed { text, .. } = self
            .driver
            .call(agent, "bring_to_front", &arguments)
            .await?
        {
            tracing::info!(window = back_to, text, "give the front back to a window");
        }
        Ok(())
    }

    async fn run(
        &self,
        agent: &str,
        target: Target,
        act: &Act,
        ground: Ground,
    ) -> Result<(Effect, Outcome), TaskFailure> {
        let (tool, arguments) = order(self.driver.system(), target, ground, act);
        settled(self.driver.call(agent, tool, &arguments).await?, ground)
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
            ) if self.driver.system() == System::Macos => {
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

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum FaceFailure {
    #[error("This window couldn't be brought to the front, so nothing was sent.")]
    Stayed,
    #[error("{0}")]
    NeedsSignIn(String),
    #[error(transparent)]
    Gone(#[from] Gone),
}

impl From<Gone> for TaskFailure {
    fn from(Gone: Gone) -> Self {
        Self::HelperGone
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Front {
    AsFound,
    Lent { back_to: u64 },
}

#[derive(Debug)]
pub(crate) struct Pilot {
    driver: Arc<Driver>,
    front: Mutex<Front>,
}

#[derive(Debug, Deserialize)]
struct Raised {
    #[serde(default)]
    above: Vec<Area>,
}

fn window_before(data: &Value) -> Option<u64> {
    let before = data.get("previous_fg_hwnd")?.as_str()?;
    u64::from_str_radix(before.strip_prefix("0x")?, 16)
        .ok()
        .filter(|window| *window != 0)
}

impl Computer for Pilot {
    type Task = Task;
    type Outcome = Outcome;

    async fn perform(&self, task: &Task, ground: Ground) -> Result<(Effect, Outcome), TaskFailure> {
        let agent = &task.agent;
        match &task.job {
            Job::Ask { tool, arguments } => {
                settled(self.driver.call(agent, tool, arguments).await?, ground)
            }
            Job::HandBack => {
                let front = *self.front();
                match (front, ground) {
                    (Front::AsFound, _) => {}
                    (Front::Lent { .. }, Ground::Background) => {
                        return Err(TaskFailure::NeedsForeground);
                    }
                    (Front::Lent { back_to }, Ground::Foreground) => {
                        self.hand_back(agent, back_to).await?;
                    }
                }
                Ok((
                    Effect::Unconfirmed,
                    Outcome::Done {
                        data: Value::Null,
                        picture: None,
                    },
                ))
            }
            Job::Act {
                target,
                act,
                after,
                next,
            } => {
                if needs_a_place(act) {
                    return Ok((Effect::Unconfirmed, Outcome::Refused(NO_PLACE.to_owned())));
                }
                let taken = match ground {
                    Ground::Background
                        if needs_foreground(self.driver.system(), target.drawn, act)
                            || goes_where_the_focus_is(*after, act)
                            || must_keep_the_focus(self.driver.system(), *next, act) =>
                    {
                        Err(TaskFailure::NeedsForeground)
                    }
                    Ground::Background => match self.take(agent, *target, act, ground).await {
                        Ok((_, Outcome::Refused(_)))
                            if sleeps_while_covered(self.driver.system(), target.drawn, act) =>
                        {
                            Err(TaskFailure::NeedsForeground)
                        }
                        taken => taken,
                    },
                    Ground::Foreground if goes_by_hand(self.driver.system(), act) => {
                        Ok((Effect::Unconfirmed, Outcome::ByHand))
                    }
                    Ground::Foreground => {
                        if raised_first(self.driver.system(), target.drawn, *next) {
                            self.raise(agent, *target).await?;
                        }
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
