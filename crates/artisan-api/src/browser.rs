use crate::Timestamp;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct BrowserId(String);

impl BrowserId {
    #[must_use]
    pub fn new() -> Self {
        Self(format!("brw_{}", uuid::Uuid::now_v7().simple()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Default for BrowserId {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Display for BrowserId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<&str> for BrowserId {
    fn from(value: &str) -> Self {
        Self(value.to_owned())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum BrowserConnection {
    Connected { since: Timestamp, product: String },
    Offline { last_seen: Timestamp },
}

#[derive(Clone, PartialEq, Eq)]
pub struct BrowserIcon(Arc<[u8]>);

impl fmt::Debug for BrowserIcon {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BrowserIcon").finish_non_exhaustive()
    }
}

impl BrowserIcon {
    pub const EDGE: u32 = 48;
    const BYTES: usize = (Self::EDGE * Self::EDGE * 4) as usize;

    #[must_use]
    pub fn from_rgba(bytes: Vec<u8>) -> Option<Self> {
        (bytes.len() == Self::BYTES).then(|| Self(bytes.into()))
    }

    #[must_use]
    pub fn rgba(&self) -> &[u8] {
        &self.0
    }
}

impl Serialize for BrowserIcon {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(&base64::display::Base64Display::new(self.rgba(), &STANDARD))
    }
}

impl<'de> Deserialize<'de> for BrowserIcon {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::Error as _;
        let encoded = crate::wire::Text::deserialize(deserializer)?;
        let encoded = encoded.as_ref();
        if encoded.len() != Self::BYTES.div_ceil(3) * 4 {
            return Err(D::Error::custom("unexpected browser icon length"));
        }
        let bytes = STANDARD.decode(encoded).map_err(D::Error::custom)?;
        Self::from_rgba(bytes).ok_or_else(|| D::Error::custom("incomplete browser icon"))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairedBrowser {
    pub id: BrowserId,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<BrowserIcon>,
    pub paired_at: Timestamp,
    pub connection: BrowserConnection,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Browsers {
    Starting {
        address: String,
    },
    Listening {
        address: String,
        paired: Vec<PairedBrowser>,
    },
    Unavailable {
        address: String,
        problem: ListenProblem,
        paired: Vec<PairedBrowser>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ListenProblem {
    PortInUse,
    NotPermitted,
    AddressUnavailable,
    Failed,
}

impl Browsers {
    #[must_use]
    pub fn address(&self) -> &str {
        match self {
            Self::Starting { address }
            | Self::Listening { address, .. }
            | Self::Unavailable { address, .. } => address,
        }
    }

    #[must_use]
    pub fn paired(&self) -> &[PairedBrowser] {
        match self {
            Self::Starting { .. } => &[],
            Self::Listening { paired, .. } | Self::Unavailable { paired, .. } => paired,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserPairCode {
    pub code: String,
    pub address: String,
    pub expires_at: Timestamp,
}
