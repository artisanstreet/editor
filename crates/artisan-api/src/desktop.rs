use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Default, Deserialize, Serialize, PartialEq, Eq, Debug)]
pub enum Support {
    #[default]
    Unreported,
    Unsupported,
    MacSetupRequired,
    Mac,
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

#[derive(Clone, Copy, Deserialize, Serialize, Debug)]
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
    #[error("Remote desktop over ADR requires a verified Plus subscription.")]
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
    #[error("The Mac could not capture its display.")]
    Capture,
}

#[derive(Deserialize, Serialize)]
pub enum Reply {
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
