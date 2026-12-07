use crate::Timestamp;
use serde::{Deserialize, Serialize};
use std::fmt;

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

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairedBrowser {
    pub id: BrowserId,
    pub name: String,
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
