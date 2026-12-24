mod client;
mod message;

use super::{clipboard::ClipboardItem, held::Action};
use artisan_api::desktop::shared::{
    CaptureFailure, ClipboardFailure, Cursor, CursorShape, Displays, EntryFailure, Envelope, Host,
    InputFailure, Notice, ParticipantId, Picture, ShapeId, Stage, Watch,
};
use desktop_service::ipc::{Account, Withdrawal};
use serde::{Deserialize, Serialize};
use tokio::{sync::watch, time::Instant};

pub use client::{Interest, Link, LinkError};
pub use message::Ask;
#[cfg(any(feature = "platform", test))]
pub(super) use message::HelperSight;
pub(super) use message::{Answer, FromHelper, Incoming, Question};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Session {
    Moving(Withdrawal),
    SignIn,
    Account(Account),
}

#[derive(Clone, Debug)]
pub struct Facts {
    pub host: Host,
    pub session: Session,
    pub stage: Stage,
    pub displays: Option<Displays>,
    pub cursor: Cursor,
    pub touched: Option<Instant>,
    pub stops: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct View {
    pub viewer: ParticipantId,
    pub watch: Watch,
    pub shape: Option<ShapeId>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Viewed {
    pub picture: Option<Picture>,
    pub shape: Option<CursorShape>,
    pub notices: Vec<Notice>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Approval {
    Unattended,
    By(Account),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Admission {
    Approved,
    Declined,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Clip {
    Read,
    Write(ClipboardItem),
}

pub trait Backend: Send + Sync + 'static {
    fn facts(&self) -> watch::Receiver<Facts>;
    fn act(&self, actions: Vec<Action>) -> impl Future<Output = Result<(), InputFailure>> + Send;
    fn secure_attention(&self) -> impl Future<Output = Result<(), InputFailure>> + Send;
    fn clip(
        &self,
        clip: Clip,
    ) -> impl Future<Output = Result<Option<ClipboardItem>, ClipboardFailure>> + Send;
    fn view(
        &self,
        view: Envelope<View>,
    ) -> impl Future<Output = Result<Envelope<Viewed>, CaptureFailure>> + Send;
    fn ask(&self, name: String) -> impl Future<Output = Result<Admission, EntryFailure>> + Send;
    fn forget(&self, viewer: ParticipantId) -> impl Future<Output = ()> + Send;
}
