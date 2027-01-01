use serde::{Deserialize, Serialize};

pub mod computer;
pub mod keys;
pub mod shared;

#[derive(Clone, Copy, Default, Deserialize, Serialize, PartialEq, Eq, Debug)]
pub enum Support {
    #[default]
    Unreported,
    Unsupported,
    MacSetupRequired,
    Mac,
    Wayland,
    Windows,
}

impl Support {
    #[must_use]
    pub const fn advertised(self, approval: bool) -> Self {
        match self {
            Self::Windows | Self::Wayland if !approval => Self::Unsupported,
            Self::Mac
            | Self::MacSetupRequired
            | Self::Unreported
            | Self::Unsupported
            | Self::Windows
            | Self::Wayland => self,
        }
    }

    pub const fn keyboard(self, mode: Keyboard) -> Keyboard {
        match (self, mode) {
            (Self::Windows | Self::Wayland, Keyboard::Familiar) => Keyboard::Native,
            _ => mode,
        }
    }
}

#[derive(Clone, Copy, Default, Deserialize, Serialize, PartialEq, Eq, Debug)]
pub enum Quality {
    #[default]
    Clarity,
    Balanced,
    Competitive,
    Native,
}

#[derive(Clone, Copy, Default, Deserialize, Serialize, PartialEq, Eq, Debug)]
pub enum Keyboard {
    #[default]
    Familiar,
    Native,
    Physical,
}

#[derive(Clone, Copy, Deserialize, Serialize, Debug, PartialEq, Eq)]
pub enum Button {
    Left,
    Right,
    Middle,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(tag = "kind")]
pub enum Input {
    ReadClipboard,
    WriteClipboard {
        text: String,
    },
    Text {
        text: String,
    },
    Key {
        code: u16,
        flags: u8,
        down: bool,
    },
    Move {
        x: u32,
        y: u32,
    },
    Click {
        x: u32,
        y: u32,
        button: Button,
        down: bool,
    },
    Wheel {
        x: i32,
        y: i32,
    },
    Reset,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct Poll {
    pub capture: bool,
    pub mbps: Option<u32>,
    pub quality: Quality,
    pub keyboard: Keyboard,
    pub events: Vec<Input>,
}

#[derive(Deserialize, Serialize)]
pub enum Request {
    Open,
    Update {
        session: String,
        sequence: u64,
        poll: Poll,
    },
    Close {
        session: String,
    },
}

#[derive(Deserialize, Serialize)]
pub struct Tile {
    pub x: u32,
    pub y: u32,
    pub pixels: String,
}

impl Tile {
    pub fn decode(&self) -> Result<Vec<u8>, base64::DecodeError> {
        use base64::Engine as _;
        base64::engine::general_purpose::STANDARD.decode(&self.pixels)
    }
}

#[derive(Deserialize, Serialize)]
pub struct CopyRows {
    pub x: u32,
    pub y: u32,
    pub source: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Deserialize, Serialize)]
pub struct Frame {
    pub clipboard: Option<String>,
    pub copies: Vec<CopyRows>,
    pub width: u32,
    pub height: u32,
    pub tiles: Vec<Tile>,
}

#[derive(Deserialize, Serialize, Debug, thiserror::Error)]
pub enum Failure {
    #[error("Remote desktop over ADR requires the ADR extension.")]
    PlusRequired,
    #[error("Install Artisan Screen on the Mac to enable remote desktop.")]
    Disabled,
    #[error("Allow screen recording and accessibility for Artisan Screen on the Mac.")]
    Permissions,
    #[error("This host does not support desktop sharing.")]
    Unsupported,
    #[error("Another viewer is using this desktop.")]
    Busy,
    #[error("The desktop session expired.")]
    Expired,
    #[error("The person at the computer declined or stopped screen sharing.")]
    Declined,
    #[error("The request timed out. Ask someone at the computer to approve it, then reconnect.")]
    ApprovalExpired,
    #[error("Sign in to an interactive desktop on the host and try again.")]
    DesktopUnavailable,
    #[error(
        "Use a Wayland session with PipeWire and a desktop portal that allows screen sharing and remote input."
    )]
    PortalUnavailable,
    #[error("The host could not send input. Reconnect and allow keyboard and pointer access.")]
    Input,
    #[error("The host could not capture its display.")]
    Capture,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, thiserror::Error)]
pub enum ClipboardError {
    #[error("The shared desktop did not grant clipboard access.")]
    Denied,
    #[error("Clipboard sharing is unavailable for this session. Try reconnecting to the computer.")]
    Unsupported,
    #[error("The remote clipboard does not contain text.")]
    Empty,
    #[error("The remote clipboard text exceeds 64 KB.")]
    TooLarge,
    #[error("The remote clipboard could not be accessed. Try again.")]
    Unavailable,
}

#[derive(Deserialize, Serialize)]
pub enum Reply {
    AwaitingApproval,
    ClipboardFailed(ClipboardError),
    Opened(String),
    Frame(Frame),
    Closed,
    Failed(Failure),
}

macro_rules! private_debug {
    ($($name:ident),+) => {
        $(impl std::fmt::Debug for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.debug_struct(stringify!($name)).finish_non_exhaustive()
            }
        })+
    };
}

private_debug!(Input, Poll, Request, Tile, CopyRows, Frame, Reply);

pub const SETTINGS_KEY: &str = "remote_desktops";
#[derive(Clone, Copy, Default, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub enum LayoutKeys {
    #[default]
    Familiar,
    Native,
    Physical,
    Custom,
}
impl LayoutKeys {
    pub const fn mode(self) -> Keyboard {
        match self {
            Self::Familiar => Keyboard::Familiar,
            Self::Native | Self::Custom => Keyboard::Native,
            Self::Physical => Keyboard::Physical,
        }
    }
}
#[derive(Clone, Default, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Preferences {
    pub quality: Quality,
    pub keyboard: LayoutKeys,
    pub bindings: Vec<(Chord, Chord)>,
    pub limit: Limit,
    pub actual: bool,
    #[serde(skip_serializing_if = "Touch::is_direct")]
    pub touch: Touch,
}

#[derive(Clone, Copy, Default, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub enum Touch {
    #[default]
    Direct,
    Trackpad,
}

impl Touch {
    #[must_use]
    #[expect(
        clippy::trivially_copy_pass_by_ref,
        reason = "serde passes the field by reference when it decides whether to skip it"
    )]
    pub const fn is_direct(&self) -> bool {
        matches!(self, Self::Direct)
    }
}

#[derive(Clone, Copy, Default, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub enum Limit {
    #[default]
    Unlimited,
    Ten,
    Fifty,
    Hundred,
}

impl Limit {
    pub const fn mbps(self) -> Option<u32> {
        match self {
            Self::Unlimited => None,
            Self::Ten => Some(10),
            Self::Fifty => Some(50),
            Self::Hundred => Some(100),
        }
    }
}

pub const PRINTABLE: &str = "asdfhgzxcv\0bqwerty123465=97-80]ou[ip\0lj'k;\\,/nm.\0 \u{60}";
pub const FUNCTIONS: [u16; 20] = [
    122, 120, 99, 118, 96, 97, 98, 100, 101, 109, 103, 111, 105, 107, 113, 106, 64, 79, 80, 90,
];

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Chord {
    pub code: u16,
    pub flags: u8,
}

impl Chord {
    pub fn label(self) -> String {
        let mut name = String::new();
        for (mask, modifier) in [(2, "Ctrl"), (4, "Alt"), (1, "Shift"), (8, "Win")] {
            if self.flags & mask != 0 {
                name.push_str(modifier);
                name.push_str(" + ");
            }
        }
        let key = match self.code {
            36 => "Enter",
            48 => "Tab",
            49 => "Space",
            51 => "Backspace",
            53 => "Esc",
            115 => "Home",
            119 => "End",
            117 => "Delete",
            116 => "Page up",
            121 => "Page down",
            123 => "Left",
            124 => "Right",
            125 => "Down",
            126 => "Up",
            code => {
                if let Some(index) = FUNCTIONS.iter().position(|key| *key == code) {
                    return format!("{name}F{}", index + 1);
                }
                if let Some(c) = PRINTABLE
                    .chars()
                    .nth(usize::from(code))
                    .filter(|&c| c != '\0')
                {
                    name.push(c.to_ascii_uppercase());
                    return name;
                }
                return format!("{name}Key {code}");
            }
        };
        name.push_str(key);
        name
    }
}
