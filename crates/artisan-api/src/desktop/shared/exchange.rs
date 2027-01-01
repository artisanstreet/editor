use super::{
    clipboard::{ClipboardCommand, ClipboardContent},
    control::{ControlCommand, Roster},
    cursor::{Cursor, CursorShape},
    display::{DisplayId, Displays},
    failure::{CaptureFailure, ClipboardFailure, ControlFailure, InputFailure, Refusal},
    input::Event,
    picture::{Codecs, Picture, PictureId},
    screen::{Access, Permission, Stage},
    version::{Version, Versions},
};
use crate::desktop::Quality;
use serde::{Deserialize, Serialize};
use std::num::NonZeroU32;

pub const SESSION_PATH: &str = "/desktop/session";

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SessionToken(String);

impl SessionToken {
    #[must_use]
    pub fn from_random(bytes: [u8; 32]) -> Self {
        Self(hex::encode(bytes))
    }
}

impl std::fmt::Debug for SessionToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SessionToken(redacted)")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum HostPlatform {
    Windows,
    Macos,
    Linux,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Capability {
    LockScreen,
    SignInScreen,
    ProtectedPrompts,
    SecureAttention,
    Touch,
    Pen,
    ClipboardText,
    ClipboardImages,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Setup {
    Ready { access: Access },
    ServiceMissing,
    ServiceOutdated,
    PermissionsMissing(Vec<Permission>),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Upkeep {
    #[default]
    Current,
    UpdateLater,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Host {
    pub platform: HostPlatform,
    pub setup: Setup,
    #[serde(default)]
    pub upkeep: Upkeep,
    pub capabilities: Vec<Capability>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Watch {
    Paused,
    Display {
        display: DisplayId,
        quality: Quality,
        mbps: Option<NonZeroU32>,
        codecs: Codecs,
        shown: Option<PictureId>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Start {
    Continue,
    Afresh,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Command {
    Input(Vec<Event>),
    Control(ControlCommand),
    Clipboard(ClipboardCommand),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Request {
    Hello {
        versions: Versions,
    },
    Open {
        version: Version,
        name: String,
    },
    Exchange {
        session: SessionToken,
        sequence: u64,
        commands: Vec<Command>,
        watch: Watch,
    },
    Look {
        session: SessionToken,
        turn: u64,
        start: Start,
        watch: Watch,
    },
    Close {
        session: SessionToken,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Notice {
    Input(InputFailure),
    Control(ControlFailure),
    ControlDeclined,
    Clipboard(ClipboardFailure),
    Capture(CaptureFailure),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Update {
    pub sequence: u64,
    pub stage: Stage,
    pub displays: Option<Displays>,
    pub roster: Roster,
    pub cursor: Cursor,
    pub shape: Option<CursorShape>,
    pub picture: Option<Picture>,
    pub clipboard: Option<ClipboardContent>,
    pub notices: Vec<Notice>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Reply {
    Welcome { version: Version, host: Host },
    Opened { session: SessionToken },
    AwaitingApproval { sequence: u64, seconds_left: u16 },
    Update(Box<Update>),
    Closed,
    Refused(Refusal),
}
