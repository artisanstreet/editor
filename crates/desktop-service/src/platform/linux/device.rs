mod channel;
#[expect(
    unsafe_code,
    reason = "the console keyboard mode is only readable through an ioctl"
)]
pub(super) mod console;
mod edid;
pub(super) mod input;
mod scanout;
pub(super) mod server;
mod touch;
mod wire;

pub use channel::{Channel, ChannelError};
pub use wire::{ReceiveWireError, SendWireError};

use serde::{Deserialize, Serialize};
use std::os::fd::OwnedFd;

pub const LAYOUT_RANGE: u16 = u16::MAX;
pub const CONTACTS: u8 = 10;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Connector(pub String);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Area {
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Light {
    Asleep,
    Lit(Area),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Output {
    pub connector: Connector,
    pub hardware: String,
    pub name: String,
    pub light: Light,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Slab {
    pub offset: u32,
    pub pitch: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Source {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Target {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Turn {
    #[default]
    None,
    Quarter,
    Half,
    ThreeQuarters,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Orientation {
    pub turn: Turn,
    pub mirror_x: bool,
    pub mirror_y: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Blend {
    #[default]
    Premultiplied,
    Coverage,
    Opaque,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Matrix {
    Bt601,
    #[default]
    Bt709,
    Bt2020,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Levels {
    #[default]
    Limited,
    Full,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Buffer {
    pub framebuffer: u32,
    pub format: u32,
    pub modifier: Option<u64>,
    pub area: Area,
    pub slabs: Vec<Slab>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Layer {
    pub buffer: Buffer,
    pub source: Source,
    pub target: Target,
    pub orientation: Orientation,
    pub blend: Blend,
    pub alpha: u16,
    pub matrix: Matrix,
    pub levels: Levels,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Spot {
    pub x: u32,
    pub y: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cursor {
    pub connector: Connector,
    pub layer: Layer,
    pub hotspot: Option<Spot>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Seen {
    pub outputs: Vec<Output>,
    pub cursor: Option<Cursor>,
    pub touches: u64,
    pub caps_lock: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Frame {
    pub area: Area,
    pub layers: Vec<Layer>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Place {
    pub x: u16,
    pub y: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
    Back,
    Forward,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Tip {
    Away,
    Near,
    Touching { pressure: u16 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stylus {
    pub place: Place,
    pub tip: Tip,
    pub tilt_x: i8,
    pub tilt_y: i8,
    pub eraser: bool,
    pub barrel: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Gesture {
    Key { code: u16, down: bool },
    Point(Place),
    Nudge { x: i32, y: i32 },
    Button { button: MouseButton, down: bool },
    Wheel { x: i32, y: i32 },
    Finger { contact: u8, place: Option<Place> },
    Pen(Stylus),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Ask {
    Look,
    Frame { connector: Connector },
    Act(Vec<Gesture>),
    Wake,
    Touches { beyond: Option<u64> },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
pub enum DeviceRefusal {
    #[error("another session is on the screen")]
    AnotherSession,
    #[error("this helper reaches the screen itself")]
    NotOffered,
    #[error("the display is asleep")]
    Asleep,
    #[error("the display is gone")]
    Gone,
    #[error("the display uses protected or unreadable picture memory")]
    Unreadable,
    #[error("the desktop service could not use the device")]
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Answer {
    Seen(Seen),
    Frame(Frame),
    Done,
    Touches(u64),
    Refused(DeviceRefusal),
}

#[derive(Debug)]
pub struct Pictured<T> {
    pub value: T,
    pub memory: Vec<OwnedFd>,
}
