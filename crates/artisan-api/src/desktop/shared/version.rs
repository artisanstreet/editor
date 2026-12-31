use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Version(u16);

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "(u16, u16)", into = "(u16, u16)")]
pub struct Versions {
    oldest: Version,
    newest: Version,
}

pub const PROTOCOL: Versions = Versions {
    oldest: Version(2),
    newest: Version(3),
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the oldest desktop protocol {oldest} is newer than the newest {newest}")]
pub struct InvalidVersions {
    oldest: u16,
    newest: u16,
}

impl Version {
    #[must_use]
    pub const fn streams_pictures(self) -> bool {
        self.0 >= 3
    }
}

impl Versions {
    #[must_use]
    pub fn agree(self, other: Self) -> Option<Version> {
        let newest = self.newest.min(other.newest);
        (newest >= self.oldest.max(other.oldest)).then_some(newest)
    }
}

impl Versions {
    #[must_use]
    pub fn includes(self, version: Version) -> bool {
        (self.oldest..=self.newest).contains(&version)
    }
}

impl TryFrom<(u16, u16)> for Versions {
    type Error = InvalidVersions;

    fn try_from((oldest, newest): (u16, u16)) -> Result<Self, InvalidVersions> {
        if oldest > newest {
            return Err(InvalidVersions { oldest, newest });
        }
        Ok(Self {
            oldest: Version(oldest),
            newest: Version(newest),
        })
    }
}

impl From<Versions> for (u16, u16) {
    fn from(versions: Versions) -> Self {
        (versions.oldest.0, versions.newest.0)
    }
}

impl std::fmt::Display for Versions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} to {}", self.oldest, self.newest)
    }
}
