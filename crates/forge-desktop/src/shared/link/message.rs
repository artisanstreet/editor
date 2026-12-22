use super::{super::held::Action, View, Viewed};
use artisan_api::desktop::shared::{
    CaptureFailure, ClipboardCommand, ClipboardContent, ClipboardFailure, Cursor, Displays,
    EntryFailure, InputFailure, ParticipantId, Stage,
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Ask {
    Act(Vec<Action>),
    Clip(ClipboardCommand),
    View(View),
    Admit { name: String },
    Forget { viewer: ParticipantId },
    Withdraw { question: u64 },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(in crate::shared) struct Question {
    pub(in crate::shared) id: u64,
    pub(in crate::shared) ask: Ask,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(in crate::shared) enum Answer {
    Acted(Result<(), InputFailure>),
    Clipped(Result<Option<ClipboardContent>, ClipboardFailure>),
    Viewed(Result<Viewed, CaptureFailure>),
    Admitted(Result<bool, EntryFailure>),
    Forgotten,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(in crate::shared) struct HelperSight {
    pub(in crate::shared) stage: Stage,
    pub(in crate::shared) displays: Option<Displays>,
    pub(in crate::shared) cursor: Cursor,
    pub(in crate::shared) touched: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(in crate::shared) enum FromHelper {
    Answer { id: u64, answer: Answer },
    Sight(HelperSight),
    StoppedAtTheComputer,
}

pub(in crate::shared) type Incoming = artisan_api::desktop::shared::Envelope<FromHelper>;
