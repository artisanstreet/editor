use crate::{EngineConfig, EngineId, ProjectId, RunId, Seq, ThreadId, Timestamp};
use serde::{Deserialize, Serialize, Serializer};
use std::borrow::Cow;

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde's skip_serializing_if hands the field by reference"
)]
const fn is_zero(value: &u64) -> bool {
    *value == 0
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Project {
    pub id: ProjectId,
    pub path: String,
    pub name: String,
    pub seq: Seq,
    pub created_at: Timestamp,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub removed: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Thread {
    pub id: ThreadId,
    pub project_id: ProjectId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub config: EngineConfig,
    pub activity_seq: Seq,
    #[serde(default)]
    pub activity_at: Timestamp,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompted_at: Option<Timestamp>,
    pub read_seq: Seq,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub marked_unread: bool,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub settled_seq: Seq,
    pub seq: Seq,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub archived: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_thread_id: Option<ThreadId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spawned_by: Option<crate::ItemId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parked_until: Option<Timestamp>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub background_work: bool,
}

impl Thread {
    #[must_use]
    pub const fn is_unread(&self) -> bool {
        self.marked_unread || self.activity_seq > self.read_seq
    }

    #[must_use]
    pub fn prompted_or_created_at(&self) -> Timestamp {
        self.prompted_at.unwrap_or(self.created_at)
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(try_from = "RunWire<'static>")]
pub struct Run {
    pub config: Option<EngineConfig>,
    pub id: RunId,
    pub thread_id: ThreadId,
    pub engine: EngineId,
    pub model: Option<String>,
    pub input_cutoff: Seq,
    pub state: RunState,
    pub usage: Usage,
    pub session_id: Option<String>,
    pub seq: Seq,
    pub started_at: Timestamp,
    pub continuation: Option<Continuation>,
    pub seat: crate::Seat,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunState {
    Running,
    Finished {
        outcome: RunOutcome,
        error: Option<String>,
        ended_at: Timestamp,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunOutcome {
    Done,
    Failed,
    Cancelled,
    Interrupted,
    Refused,
}

impl RunOutcome {
    #[must_use]
    pub const fn status(self) -> RunStatus {
        match self {
            Self::Done => RunStatus::Done,
            Self::Failed => RunStatus::Failed,
            Self::Cancelled => RunStatus::Cancelled,
            Self::Interrupted => RunStatus::Interrupted,
            Self::Refused => RunStatus::Refused,
        }
    }

    #[must_use]
    pub const fn of(status: RunStatus) -> Option<Self> {
        match status {
            RunStatus::Running => None,
            RunStatus::Done => Some(Self::Done),
            RunStatus::Failed => Some(Self::Failed),
            RunStatus::Cancelled => Some(Self::Cancelled),
            RunStatus::Interrupted => Some(Self::Interrupted),
            RunStatus::Refused => Some(Self::Refused),
        }
    }
}

impl RunState {
    #[must_use]
    const fn status(&self) -> RunStatus {
        match self {
            Self::Running => RunStatus::Running,
            Self::Finished { outcome, .. } => outcome.status(),
        }
    }

    #[must_use]
    fn error(&self) -> Option<&str> {
        match self {
            Self::Running => None,
            Self::Finished { error, .. } => error.as_deref(),
        }
    }

    #[must_use]
    const fn ended_at(&self) -> Option<Timestamp> {
        match self {
            Self::Running => None,
            Self::Finished { ended_at, .. } => Some(*ended_at),
        }
    }
}

impl Run {
    #[must_use]
    pub const fn status(&self) -> RunStatus {
        self.state.status()
    }

    #[must_use]
    pub fn error(&self) -> Option<&str> {
        self.state.error()
    }

    #[must_use]
    pub const fn ended_at(&self) -> Option<Timestamp> {
        self.state.ended_at()
    }

    #[must_use]
    pub const fn is_live(&self) -> bool {
        matches!(self.state, RunState::Running)
    }

    #[must_use]
    pub const fn expands_transcript_work(&self) -> bool {
        self.is_live()
            || (!matches!(self.status(), RunStatus::Done)
                && !matches!(self.continuation, Some(Continuation::Background)))
    }

    pub fn finish(
        &mut self,
        outcome: RunOutcome,
        error: Option<String>,
        at: Timestamp,
    ) -> Result<(), RunAlreadyFinished> {
        if let RunState::Finished { outcome: ended, .. } = self.state {
            return Err(RunAlreadyFinished {
                run: self.id.clone(),
                ended,
                requested: outcome,
            });
        }
        self.state = RunState::Finished {
            outcome,
            error,
            ended_at: at,
        };
        Ok(())
    }
}

#[derive(Debug, thiserror::Error)]
#[error("run {run} already ended {ended:?}, so it cannot end {requested:?} as well")]
pub struct RunAlreadyFinished {
    pub run: RunId,
    pub ended: RunOutcome,
    pub requested: RunOutcome,
}

#[derive(Debug, thiserror::Error)]
pub enum RunWireError {
    #[error("run {run} is running but carries an ending time or an error")]
    RunningWithEnding { run: RunId },
}

#[derive(Serialize, Deserialize)]
struct RunWire<'a> {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    config: Option<Cow<'a, EngineConfig>>,
    id: Cow<'a, RunId>,
    thread_id: Cow<'a, ThreadId>,
    engine: EngineId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    model: Option<Cow<'a, str>>,
    input_cutoff: Seq,
    status: RunStatus,
    usage: Usage,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    session_id: Option<Cow<'a, str>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    error: Option<Cow<'a, str>>,
    seq: Seq,
    started_at: Timestamp,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ended_at: Option<Timestamp>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    continuation: Option<Continuation>,
    #[serde(default, skip_serializing_if = "crate::Seat::is_primary")]
    seat: Cow<'a, crate::Seat>,
}

impl TryFrom<RunWire<'_>> for Run {
    type Error = RunWireError;

    fn try_from(wire: RunWire<'_>) -> Result<Self, Self::Error> {
        let state = match RunOutcome::of(wire.status) {
            None if wire.ended_at.is_some() || wire.error.is_some() => {
                return Err(RunWireError::RunningWithEnding {
                    run: wire.id.into_owned(),
                });
            }
            None => RunState::Running,
            Some(outcome) => RunState::Finished {
                outcome,
                error: wire.error.map(Cow::into_owned),
                ended_at: wire.ended_at.unwrap_or(wire.started_at),
            },
        };
        Ok(Self {
            config: wire.config.map(Cow::into_owned),
            id: wire.id.into_owned(),
            thread_id: wire.thread_id.into_owned(),
            engine: wire.engine,
            model: wire.model.map(Cow::into_owned),
            input_cutoff: wire.input_cutoff,
            state,
            usage: wire.usage,
            session_id: wire.session_id.map(Cow::into_owned),
            seq: wire.seq,
            started_at: wire.started_at,
            continuation: wire.continuation,
            seat: wire.seat.into_owned(),
        })
    }
}

impl Serialize for Run {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        RunWire {
            config: self.config.as_ref().map(Cow::Borrowed),
            id: Cow::Borrowed(&self.id),
            thread_id: Cow::Borrowed(&self.thread_id),
            engine: self.engine,
            model: self.model.as_deref().map(Cow::Borrowed),
            input_cutoff: self.input_cutoff,
            status: self.status(),
            usage: self.usage.clone(),
            session_id: self.session_id.as_deref().map(Cow::Borrowed),
            error: self.error().map(Cow::Borrowed),
            seq: self.seq,
            started_at: self.started_at,
            ended_at: self.ended_at(),
            continuation: self.continuation,
            seat: Cow::Borrowed(&self.seat),
        }
        .serialize(serializer)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Continuation {
    Requested,
    Restart,
    Overloaded,
    UsageLimit,
    Background,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    Running,
    Done,
    Failed,
    Cancelled,
    Interrupted,
    Refused,
}

impl RunStatus {
    #[must_use]
    pub const fn is_live(self) -> bool {
        matches!(self, Self::Running)
    }

    #[must_use]
    pub const fn is_stopped(self) -> bool {
        matches!(self, Self::Cancelled | Self::Interrupted)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TokenBucket {
    pub at: Timestamp,
    pub engine: EngineId,
    pub account: Option<String>,
    pub pooled: Option<crate::AccountId>,
    pub model: Option<String>,
    #[serde(default)]
    pub threads_started: u64,
    pub runs: u64,
    pub input: u64,
    pub cached: u64,
    pub written: u64,
    pub output: u64,
    pub reasoning: u64,
    pub priced: u64,
    pub cost_usd: Option<f64>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Usage {
    #[serde(default, skip_serializing_if = "is_zero")]
    pub input: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub output: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub reasoning: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub cache_read: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_ttl_seconds: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_used: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
}
