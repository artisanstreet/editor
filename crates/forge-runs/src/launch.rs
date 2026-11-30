use artisan_api::{EngineId, Run};

const RETIRED_CLAUDE_AI_SESSION: &str = "claude.ai:";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SessionId(String);

impl SessionId {
    fn of(run: &Run) -> Option<Self> {
        run.session_id
            .as_deref()
            .filter(|id| !id.is_empty() && !id.starts_with(RETIRED_CLAUDE_AI_SESSION))
            .map(|id| Self(id.to_owned()))
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LaunchSession {
    resume: Option<SessionId>,
}

impl LaunchSession {
    pub(crate) fn current(engine: EngineId, previous: Option<&Run>) -> Self {
        Self {
            resume: previous
                .filter(|run| run.engine == engine)
                .and_then(SessionId::of),
        }
    }

    pub(crate) const fn fresh() -> Self {
        Self { resume: None }
    }

    pub(crate) const fn resume(&self) -> Option<&SessionId> {
        self.resume.as_ref()
    }
}
