use super::Availability;
use crate::{EngineConfig, ProjectId, ThreadId};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Destination {
    pub project: ProjectId,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Brief {
    pub project: ProjectId,
    pub task: String,
    pub prompt: String,
}

impl Brief {
    pub fn validate(&self) -> Result<(), Declined> {
        if self.project.is_scratch() {
            return Err(Declined::Gone);
        }
        if self.task.trim().is_empty()
            || self.prompt.trim().is_empty()
            || self.task.chars().count() > 120
            || self.prompt.chars().count() > 16_384
        {
            return Err(Declined::Incomplete);
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Reply {
    Started {
        thread: ThreadId,
        config: Box<EngineConfig>,
    },
    Refused {
        reason: Declined,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Declined {
    #[error("Daemon is off on that computer.")]
    Disabled,
    #[error("That project is no longer available.")]
    Gone,
    #[error("Give a task of at most 120 characters and a brief of at most 16,384 characters.")]
    Incomplete,
    #[error("Wait for an active task in that project to finish.")]
    AtCapacity,
    #[error("{source}")]
    Route {
        #[source]
        source: Availability,
    },
}
