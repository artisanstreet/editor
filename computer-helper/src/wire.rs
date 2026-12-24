use serde::{Deserialize, Serialize};
use serde_json::{Value, value::RawValue};

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Order {
    Call(Call),
    Withdraw { id: u64 },
    Leave { agent: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tool {
    BringToFront,
    Click,
    ClipboardRead,
    ClipboardWrite,
    DoubleClick,
    Drag,
    GetWindowState,
    Hotkey,
    InvokeMenu,
    LaunchApp,
    ListApps,
    ListWindows,
    PressKey,
    RightClick,
    Scroll,
    SetValue,
    TypeText,
}

impl Tool {
    pub const fn name(self) -> &'static str {
        match self {
            Self::BringToFront => "bring_to_front",
            Self::Click => "click",
            Self::ClipboardRead => "clipboard_read",
            Self::ClipboardWrite => "clipboard_write",
            Self::DoubleClick => "double_click",
            Self::Drag => "drag",
            Self::GetWindowState => "get_window_state",
            Self::Hotkey => "hotkey",
            Self::InvokeMenu => "invoke_menu",
            Self::LaunchApp => "launch_app",
            Self::ListApps => "list_apps",
            Self::ListWindows => "list_windows",
            Self::PressKey => "press_key",
            Self::RightClick => "right_click",
            Self::Scroll => "scroll",
            Self::SetValue => "set_value",
            Self::TypeText => "type_text",
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct Call {
    pub id: u64,
    pub agent: String,
    pub tool: Tool,
    pub arguments: Box<RawValue>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Report {
    Ready,
    Answer(Answer),
}

#[derive(Debug, Serialize)]
pub struct Answer {
    pub id: u64,
    pub outcome: Outcome,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Done {
        data: Value,
        picture: Option<String>,
    },
    Failed {
        code: Option<String>,
        text: String,
        data: Value,
    },
}
