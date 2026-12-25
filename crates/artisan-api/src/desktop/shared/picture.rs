use super::{
    display::{DisplayId, Extent},
    envelope::Blob,
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PictureId(u64);

impl PictureId {
    #[must_use]
    pub const fn new(number: u64) -> Self {
        Self(number)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum VideoCodec {
    H264,
    Hevc,
    Av1,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TileCodec {
    Png,
    Jpeg,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Codecs {
    preferred: Vec<VideoCodec>,
}

impl Codecs {
    #[must_use]
    pub const fn video(preferred: Vec<VideoCodec>) -> Self {
        Self { preferred }
    }

    #[must_use]
    pub fn first_of(&self, available: &[VideoCodec]) -> Option<VideoCodec> {
        self.preferred
            .iter()
            .copied()
            .find(|codec| available.contains(codec))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CopyRows {
    pub x: u32,
    pub y: u32,
    pub source: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tile {
    pub x: u32,
    pub y: u32,
    pub codec: TileCodec,
    pub bytes: Blob,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Content {
    Tiles {
        copies: Vec<CopyRows>,
        tiles: Vec<Tile>,
    },
    KeyFrame {
        codec: VideoCodec,
        bytes: Blob,
    },
    DeltaFrame {
        codec: VideoCodec,
        after: PictureId,
        bytes: Blob,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Picture {
    pub id: PictureId,
    pub display: DisplayId,
    pub extent: Extent,
    pub content: Content,
}
