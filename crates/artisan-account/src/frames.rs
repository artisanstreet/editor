use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

const FRAME_VERSION: u8 = 1;
const HEADER_BYTES: usize = 4;
const MAX_FRAME_BYTES: usize = 262_144;

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct DirectTicketHash([u8; 32]);

impl std::fmt::Debug for DirectTicketHash {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DirectTicketHash(..)")
    }
}

impl DirectTicketHash {
    #[must_use]
    pub fn from_ticket(ticket: &str) -> Self {
        Self(Sha256::digest(ticket).into())
    }

    #[must_use]
    pub fn into_payload(self) -> Vec<u8> {
        self.0.to_vec()
    }

    #[must_use]
    pub fn to_hex(self) -> String {
        hex::encode(self.0)
    }
}

impl TryFrom<&[u8]> for DirectTicketHash {
    type Error = std::array::TryFromSliceError;

    fn try_from(bytes: &[u8]) -> Result<Self, Self::Error> {
        bytes.try_into().map(Self)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameKind {
    Noise,
    Open,
    Close,
}

impl FrameKind {
    const fn wire(self) -> u8 {
        match self {
            Self::Noise => 0x01,
            Self::Open => 0x02,
            Self::Close => 0x03,
        }
    }

    const fn from_wire(byte: u8) -> Option<Self> {
        match byte {
            0x01 => Some(Self::Noise),
            0x02 => Some(Self::Open),
            0x03 => Some(Self::Close),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ChannelId(u16);

impl ChannelId {
    #[must_use]
    pub const fn new(raw: u16) -> Option<Self> {
        if raw == 0 { None } else { Some(Self(raw)) }
    }

    #[must_use]
    pub const fn get(self) -> u16 {
        self.0
    }
}

impl std::fmt::Display for ChannelId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    pub kind: FrameKind,
    pub channel: ChannelId,
    pub payload: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum FrameError {
    #[error("the Relay frame has {bytes} bytes, fewer than its 4-byte header")]
    TooShort { bytes: usize },
    #[error("the Relay frame has {bytes} bytes, more than {MAX_FRAME_BYTES}")]
    TooLarge { bytes: usize },
    #[error("the Relay frame has version {version}, not {FRAME_VERSION}")]
    UnsupportedVersion { version: u8 },
    #[error("the Relay frame has unknown kind {kind}")]
    UnknownKind { kind: u8 },
    #[error("the Relay frame is on reserved channel 0")]
    ReservedChannel,
}

impl Frame {
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(HEADER_BYTES + self.payload.len());
        out.push(FRAME_VERSION);
        out.push(self.kind.wire());
        out.extend_from_slice(&self.channel.get().to_be_bytes());
        out.extend_from_slice(&self.payload);
        out
    }

    pub fn decode(raw: &[u8]) -> Result<Self, FrameError> {
        let Some((&[version, kind, high, low], payload)) = raw.split_first_chunk::<HEADER_BYTES>()
        else {
            return Err(FrameError::TooShort { bytes: raw.len() });
        };
        if raw.len() > MAX_FRAME_BYTES {
            return Err(FrameError::TooLarge { bytes: raw.len() });
        }
        if version != FRAME_VERSION {
            return Err(FrameError::UnsupportedVersion { version });
        }
        let kind = FrameKind::from_wire(kind).ok_or(FrameError::UnknownKind { kind })?;
        let channel =
            ChannelId::new(u16::from_be_bytes([high, low])).ok_or(FrameError::ReservedChannel)?;
        Ok(Self {
            kind,
            channel,
            payload: payload.to_vec(),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HelloFrame {
    pub v: u32,
    pub ticket: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "t", rename = "authenticate")]
pub struct AuthenticateFrame {
    pub v: u32,
    pub sig: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RelayRole {
    Client,
    Forge,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RelayHop {
    #[default]
    Hosted,
    Local,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RelayErrorCode {
    ForgeOffline,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "lowercase")]
pub enum ServerFrame {
    Challenge {
        nonce: String,
    },
    Ready {
        role: RelayRole,
        forge_online: bool,
        quota_remaining_bytes: u64,
        #[serde(default)]
        hop: RelayHop,
    },
    Presence {
        forge_online: bool,
    },
    Error {
        code: RelayErrorCode,
        message: String,
    },
    Mcp {
        id: String,
        connection: String,
        message: serde_json::Value,
    },
}

impl ServerFrame {
    pub fn read(text: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(text)
    }
}
