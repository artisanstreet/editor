use artisan_api::desktop::shared::ControlFailure;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Ground {
    Background,
    Foreground,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Manner {
    BackgroundOnly,
    ForegroundIfNeeded,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Effect {
    Confirmed,
    Unconfirmed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Done<O> {
    pub ground: Ground,
    pub effect: Effect,
    pub outcome: O,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
pub enum TaskFailure {
    #[error("this app only accepts the action in the foreground, so nothing was done")]
    NeedsForeground,
    #[error("the action needs the foreground, which is not free, so nothing was done")]
    Foreground(#[source] ControlFailure),
    #[error("agents can only use an unlocked desktop")]
    NoDesktop,
    #[error("a person took over during the action, which may have been done in part")]
    Interrupted,
    #[error("the computer does not support this action")]
    Unsupported,
    #[error("the action failed")]
    Failed,
    #[error("the computer use helper is not running")]
    HelperGone,
}

pub trait Computer: Send + Sync + 'static {
    type Task: Send + Sync;
    type Outcome: Send;

    fn perform(
        &self,
        task: &Self::Task,
        ground: Ground,
    ) -> impl Future<Output = Result<(Effect, Self::Outcome), TaskFailure>> + Send;
}
