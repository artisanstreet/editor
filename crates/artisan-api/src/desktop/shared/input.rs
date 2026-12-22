use super::display::{DisplayId, Extent};
use serde::{Deserialize, Serialize};
use std::num::NonZeroU8;

const TYPED_LIMIT: usize = 16 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum InvalidEvent {
    #[error("{0:#06x} is not a keyboard key")]
    Key(u16),
    #[error("{0:#04x} contains unknown modifier keys")]
    Modifiers(u8),
    #[error("typed text contains control characters")]
    ControlCharacters,
    #[error("typed text is {bytes} bytes, more than 16 KB")]
    TextLength { bytes: usize },
    #[error("a pen pressure of {0} is above 1024")]
    Pressure(u16),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "u16", into = "u16")]
pub struct PhysicalKey(u16);

impl PhysicalKey {
    #[must_use]
    pub const fn usage(self) -> u16 {
        self.0
    }
}

impl TryFrom<u16> for PhysicalKey {
    type Error = InvalidEvent;

    fn try_from(usage: u16) -> Result<Self, InvalidEvent> {
        match usage {
            0x04..=0xa4 | 0xe0..=0xe7 => Ok(Self(usage)),
            _ => Err(InvalidEvent::Key(usage)),
        }
    }
}

impl From<PhysicalKey> for u16 {
    fn from(key: PhysicalKey) -> Self {
        key.0
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "u8", into = "u8")]
pub struct Modifiers(u8);

impl Modifiers {
    pub const NONE: Self = Self(0);
    pub const SHIFT: Self = Self(1);
    pub const CONTROL: Self = Self(2);
    pub const ALT: Self = Self(4);
    pub const META: Self = Self(8);

    #[must_use]
    pub const fn with(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    #[must_use]
    pub const fn has(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    pub fn keys(self) -> impl Iterator<Item = PhysicalKey> {
        [
            (Self::CONTROL, PhysicalKey(0xe0)),
            (Self::SHIFT, PhysicalKey(0xe1)),
            (Self::ALT, PhysicalKey(0xe2)),
            (Self::META, PhysicalKey(0xe3)),
        ]
        .into_iter()
        .filter(move |(modifier, _)| self.has(*modifier))
        .map(|(_, key)| key)
    }
}

impl TryFrom<u8> for Modifiers {
    type Error = InvalidEvent;

    fn try_from(bits: u8) -> Result<Self, InvalidEvent> {
        if bits > 15 {
            return Err(InvalidEvent::Modifiers(bits));
        }
        Ok(Self(bits))
    }
}

impl From<Modifiers> for u8 {
    fn from(modifiers: Modifiers) -> Self {
        modifiers.0
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct TypedText(String);

impl TypedText {
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for TypedText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "TypedText({} bytes)", self.0.len())
    }
}

impl TryFrom<String> for TypedText {
    type Error = InvalidEvent;

    fn try_from(text: String) -> Result<Self, InvalidEvent> {
        if text.len() > TYPED_LIMIT {
            return Err(InvalidEvent::TextLength { bytes: text.len() });
        }
        if text.chars().any(char::is_control) {
            return Err(InvalidEvent::ControlCharacters);
        }
        Ok(Self(text))
    }
}

impl From<TypedText> for String {
    fn from(text: TypedText) -> Self {
        text.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct At {
    pub display: DisplayId,
    pub x: u32,
    pub y: u32,
}

impl At {
    #[must_use]
    pub fn within(self, extent: Extent) -> Self {
        Self {
            x: self.x.min(extent.width.saturating_sub(1)),
            y: self.y.min(extent.height.saturating_sub(1)),
            ..self
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Button {
    Left,
    Right,
    Middle,
    Back,
    Forward,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ButtonChange {
    Down { clicks: NonZeroU8 },
    Up,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum KeyChange {
    Down,
    Repeat,
    Up,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Wheel {
    Notches120 { x: i32, y: i32 },
    Pixels { x: i32, y: i32 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Phase {
    Hover,
    Down,
    Move,
    Up,
    Cancel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "u16", into = "u16")]
pub struct Pressure(u16);

impl TryFrom<u16> for Pressure {
    type Error = InvalidEvent;

    fn try_from(level: u16) -> Result<Self, InvalidEvent> {
        if level > 1024 {
            return Err(InvalidEvent::Pressure(level));
        }
        Ok(Self(level))
    }
}

impl From<Pressure> for u16 {
    fn from(pressure: Pressure) -> Self {
        pressure.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pen {
    pub pressure: Pressure,
    pub tilt_x: i8,
    pub tilt_y: i8,
    pub eraser: bool,
    pub barrel: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Event {
    Key {
        key: PhysicalKey,
        change: KeyChange,
        modifiers: Modifiers,
    },
    Text(TypedText),
    Move {
        at: At,
    },
    MoveBy {
        x: i32,
        y: i32,
    },
    Button {
        at: At,
        button: Button,
        change: ButtonChange,
        modifiers: Modifiers,
    },
    Wheel {
        at: At,
        by: Wheel,
        modifiers: Modifiers,
    },
    Touch {
        contact: u8,
        at: At,
        phase: Phase,
    },
    Pen {
        at: At,
        phase: Phase,
        pen: Pen,
    },
    SecureAttention,
    ReleaseAll,
}
