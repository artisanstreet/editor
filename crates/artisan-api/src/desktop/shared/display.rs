use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct DisplayId(u64);

impl DisplayId {
    #[must_use]
    pub fn stable(hardware: &str) -> Self {
        use sha2::{Digest as _, Sha256};
        let digest: [u8; 32] = Sha256::digest(hardware.as_bytes()).into();
        let start = digest
            .first_chunk()
            .expect("invariant: a digest has more than eight bytes");
        Self(u64::from_le_bytes(*start))
    }
}

impl std::fmt::Display for DisplayId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:016x}", self.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Position {
    pub x: i32,
    pub y: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Extent {
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "u16", into = "u16")]
pub struct Scale(u16);

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("a display scale of {0}% is outside 25% to 1000%")]
pub struct ScaleOutOfRange(u16);

impl Scale {
    #[must_use]
    pub const fn percent(self) -> u16 {
        self.0
    }
}

impl TryFrom<u16> for Scale {
    type Error = ScaleOutOfRange;

    fn try_from(percent: u16) -> Result<Self, ScaleOutOfRange> {
        if (25..=1000).contains(&percent) {
            Ok(Self(percent))
        } else {
            Err(ScaleOutOfRange(percent))
        }
    }
}

impl From<Scale> for u16 {
    fn from(scale: Scale) -> Self {
        scale.0
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Rotation {
    #[default]
    Upright,
    Quarter,
    Half,
    ThreeQuarters,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Display {
    pub id: DisplayId,
    pub name: String,
    pub position: Position,
    pub pixels: Extent,
    pub scale: Scale,
    pub rotation: Rotation,
}

#[derive(Serialize, Deserialize)]
struct Listed {
    primary: DisplayId,
    all: Vec<Display>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "Listed", into = "Listed")]
pub struct Displays {
    primary: DisplayId,
    all: Vec<Display>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum InvalidDisplays {
    #[error("the primary display {primary} is not in the list")]
    Primary { primary: DisplayId },
    #[error("display {display} is listed twice")]
    Duplicate { display: DisplayId },
    #[error("display {display} has no pixels")]
    Empty { display: DisplayId },
}

impl Displays {
    pub fn new(primary: DisplayId, all: Vec<Display>) -> Result<Self, InvalidDisplays> {
        let mut seen = BTreeSet::new();
        for display in &all {
            if display.pixels.width == 0 || display.pixels.height == 0 {
                return Err(InvalidDisplays::Empty {
                    display: display.id,
                });
            }
            if !seen.insert(display.id) {
                return Err(InvalidDisplays::Duplicate {
                    display: display.id,
                });
            }
        }
        if !seen.contains(&primary) {
            return Err(InvalidDisplays::Primary { primary });
        }
        Ok(Self { primary, all })
    }

    #[must_use]
    pub fn all(&self) -> &[Display] {
        &self.all
    }

    #[must_use]
    pub fn primary(&self) -> &Display {
        self.find(self.primary)
            .expect("invariant: the primary display is in the list")
    }

    #[must_use]
    pub fn find(&self, id: DisplayId) -> Option<&Display> {
        self.all.iter().find(|display| display.id == id)
    }
}

impl TryFrom<Listed> for Displays {
    type Error = InvalidDisplays;

    fn try_from(listed: Listed) -> Result<Self, InvalidDisplays> {
        Self::new(listed.primary, listed.all)
    }
}

impl From<Displays> for Listed {
    fn from(displays: Displays) -> Self {
        Self {
            primary: displays.primary,
            all: displays.all,
        }
    }
}
