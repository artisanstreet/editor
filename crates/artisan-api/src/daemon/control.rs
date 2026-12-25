use super::board::{Condition, Watch};
use super::workspace;
use crate::{ItemId, ProjectId, Timestamp};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Manage {
    Refresh,
    Watch {
        project: ProjectId,
        request: WatchRequest,
    },
    Workspace {
        project: ProjectId,
        request: workspace::Request,
    },
    ClearCheckpoint {
        project: ProjectId,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum WatchRequest {
    List,
    Add {
        purpose: String,
        condition: Condition,
    },
    Defer {
        id: ItemId,
        at: Timestamp,
    },
    Remove {
        id: ItemId,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Report {
    Saved,
    Watches { watches: BTreeMap<ItemId, Watch> },
    Workspace { response: workspace::Response },
    Refused { reason: Reason },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Reason {
    #[error("Turn on Daemon to do that.")]
    Disabled,
    #[error("This project is no longer available.")]
    Removed,
    #[error("Choose a project to watch tests, checks or reviews.")]
    ProjectNeeded,
    #[error("Choose a future time within the next year.")]
    InvalidTime,
    #[error("Use a purpose between 1 and 300 characters.")]
    Purpose,
    #[error("This computer already has 64 watches. Remove one to make room.")]
    Limit,
    #[error("That watch no longer exists.")]
    Gone,
    #[error("Only a reminder can be rescheduled.")]
    NotReminder,
    #[error("This note is unavailable or exceeds the workspace limit.")]
    Unavailable,
}
