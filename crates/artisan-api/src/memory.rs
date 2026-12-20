use crate::{ProjectId, Timestamp};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "reach", rename_all = "snake_case")]
pub enum MemoryScope {
    Global,
    Project { project: ProjectId },
}

impl MemoryScope {
    #[must_use]
    pub fn path(&self, name: &str) -> String {
        match self {
            Self::Global => format!("/memories/global/{name}"),
            Self::Project { project } => format!("/memories/projects/{project}/{name}"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MemoryKind {
    User,
    Feedback,
    Project,
    Reference,
}

impl MemoryKind {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::User => "User",
            Self::Feedback => "Feedback",
            Self::Project => "Project",
            Self::Reference => "Reference",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemorySummary {
    pub scope: MemoryScope,
    pub name: String,
    pub kind: MemoryKind,
    pub description: String,
    pub updated_at: Timestamp,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Memory {
    #[serde(flatten)]
    pub summary: MemorySummary,
    pub body: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviseMemory {
    pub description: String,
    pub body: String,
}
