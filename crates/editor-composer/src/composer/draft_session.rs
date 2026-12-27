use super::attachment::{PendingUpload, ReadImageError, UploadImageError};
use super::controller::SendRefusal;
use super::draft_body::{DraftBody, EMPTY_BODY, RemoteBody};
use super::image_marks::{self, Position};
use super::spool::BesideSlot;
use artisan_api::{
    BlobHash, CreateThread, DraftRevision, DraftSnapshot, DraftWriteResult, ErrorCode, Failure,
    ItemId, ProjectFailure, ResourceFailure, SendMessage, ThreadId,
};
use editor_core::client::CallError;
use serde::{Deserialize, Serialize};
use std::{path::PathBuf, sync::Arc, time::Duration};

pub(crate) const SAVE_DELAY: Duration = Duration::from_millis(400);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Submission {
    pub message: SendMessage,
    pub create: Option<CreateThread>,
    pub thread: ThreadId,
    #[serde(default)]
    pub timing: Timing,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Timing {
    #[default]
    Now,
    AfterTurn,
}

impl Submission {
    fn retrying(mut self, failed: &Self) -> Self {
        if let (Some(created), Some(failed_create)) = (&mut self.create, &failed.create)
            && created.project_id == failed_create.project_id
        {
            created.id = failed_create.id.clone();
            self.thread = failed.thread.clone();
            self.message.config = Some(created.config.clone());
        }
        self
    }

    fn steered(mut self, steer: artisan_api::Steer, timing: Timing) -> Self {
        self.message.steer = steer;
        self.timing = timing;
        self
    }

    fn resends(&self, other: &Self) -> bool {
        let same_thread = match (&self.create, &other.create) {
            (None, None) => self.thread == other.thread,
            (Some(created), Some(other)) => {
                created.project_id == other.project_id
                    && created.config == other.config
                    && created.title == other.title
                    && created.parent_thread_id == other.parent_thread_id
                    && created.spawned_by == other.spawned_by
            }
            (Some(_), None) | (None, Some(_)) => false,
        };
        same_thread
            && self.message.text == other.message.text
            && self.message.images == other.message.images
            && self.message_config() == other.message_config()
    }

    fn message_config(&self) -> Option<&artisan_api::EngineConfig> {
        self.message
            .config
            .as_ref()
            .or_else(|| self.create.as_ref().map(|create| &create.config))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Posting {
    Idle,
    Sending(ThreadId),
    Accepted(ThreadId),
    Failed,
}

#[derive(Debug)]
pub enum Operation {
    Load,
    Write {
        expected_revision: u64,
        body: Box<DraftBody>,
    },
    Post(Box<Submission>),
    PostSetAside(Box<Submission>),
}

#[derive(Debug, thiserror::Error)]
pub enum PostMessageError {
    #[error("create thread {thread}")]
    CreateThread {
        thread: ThreadId,
        #[source]
        source: CallError,
    },
    #[error("send message {message} to thread {thread}")]
    Send {
        thread: ThreadId,
        message: ItemId,
        #[source]
        source: CallError,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Refusal {
    Transient,
    Permanent,
}

impl PostMessageError {
    fn refusal(&self) -> Refusal {
        let (Self::CreateThread { source, .. } | Self::Send { source, .. }) = self;
        match source.refused() {
            Some(Failure::Project(ProjectFailure::Removed { .. })) => Refusal::Permanent,
            Some(failure) => match failure.code() {
                ErrorCode::BadRequest | ErrorCode::NotFound => Refusal::Permanent,
                ErrorCode::Conflict
                | ErrorCode::Unauthorized
                | ErrorCode::VersionMismatch
                | ErrorCode::EngineUnavailable
                | ErrorCode::Internal => Refusal::Transient,
            },
            None => Refusal::Transient,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum AdoptImageError {
    #[error("the draft closed before the image finished uploading")]
    Closed,
    #[error("read the image")]
    Read(#[source] ReadImageError),
    #[error("the image reading task stopped")]
    ReadTask(#[source] editor_core::runtime::JoinError),
    #[error(transparent)]
    Upload(#[from] UploadImageError),
}

impl AdoptImageError {
    fn permanent(&self) -> bool {
        match self {
            Self::Closed => false,
            #[cfg(not(target_arch = "wasm32"))]
            Self::ReadTask(error) | Self::Upload(UploadImageError::Task(error)) => error.is_panic(),
            #[cfg(target_arch = "wasm32")]
            Self::ReadTask(_) | Self::Upload(UploadImageError::Task(_)) => false,
            Self::Read(_) | Self::Upload(UploadImageError::Encode(_)) => true,
            Self::Upload(UploadImageError::Put(error)) => matches!(
                error.refused(),
                Some(
                    Failure::Resource(
                        ResourceFailure::TooLarge { .. }
                            | ResourceFailure::NotWebp
                            | ResourceFailure::TooManyPixels { .. }
                    ) | Failure::Legacy {
                        code: ErrorCode::BadRequest
                    }
                )
            ),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum DraftFailure {
    #[error("Couldn't load the draft")]
    Load {
        scope: String,
        #[source]
        source: CallError,
    },
    #[error("Couldn't save the draft")]
    Save {
        scope: String,
        #[source]
        source: CallError,
    },
    #[error("Couldn't send the message")]
    Send {
        scope: String,
        #[source]
        source: PostMessageError,
    },
    #[error("Couldn't send a message from the draft you set aside")]
    SetAside {
        scope: String,
        #[source]
        source: PostMessageError,
    },
    #[error("Couldn't upload an image pasted before leaving this draft")]
    Upload {
        scope: String,
        #[source]
        source: AdoptImageError,
    },
}

impl DraftFailure {
    fn unanswered(&self) -> bool {
        match self {
            Self::Load { source, .. } | Self::Save { source, .. } => source.went_unanswered(),
            Self::Send { .. } | Self::SetAside { .. } | Self::Upload { .. } => false,
        }
    }

    fn problem(&self) -> editor_core::Problem {
        let headline = format!("{self}.");
        match self {
            Self::Load { source, .. } | Self::Save { source, .. } => {
                editor_core::Problem::calling_forge(&headline, source)
            }
            Self::Send { source, .. } | Self::SetAside { source, .. } => {
                editor_core::Problem::caused_by(headline, source)
            }
            Self::Upload { source, .. } => editor_core::Problem::caused_by(headline, source),
        }
    }
}

const CONFLICT: &str = "This draft changed on another client. Choose which version to keep.";
const RIVAL: &str =
    "Another version of this draft was kept on this device. Choose which version to keep.";
const REMOVED: &str = "This Forge pairing was removed.";

#[derive(Debug)]
struct Snapshot {
    revision: u64,
    body: RemoteBody,
}

impl From<DraftSnapshot> for Snapshot {
    fn from(snapshot: DraftSnapshot) -> Self {
        Self {
            revision: snapshot.revision,
            body: RemoteBody::from_wire(snapshot.body),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Base {
    revision: u64,
    written: Option<Box<DraftBody>>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct UnsentPost {
    pub(crate) submission: Submission,
    pub(crate) sent: DraftBody,
    #[serde(default)]
    released: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct KeptLostImage {
    pub(crate) name: String,
    pub(crate) reason: String,
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct KeptDraft {
    pub(crate) body: DraftBody,
    #[serde(default)]
    pub(crate) base: Option<Base>,
    #[serde(default)]
    pub(crate) post: Option<UnsentPost>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) positions: Vec<Vec<Position>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) lost: Vec<KeptLostImage>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) set_aside: Vec<Submission>,
}

#[derive(Debug)]
enum Remote {
    Unloaded(Option<Base>),
    Loaded(Snapshot),
    Ambiguous {
        snapshot: Snapshot,
        written: Box<DraftBody>,
    },
}

#[derive(Debug)]
enum Halt {
    Clear,
    Failed(DraftFailure),
    Conflict { failed: Option<DraftFailure> },
}

#[derive(Debug)]
enum Request {
    Recovering,
    Idle,
    Loading,
    Writing { body: Box<DraftBody>, edited: u64 },
    Posting,
    PostingSetAside,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Queued,
    Running,
    Released,
}

#[derive(Debug)]
struct Outgoing {
    request: Submission,
    sent: DraftBody,
    stage: Stage,
    edited: u64,
}

#[derive(Debug)]
enum SetAsideStage {
    Keeping,
    Queued,
    Running,
    Failed(DraftFailure),
}

#[derive(Debug)]
struct SetAside {
    request: Submission,
    stage: SetAsideStage,
}

impl SetAside {
    const fn keeping(request: Submission) -> Self {
        Self {
            request,
            stage: SetAsideStage::Keeping,
        }
    }
}

#[derive(Debug)]
enum Send {
    Idle,
    Outgoing(Box<Outgoing>),
    Accepted(ThreadId),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct AdoptionKey(u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LostKey(u64);

#[derive(Clone, Debug)]
pub(crate) enum AdoptedImage {
    Unread(PendingUpload),
    Read(Arc<[u8]>),
}

#[derive(Debug)]
enum Upload {
    Queued,
    Running,
    Waiting(DraftFailure),
}

#[derive(Debug)]
struct Adoption {
    key: AdoptionKey,
    positions: Vec<Position>,
    name: String,
    image: AdoptedImage,
    upload: Upload,
}

#[derive(Debug, PartialEq, Eq)]
pub struct ArrivedImage {
    pub hash: BlobHash,
    placement: Option<Placement>,
}

#[derive(Debug, PartialEq, Eq)]
struct Placement {
    before: String,
    positions: Vec<Position>,
}

impl ArrivedImage {
    pub(super) const fn inline(&self) -> bool {
        self.placement.is_some()
    }

    pub(super) fn include(&self, edit: &mut DraftBody) {
        let index = edit.add_image(self.hash.clone());
        if let Some(placement) = &self.placement {
            let mut positions = placement.positions.clone();
            super::draft_body::move_positions(
                &placement.before,
                &edit.text,
                std::iter::once(&mut positions),
            );
            for at in positions.into_iter().rev() {
                image_marks::insert(&mut edit.text, at.byte, index);
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LostImage {
    pub(crate) key: LostKey,
    pub(crate) name: String,
    pub(crate) reason: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Unrecovered {
    SetAside(PathBuf),
    Left(PathBuf),
    Unchecked(PathBuf),
}

#[derive(Debug)]
struct Rival {
    slot: BesideSlot,
    body: DraftBody,
    post: Option<UnsentPost>,
    lost: Vec<KeptLostImage>,
    images: Vec<PendingUpload>,
    set_aside: Vec<Submission>,
}

fn unanswered(mut request: Submission) -> Submission {
    request.message.draft = None;
    request
}

impl UnsentPost {
    fn unanswered(self) -> Option<Submission> {
        (!self.released).then(|| unanswered(self.submission))
    }
}

#[derive(Clone, Copy, Debug)]
enum Planned {
    Load,
    Write,
    Post,
    PostSetAside,
}

#[derive(Clone, Copy, Debug)]
struct Edits {
    latest: u64,
    saved: u64,
}

impl Edits {
    const fn unsaved(self) -> bool {
        self.saved < self.latest
    }

    fn edit(&mut self) {
        self.latest = self
            .latest
            .checked_add(1)
            .expect("invariant: a draft is edited fewer than u64::MAX times");
    }

    fn saved_through(&mut self, edited: u64) {
        self.saved = self.saved.max(edited);
    }

    const fn settle(&mut self) {
        self.saved = self.latest;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Origin {
    Own,
    Changed,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Arrival {
    Kept,
    Replaced,
}

#[derive(Debug)]
struct Draft {
    body: DraftBody,
    remote: Remote,
    edits: Edits,
    uploading: bool,
    adopting: Vec<Adoption>,
    lost: Vec<LostImage>,
    next_key: u64,
    request: Request,
    halt: Halt,
    send: Send,
    set_aside: Vec<SetAside>,
    rivals: Vec<Rival>,
}

#[derive(Debug)]
enum State {
    Open(Box<Draft>),
    Removed,
}

#[derive(Debug)]
pub struct DraftSession {
    scope: String,
    epoch: u64,
    handed_back: Option<u64>,
    unrecovered: Vec<Unrecovered>,
    state: State,
}

fn park(parked: &mut Vec<DraftBody>, body: DraftBody) {
    if !parked.contains(&body) {
        parked.push(body);
    }
}

fn fold_back(sent: &DraftBody, typed: DraftBody) -> DraftBody {
    if typed == *sent {
        return typed;
    }
    let DraftBody {
        text,
        images,
        files,
        config,
        project,
        follow_ups,
    } = typed;
    let mut parked = sent.follow_ups.clone();
    for body in follow_ups {
        park(&mut parked, body);
    }
    let rest = DraftBody {
        text,
        images,
        files,
        config,
        project,
        follow_ups: Vec::new(),
    };
    let resent = rest
        == DraftBody {
            follow_ups: Vec::new(),
            ..sent.clone()
        };
    let holds_something =
        !rest.text.trim().is_empty() || !rest.images.is_empty() || !rest.files.is_empty();
    if holds_something && !resent {
        park(&mut parked, rest);
    }
    DraftBody {
        follow_ups: parked,
        ..sent.clone()
    }
}

fn keep_parked(earlier: &DraftBody, body: DraftBody) -> DraftBody {
    let mut parked = earlier
        .follow_ups
        .iter()
        .filter(|parked| !body.follow_ups.contains(parked))
        .cloned()
        .collect::<Vec<_>>();
    if parked.is_empty() {
        return body;
    }
    parked.extend(body.follow_ups);
    DraftBody {
        follow_ups: parked,
        ..body
    }
}

impl Draft {
    fn halted(&self) -> bool {
        !matches!(self.halt, Halt::Clear) || !self.rivals.is_empty()
    }

    fn set_aside_failure(&self) -> Option<editor_core::Problem> {
        self.set_aside
            .iter()
            .find_map(|set_aside| match &set_aside.stage {
                SetAsideStage::Failed(failure) => Some(failure.problem()),
                SetAsideStage::Keeping | SetAsideStage::Queued | SetAsideStage::Running => None,
            })
    }

    fn outgoing(&self) -> Option<&Outgoing> {
        match &self.send {
            Send::Outgoing(outgoing) => Some(outgoing),
            Send::Idle | Send::Accepted(_) => None,
        }
    }

    fn in_flight(&self) -> Option<&Outgoing> {
        self.outgoing()
            .filter(|outgoing| outgoing.stage != Stage::Released)
    }

    fn released(&self) -> bool {
        self.outgoing()
            .is_some_and(|outgoing| outgoing.stage == Stage::Released)
    }

    fn holds_only_the_message_in_flight(&self) -> bool {
        self.body.is_empty()
            || self.in_flight().is_some_and(|outgoing| {
                outgoing.sent == self.body && outgoing.sent.follow_ups.is_empty()
            })
    }

    fn next_key(&mut self) -> u64 {
        let key = self.next_key;
        self.next_key = self
            .next_key
            .checked_add(1)
            .expect("invariant: a draft hands out fewer than u64::MAX image keys");
        key
    }

    fn clear_failure(&mut self) {
        if matches!(self.halt, Halt::Failed(_)) {
            self.halt = Halt::Clear;
        }
    }

    fn restore(&mut self, body: DraftBody, post: Option<UnsentPost>) {
        self.edits.edit();
        if let Some(post) = post {
            let differs = post.sent != body;
            self.send = Send::Outgoing(Box::new(Outgoing {
                request: post.submission,
                sent: post.sent,
                stage: if post.released {
                    Stage::Released
                } else {
                    Stage::Queued
                },
                edited: self.edits.latest,
            }));
            if differs {
                self.edits.edit();
            }
        }
        self.body = body;
    }

    fn set_aside_send(&mut self) -> Option<Submission> {
        let Send::Outgoing(outgoing) = &self.send else {
            return None;
        };
        let unsent =
            (outgoing.stage != Stage::Released).then(|| unanswered(outgoing.request.clone()));
        self.send = Send::Idle;
        unsent
    }

    fn snapshot(&self) -> Option<&Snapshot> {
        match &self.remote {
            Remote::Unloaded(_) => None,
            Remote::Loaded(snapshot) | Remote::Ambiguous { snapshot, .. } => Some(snapshot),
        }
    }

    fn hand_back(&mut self) -> bool {
        let Send::Outgoing(outgoing) = &mut self.send else {
            return false;
        };
        if outgoing.stage == Stage::Released {
            return false;
        }
        outgoing.stage = Stage::Released;
        if self.body != outgoing.sent {
            self.body = fold_back(&outgoing.sent, std::mem::take(&mut self.body));
            self.edits.edit();
        }
        true
    }

    fn hand_back_set_aside(&mut self, refused: Submission, failure: DraftFailure) {
        let sent = DraftBody {
            text: refused.message.text.clone(),
            images: refused.message.images.clone(),
            config: refused.message.config.clone(),
            ..DraftBody::default()
        };
        match &self.send {
            Send::Outgoing(_) => park(&mut self.body.follow_ups, sent),
            Send::Idle | Send::Accepted(_) => {
                self.body = fold_back(&sent, std::mem::take(&mut self.body));
                self.send = Send::Outgoing(Box::new(Outgoing {
                    request: unanswered(refused),
                    sent,
                    stage: Stage::Released,
                    edited: self.edits.latest,
                }));
            }
        }
        self.edits.edit();
        self.halt = match std::mem::replace(&mut self.halt, Halt::Clear) {
            Halt::Conflict { .. } => Halt::Conflict {
                failed: Some(failure),
            },
            Halt::Clear | Halt::Failed(_) => Halt::Failed(failure),
        };
    }

    fn fail(&mut self, scope: &str, failure: DraftFailure) -> bool {
        tracing::warn!(
            %scope,
            error = %diagnostics::chain(&failure),
            "draft operation failed; handing the queued message back"
        );
        let handed_back = self.hand_back();
        self.halt = match std::mem::replace(&mut self.halt, Halt::Clear) {
            Halt::Conflict { .. } => Halt::Conflict {
                failed: Some(failure),
            },
            Halt::Clear | Halt::Failed(_) => Halt::Failed(failure),
        };
        handed_back
    }

    const fn local_edits(&self) -> bool {
        self.edits.unsaved() || self.uploading
    }

    fn halt_on_conflict(&mut self, scope: &str) {
        tracing::warn!(%scope, "draft changed on another client; asking which version to keep");
        self.halt = match std::mem::replace(&mut self.halt, Halt::Clear) {
            Halt::Clear => Halt::Conflict { failed: None },
            Halt::Failed(failure) => Halt::Conflict {
                failed: Some(failure),
            },
            conflict @ Halt::Conflict { .. } => conflict,
        };
    }

    fn merged(&self, incoming: &RemoteBody) -> Option<DraftBody> {
        if self.uploading
            || !self.adopting.is_empty()
            || self.outgoing().is_some()
            || !self.rivals.is_empty()
        {
            return None;
        }
        match (&self.remote, incoming) {
            (
                Remote::Loaded(Snapshot {
                    body: RemoteBody::Readable(base),
                    ..
                }),
                RemoteBody::Readable(remote),
            ) if !remote.is_empty() => base.merge(&self.body, remote),
            (Remote::Loaded(_) | Remote::Unloaded(_) | Remote::Ambiguous { .. }, _) => None,
        }
    }

    fn arrived(&mut self, scope: &str, snapshot: Snapshot, origin: Origin) -> Arrival {
        if let Some(outgoing) = self.in_flight()
            && snapshot.body.matches(&outgoing.sent)
        {
            let edited = outgoing.edited;
            self.edits.saved_through(edited);
        }
        let gives_way = !self.uploading
            && self.holds_only_the_message_in_flight()
            && match origin {
                Origin::Own => false,
                Origin::Changed => true,
                Origin::Unknown => !snapshot.body.is_empty(),
            };
        let arrival = if snapshot.body.matches(&self.body) {
            self.edits.settle();
            Arrival::Kept
        } else if !self.local_edits() {
            self.show(snapshot.body.shown())
        } else if origin == Origin::Own {
            Arrival::Kept
        } else if gives_way {
            self.edits.settle();
            self.show(snapshot.body.shown())
        } else if let Some(merged) = self.merged(&snapshot.body) {
            if snapshot.body.matches(&merged) {
                self.edits.settle();
            }
            self.show(merged)
        } else {
            if !snapshot.body.is_empty() {
                self.halt_on_conflict(scope);
            }
            Arrival::Kept
        };
        self.remote = Remote::Loaded(snapshot);
        self.requeue_waiting();
        arrival
    }

    fn show(&mut self, body: DraftBody) -> Arrival {
        if self.body == body {
            Arrival::Kept
        } else {
            self.replace_body(body);
            Arrival::Replaced
        }
    }

    fn adopt(&mut self, mut image: PendingUpload) {
        let mut positions = std::mem::take(&mut image.positions);
        positions.retain(|position| self.body.text.is_char_boundary(position.byte));
        positions.sort_unstable();
        let key = AdoptionKey(self.next_key());
        self.adopting.push(Adoption {
            key,
            positions,
            name: image.name().to_owned(),
            image: AdoptedImage::Unread(image),
            upload: Upload::Queued,
        });
    }

    fn lose(&mut self, name: String, reason: String) {
        let key = LostKey(self.next_key());
        self.lost.push(LostImage { key, name, reason });
    }

    fn requeue_waiting(&mut self) {
        for adoption in &mut self.adopting {
            if let Upload::Waiting(_) = adoption.upload {
                adoption.upload = Upload::Queued;
            }
        }
    }

    fn merge_image(&mut self, hash: BlobHash, positions: &[Position]) {
        let before = self.body.images.len();
        let ordinal = self.body.add_image(hash);
        if ordinal < before && positions.is_empty() {
            return;
        }
        for &position in positions.iter().rev() {
            let added = image_marks::insert(&mut self.body.text, position.byte, ordinal);
            for other in self
                .adopting
                .iter_mut()
                .flat_map(|image| &mut image.positions)
            {
                if *other > position {
                    other.byte += added;
                }
            }
        }
        self.edits.edit();
    }

    fn replace_body(&mut self, body: DraftBody) {
        if !self.adopting.is_empty() {
            super::draft_body::move_positions(
                &self.body.text,
                &body.text,
                self.adopting.iter_mut().map(|image| &mut image.positions),
            );
        }
        self.body = body;
    }

    fn fail_adoption(&mut self, scope: &str, index: usize, source: AdoptImageError) {
        let permanent = source.permanent();
        let failure = DraftFailure::Upload {
            scope: scope.to_owned(),
            source,
        };
        tracing::warn!(
            %scope,
            permanent,
            error = %diagnostics::chain(&failure),
            "an image pasted before leaving the draft failed to upload"
        );
        if permanent {
            let adoption = self.adopting.remove(index);
            self.lose(adoption.name, diagnostics::chain(&failure));
        } else {
            self.adopting[index].upload = Upload::Waiting(failure);
        }
    }

    fn adoption(&self, scope: &str, key: AdoptionKey) -> Option<usize> {
        let index = self
            .adopting
            .iter()
            .position(|adoption| adoption.key == key);
        if index.is_none() {
            tracing::info!(%scope, "an image upload finished after its draft version was discarded");
        }
        index
    }

    fn post_ready(&self, conflicted: bool) -> bool {
        self.set_aside.is_empty()
            && self.outgoing().is_some_and(|outgoing| {
                outgoing.stage == Stage::Queued
                    && (conflicted || self.edits.saved >= outgoing.edited)
            })
    }

    fn plan(&self) -> Option<Planned> {
        if !matches!(self.request, Request::Idle) {
            return None;
        }
        if self
            .set_aside
            .first()
            .is_some_and(|set_aside| matches!(set_aside.stage, SetAsideStage::Queued))
        {
            return Some(Planned::PostSetAside);
        }
        let loaded = matches!(self.remote, Remote::Loaded(_));
        if !self.rivals.is_empty() {
            return match &self.halt {
                Halt::Clear if !loaded => Some(Planned::Load),
                Halt::Clear | Halt::Failed(_) | Halt::Conflict { .. } => None,
            };
        }
        match &self.halt {
            Halt::Failed(_) | Halt::Conflict { failed: Some(_) } => None,
            Halt::Conflict { failed: None } => {
                (loaded && self.post_ready(true)).then_some(Planned::Post)
            }
            Halt::Clear if !loaded => Some(Planned::Load),
            Halt::Clear if self.post_ready(false) => Some(Planned::Post),
            Halt::Clear => self.edits.unsaved().then_some(Planned::Write),
        }
    }

    fn base(&self) -> Option<Base> {
        match (&self.remote, &self.request) {
            (Remote::Unloaded(base), _) => base.clone(),
            (Remote::Loaded(snapshot), Request::Writing { body, .. }) => Some(Base {
                revision: snapshot.revision,
                written: Some(body.clone()),
            }),
            (
                Remote::Loaded(snapshot),
                Request::Recovering
                | Request::Idle
                | Request::Loading
                | Request::Posting
                | Request::PostingSetAside,
            ) => Some(Base {
                revision: snapshot.revision,
                written: None,
            }),
            (Remote::Ambiguous { snapshot, written }, _) => Some(Base {
                revision: snapshot.revision,
                written: Some(written.clone()),
            }),
        }
    }
}

impl DraftSession {
    pub fn new(scope: String) -> Self {
        Self::starting(scope, Request::Idle)
    }

    pub(crate) fn recovering_from_device(scope: String) -> Self {
        Self::starting(scope, Request::Recovering)
    }

    fn starting(scope: String, request: Request) -> Self {
        Self {
            scope,
            epoch: 0,
            handed_back: None,
            unrecovered: Vec::new(),
            state: State::Open(Box::new(Draft {
                body: DraftBody::default(),
                remote: Remote::Unloaded(None),
                edits: Edits {
                    latest: 0,
                    saved: 0,
                },
                uploading: false,
                adopting: Vec::new(),
                lost: Vec::new(),
                next_key: 0,
                request,
                halt: Halt::Clear,
                send: Send::Idle,
                set_aside: Vec::new(),
                rivals: Vec::new(),
            })),
        }
    }

    pub(crate) fn scope(&self) -> &str {
        &self.scope
    }

    pub const fn epoch(&self) -> u64 {
        self.epoch
    }

    fn replaced(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
    }

    fn handed_back(&mut self) {
        self.replaced();
        self.handed_back = Some(self.epoch);
    }

    fn dropped(&self, work: &'static str) {
        tracing::info!(
            scope = %self.scope,
            work,
            "this draft's Forge pairing was removed, so its work is dropped"
        );
    }

    const fn draft(&self) -> Option<&Draft> {
        match &self.state {
            State::Open(draft) => Some(draft),
            State::Removed => None,
        }
    }

    pub fn body(&self) -> &DraftBody {
        self.draft().map_or(&EMPTY_BODY, |draft| &draft.body)
    }

    pub(crate) fn shown(&self) -> Option<&DraftBody> {
        let draft = self.draft()?;
        let sending_it = draft
            .in_flight()
            .is_some_and(|outgoing| outgoing.sent == draft.body);
        let nothing_yet = matches!(draft.remote, Remote::Unloaded(_)) && draft.body.is_empty();
        (!sending_it && !nothing_yet).then_some(&draft.body)
    }

    pub(crate) fn unreadable(&self) -> Option<&serde_json::Error> {
        self.draft()
            .filter(|draft| !draft.edits.unsaved())
            .and_then(Draft::snapshot)
            .and_then(|snapshot| snapshot.body.unreadable())
    }

    pub(crate) fn take_unrecovered(&mut self) -> Vec<Unrecovered> {
        std::mem::take(&mut self.unrecovered)
    }

    pub(crate) fn set_unrecovered(&mut self, unrecovered: Unrecovered) {
        self.unrecovered.push(unrecovered);
    }

    pub fn recovering(&self) -> bool {
        self.draft()
            .is_some_and(|draft| matches!(draft.request, Request::Recovering))
    }

    pub(crate) fn recovered(&mut self) {
        let State::Open(draft) = &mut self.state else {
            unreachable!(
                "invariant: draft {} finishes recovering before it can be removed",
                self.scope
            );
        };
        assert!(
            matches!(draft.request, Request::Recovering),
            "invariant: draft {} finishes recovering only once",
            self.scope
        );
        draft.request = Request::Idle;
    }

    pub fn is_loaded(&self) -> bool {
        self.draft()
            .is_some_and(|draft| !matches!(draft.remote, Remote::Unloaded(_)))
    }

    pub fn conflict(&self) -> bool {
        self.draft().is_some_and(|draft| {
            !draft.rivals.is_empty() || matches!(draft.halt, Halt::Conflict { .. })
        })
    }

    pub(crate) fn choosing_draft(&self) -> bool {
        self.draft().is_some_and(|draft| !draft.rivals.is_empty())
    }

    pub fn halted(&self) -> bool {
        self.draft().is_none_or(Draft::halted)
    }

    pub fn error(&self) -> Option<editor_core::Problem> {
        match &self.state {
            State::Removed => Some(editor_core::Problem::new(REMOVED)),
            State::Open(draft) if !draft.rivals.is_empty() => {
                Some(editor_core::Problem::new(RIVAL))
            }
            State::Open(draft) => match &draft.halt {
                Halt::Conflict { .. } => Some(editor_core::Problem::new(CONFLICT)),
                Halt::Failed(failure) => draft
                    .set_aside_failure()
                    .or_else(|| (!failure.unanswered()).then(|| failure.problem())),
                Halt::Clear => draft.set_aside_failure().or_else(|| {
                    draft
                        .adopting
                        .iter()
                        .find_map(|adoption| match &adoption.upload {
                            Upload::Waiting(failure) => Some(failure.problem()),
                            Upload::Queued | Upload::Running => None,
                        })
                }),
            },
        }
    }

    pub fn evictable(&self) -> bool {
        self.draft().is_none_or(|draft| {
            matches!(draft.request, Request::Idle)
                && !draft.edits.unsaved()
                && draft.outgoing().is_none()
                && draft.set_aside.is_empty()
                && draft.adopting.is_empty()
                && draft.lost.is_empty()
        })
    }

    pub(crate) fn stuck(&self) -> bool {
        self.draft().is_none_or(|draft| {
            draft.halted()
                || (matches!(draft.request, Request::Idle)
                    && draft.plan().is_none()
                    && draft
                        .adopting
                        .iter()
                        .all(|adoption| matches!(adoption.upload, Upload::Waiting(_))))
        })
    }

    pub fn pending(&self) -> bool {
        self.draft().is_some_and(|draft| {
            draft.edits.unsaved()
                || draft.in_flight().is_some()
                || !draft.set_aside.is_empty()
                || !draft.adopting.is_empty()
        })
    }

    pub(crate) fn keeping_set_aside(&self) -> bool {
        self.draft().is_some_and(|draft| {
            draft
                .set_aside
                .iter()
                .any(|set_aside| matches!(set_aside.stage, SetAsideStage::Keeping))
        })
    }

    pub(crate) fn set_aside_kept(&mut self) {
        if let State::Open(draft) = &mut self.state {
            for set_aside in &mut draft.set_aside {
                if matches!(set_aside.stage, SetAsideStage::Keeping) {
                    set_aside.stage = SetAsideStage::Queued;
                }
            }
        }
    }

    pub(crate) fn keepable(&self) -> bool {
        self.pending()
            || self
                .draft()
                .is_some_and(|draft| !draft.lost.is_empty() || draft.released())
    }

    pub(crate) fn settled_with_forge(&self) -> bool {
        self.draft()
            .is_some_and(|draft| matches!(draft.remote, Remote::Loaded(_)))
            && !self.keepable()
    }

    pub(crate) fn recover(
        &mut self,
        recovery: KeptDraft,
        images: Vec<PendingUpload>,
        damaged: Vec<KeptLostImage>,
    ) {
        let State::Open(draft) = &mut self.state else {
            unreachable!(
                "invariant: draft {} is recovered as it opens, before it can be removed",
                self.scope
            );
        };
        draft.remote = Remote::Unloaded(recovery.base);
        draft
            .set_aside
            .extend(recovery.set_aside.into_iter().map(|request| SetAside {
                request,
                stage: SetAsideStage::Queued,
            }));
        draft.restore(recovery.body, recovery.post);
        for lost in recovery.lost.into_iter().chain(damaged) {
            draft.lose(lost.name, lost.reason);
        }
        for image in images {
            draft.adopt(image);
        }
    }

    pub(crate) fn offer_rival(
        &mut self,
        slot: BesideSlot,
        recovery: KeptDraft,
        images: Vec<PendingUpload>,
        damaged: Vec<KeptLostImage>,
    ) {
        let State::Open(draft) = &mut self.state else {
            unreachable!(
                "invariant: draft {} is offered drafts kept beside it as it opens, before it can be removed",
                self.scope
            );
        };
        draft.rivals.push(Rival {
            slot,
            body: recovery.body,
            post: recovery.post,
            lost: recovery.lost.into_iter().chain(damaged).collect(),
            images,
            set_aside: recovery.set_aside,
        });
    }

    pub(crate) fn kept(&self) -> KeptDraft {
        KeptDraft {
            body: self.body().clone(),
            base: self.draft().and_then(Draft::base),
            post: self
                .draft()
                .and_then(Draft::outgoing)
                .map(|outgoing| UnsentPost {
                    submission: outgoing.request.clone(),
                    sent: outgoing.sent.clone(),
                    released: outgoing.stage == Stage::Released,
                }),
            positions: self.draft().map_or_else(Vec::new, |draft| {
                draft
                    .adopting
                    .iter()
                    .map(|image| image.positions.clone())
                    .collect()
            }),
            lost: self.draft().map_or_else(Vec::new, |draft| {
                draft
                    .lost
                    .iter()
                    .map(|lost| KeptLostImage {
                        name: lost.name.clone(),
                        reason: lost.reason.clone(),
                    })
                    .collect()
            }),
            set_aside: self.draft().map_or_else(Vec::new, |draft| {
                draft
                    .set_aside
                    .iter()
                    .map(|set_aside| set_aside.request.clone())
                    .collect()
            }),
        }
    }

    pub(crate) fn parked_beside_failed_send(&self) -> bool {
        self.draft()
            .is_some_and(|draft| draft.released() && !draft.body.follow_ups.is_empty())
    }

    pub(crate) fn lost(&self) -> &[LostImage] {
        self.draft().map_or(&[], |draft| draft.lost.as_slice())
    }

    pub(crate) fn dismiss_lost(&mut self, key: LostKey) {
        if let State::Open(draft) = &mut self.state {
            draft.lost.retain(|lost| lost.key != key);
        }
    }

    pub(crate) fn adopt(&mut self, image: PendingUpload) {
        let State::Open(draft) = &mut self.state else {
            self.dropped("an image handed over from the composer");
            return;
        };
        draft.adopt(image);
    }

    pub(crate) fn view_closed(&mut self) {
        if let State::Open(draft) = &mut self.state {
            draft.uploading = false;
        }
    }

    pub(crate) fn next_uploads(&mut self) -> Vec<(AdoptionKey, AdoptedImage)> {
        let State::Open(draft) = &mut self.state else {
            return Vec::new();
        };
        draft
            .adopting
            .iter_mut()
            .filter(|adoption| match adoption.upload {
                Upload::Queued => true,
                Upload::Running | Upload::Waiting(_) => false,
            })
            .map(|adoption| {
                adoption.upload = Upload::Running;
                (adoption.key, adoption.image.clone())
            })
            .collect()
    }

    pub(crate) fn image_read(&mut self, key: AdoptionKey, bytes: Arc<[u8]>) {
        let State::Open(draft) = &mut self.state else {
            self.dropped("a handed-over image that was read");
            return;
        };
        if let Some(index) = draft.adoption(&self.scope, key) {
            draft.adopting[index].image = AdoptedImage::Read(bytes);
        }
    }

    pub(crate) fn unacknowledged_images(&self) -> Vec<(String, AdoptedImage)> {
        self.draft().map_or_else(Vec::new, |draft| {
            draft
                .adopting
                .iter()
                .map(|adoption| (adoption.name.clone(), adoption.image.clone()))
                .collect()
        })
    }

    pub(crate) fn adopted(
        &mut self,
        key: AdoptionKey,
        result: Result<BlobHash, AdoptImageError>,
    ) -> Option<ArrivedImage> {
        let State::Open(draft) = &mut self.state else {
            self.dropped("a handed-over image's upload result");
            return None;
        };
        let index = draft.adoption(&self.scope, key)?;
        assert!(
            matches!(draft.adopting[index].upload, Upload::Running),
            "invariant: draft {} finished an image upload it started",
            self.scope
        );
        match result {
            Ok(hash) => {
                let image = draft.adopting.remove(index);
                let before = (!image.positions.is_empty()).then(|| draft.body.text.clone());
                draft.merge_image(hash.clone(), &image.positions);
                Some(ArrivedImage {
                    hash,
                    placement: before.map(|before| Placement {
                        before,
                        positions: image.positions,
                    }),
                })
            }
            Err(source) => {
                draft.fail_adoption(&self.scope, index, source);
                None
            }
        }
    }

    pub const fn removed(&self) -> bool {
        matches!(self.state, State::Removed)
    }

    pub fn sending(&self) -> bool {
        self.draft()
            .is_some_and(|draft| draft.in_flight().is_some())
    }

    pub(crate) fn sending_draft(&self) -> Option<&DraftBody> {
        Some(&self.draft()?.in_flight()?.sent)
    }

    pub(crate) fn awaiting_inline_image(&self) -> bool {
        self.draft().is_some_and(|draft| {
            draft
                .adopting
                .iter()
                .any(|image| !image.positions.is_empty())
        })
    }

    pub(crate) fn sendable(&self) -> bool {
        self.draft().is_some_and(|draft| {
            draft.in_flight().is_none() && !matches!(draft.request, Request::Recovering)
        })
    }

    pub fn posting(&self) -> Posting {
        let Some(draft) = self.draft() else {
            return Posting::Idle;
        };
        match &draft.send {
            Send::Idle => Posting::Idle,
            Send::Accepted(thread) => Posting::Accepted(thread.clone()),
            Send::Outgoing(outgoing) if outgoing.stage == Stage::Released => Posting::Failed,
            Send::Outgoing(outgoing) => Posting::Sending(outgoing.request.thread.clone()),
        }
    }

    #[must_use]
    pub(crate) fn in_flight_message(&self) -> Option<(ThreadId, ItemId)> {
        self.draft()?.in_flight().map(|outgoing| {
            (
                outgoing.request.thread.clone(),
                outgoing.request.message.id.clone(),
            )
        })
    }

    #[must_use]
    pub(crate) fn outgoing_submission(&self) -> Option<&Submission> {
        self.draft()?.outgoing().map(|outgoing| &outgoing.request)
    }

    #[must_use]
    pub(crate) fn creating(&self) -> Option<&ThreadId> {
        self.draft()?
            .outgoing()
            .filter(|outgoing| outgoing.request.create.is_some())
            .map(|outgoing| &outgoing.request.thread)
    }

    pub(crate) fn waiting_on_forge(&self) -> bool {
        self.draft().is_some_and(
            |draft| matches!(&draft.halt, Halt::Failed(failure) if failure.unanswered()),
        )
    }

    pub fn send_failed(&self) -> bool {
        self.draft().is_some_and(Draft::released)
    }

    pub fn queue(&mut self, body: DraftBody, seen: u64, uploading: bool) -> bool {
        let State::Open(draft) = &mut self.state else {
            self.dropped("an edit");
            return false;
        };
        if matches!(draft.request, Request::Recovering) {
            tracing::info!(
                scope = %self.scope,
                "an edit arrived while the draft kept on this device was being read, so it is not taken"
            );
            return false;
        }
        draft.uploading = uploading;
        let stale = seen != self.epoch;
        let over_hand_back = stale && self.handed_back == Some(self.epoch);
        let body = match draft.outgoing().filter(|_| over_hand_back) {
            Some(failed) => fold_back(&failed.sent, body),
            None if stale => keep_parked(&draft.body, body),
            None => body,
        };
        if draft.body == body {
            return false;
        }
        let unseen = stale
            && !over_hand_back
            && draft
                .snapshot()
                .is_some_and(|snapshot| !snapshot.body.is_empty() && !snapshot.body.matches(&body));
        draft.replace_body(body);
        draft.edits.edit();
        draft.clear_failure();
        if unseen {
            draft.halt_on_conflict(&self.scope);
        }
        true
    }

    pub fn submit(&mut self, submission: Submission) -> Result<(), SendRefusal> {
        let State::Open(draft) = &mut self.state else {
            return Err(SendRefusal::NoDraft);
        };
        if matches!(draft.request, Request::Recovering) {
            return Err(SendRefusal::DraftLoading);
        }
        if !draft.rivals.is_empty() {
            return Err(SendRefusal::ChoosingDraft);
        }
        if draft.in_flight().is_some() {
            return Err(SendRefusal::AlreadySending);
        }
        let request = match std::mem::replace(&mut draft.send, Send::Idle) {
            Send::Outgoing(failed) if failed.request.resends(&submission) => failed
                .request
                .steered(submission.message.steer, submission.timing),
            Send::Outgoing(failed) => submission.retrying(&failed.request),
            Send::Idle | Send::Accepted(_) => submission,
        };
        draft.send = Send::Outgoing(Box::new(Outgoing {
            request,
            sent: draft.body.clone(),
            stage: Stage::Queued,
            edited: draft.edits.latest,
        }));
        draft.clear_failure();
        Ok(())
    }

    pub fn retry(&mut self) {
        if let State::Open(draft) = &mut self.state {
            draft.clear_failure();
            draft.requeue_waiting();
            for set_aside in &mut draft.set_aside {
                if matches!(set_aside.stage, SetAsideStage::Failed(_)) {
                    set_aside.stage = SetAsideStage::Queued;
                }
            }
        }
    }

    pub fn keep_local(&mut self) -> Option<BesideSlot> {
        if let State::Open(draft) = &mut self.state {
            if !draft.rivals.is_empty() {
                let rival = draft.rivals.remove(0);
                draft.set_aside.extend(
                    rival
                        .set_aside
                        .into_iter()
                        .chain(rival.post.and_then(UnsentPost::unanswered))
                        .map(SetAside::keeping),
                );
                return Some(rival.slot);
            }
            draft.halt = match std::mem::replace(&mut draft.halt, Halt::Clear) {
                Halt::Conflict {
                    failed: Some(failure),
                } => Halt::Failed(failure),
                Halt::Clear | Halt::Failed(_) | Halt::Conflict { failed: None } => Halt::Clear,
            };
        }
        None
    }

    pub fn use_remote(&mut self) -> Option<BesideSlot> {
        let State::Open(draft) = &mut self.state else {
            return None;
        };
        if !draft.rivals.is_empty() {
            let rival = draft.rivals.remove(0);
            let unsent = draft.set_aside_send();
            draft.set_aside.extend(
                unsent
                    .into_iter()
                    .chain(rival.set_aside)
                    .map(SetAside::keeping),
            );
            draft.adopting.clear();
            draft.lost.clear();
            draft.restore(rival.body, rival.post);
            for lost in rival.lost {
                draft.lose(lost.name, lost.reason);
            }
            for image in rival.images {
                draft.adopt(image);
            }
            self.replaced();
            return Some(rival.slot);
        }
        draft.body = draft
            .snapshot()
            .map_or_else(DraftBody::default, |snapshot| snapshot.body.shown());
        draft.edits.settle();
        draft.adopting.clear();
        draft.halt = Halt::Clear;
        if draft.released() {
            draft.send = Send::Idle;
        }
        self.replaced();
        None
    }

    pub fn remove(&mut self) {
        self.state = State::Removed;
        self.replaced();
    }

    pub fn next_operation(&mut self) -> Option<Operation> {
        let State::Open(draft) = &mut self.state else {
            return None;
        };
        let planned = draft.plan()?;
        let (request, operation) = match (planned, &draft.remote, &mut draft.send) {
            (Planned::Load, _, _) => (Request::Loading, Operation::Load),
            (Planned::PostSetAside, _, _) => {
                let set_aside = draft
                    .set_aside
                    .first_mut()
                    .expect("invariant: a set-aside message is posted only while one is queued");
                set_aside.stage = SetAsideStage::Running;
                (
                    Request::PostingSetAside,
                    Operation::PostSetAside(Box::new(set_aside.request.clone())),
                )
            }
            (Planned::Write, Remote::Loaded(snapshot), _) => (
                Request::Writing {
                    body: Box::new(draft.body.clone()),
                    edited: draft.edits.latest,
                },
                Operation::Write {
                    expected_revision: snapshot.revision,
                    body: Box::new(draft.body.clone()),
                },
            ),
            (Planned::Post, Remote::Loaded(snapshot), Send::Outgoing(outgoing)) => {
                outgoing.stage = Stage::Running;
                outgoing.request.message.draft =
                    snapshot
                        .body
                        .matches(&outgoing.sent)
                        .then(|| DraftRevision {
                            scope: self.scope.clone(),
                            revision: snapshot.revision,
                        });
                (
                    Request::Posting,
                    Operation::Post(Box::new(outgoing.request.clone())),
                )
            }
            (Planned::Write | Planned::Post, Remote::Unloaded(_) | Remote::Ambiguous { .. }, _)
            | (Planned::Post, Remote::Loaded(_), Send::Idle | Send::Accepted(_)) => {
                unreachable!(
                    "invariant: draft {} plans writes and posts only against a loaded draft, and posts only an outgoing message",
                    self.scope
                )
            }
        };
        draft.request = request;
        Some(operation)
    }

    pub fn loaded(&mut self, result: Result<DraftSnapshot, CallError>) {
        let State::Open(draft) = &mut self.state else {
            self.dropped("a draft load's result");
            return;
        };
        let request = std::mem::replace(&mut draft.request, Request::Idle);
        assert!(
            matches!(request, Request::Loading),
            "invariant: draft {} finished a load it did not start",
            self.scope
        );
        match result {
            Ok(snapshot) => {
                let snapshot = Snapshot::from(snapshot);
                let own = |own: bool| if own { Origin::Own } else { Origin::Changed };
                let origin =
                    match &draft.remote {
                        Remote::Unloaded(None) => Origin::Unknown,
                        Remote::Unloaded(Some(base)) => own(snapshot.revision == base.revision
                            || base
                                .written
                                .as_ref()
                                .is_some_and(|written| snapshot.body.matches(written))),
                        Remote::Loaded(previous) => own(snapshot.revision == previous.revision),
                        Remote::Ambiguous {
                            snapshot: previous,
                            written,
                        } => own(snapshot.revision == previous.revision
                            || snapshot.body.matches(written)),
                    };
                if draft.arrived(&self.scope, snapshot, origin) == Arrival::Replaced {
                    self.replaced();
                }
            }
            Err(source) => {
                let failure = DraftFailure::Load {
                    scope: self.scope.clone(),
                    source,
                };
                if draft.fail(&self.scope, failure) {
                    self.handed_back();
                }
            }
        }
    }

    pub fn written(&mut self, result: Result<DraftWriteResult, CallError>) {
        let State::Open(draft) = &mut self.state else {
            self.dropped("a draft write's result");
            return;
        };
        let Request::Writing {
            body: written,
            edited,
        } = std::mem::replace(&mut draft.request, Request::Idle)
        else {
            unreachable!(
                "invariant: draft {} finished a write it did not start",
                self.scope
            );
        };
        match result {
            Ok(result) => {
                let current = Snapshot::from(result.current);
                if result.saved || current.body.matches(&written) {
                    draft.remote = Remote::Loaded(current);
                    draft.edits.saved_through(edited);
                    draft.requeue_waiting();
                } else if draft.arrived(&self.scope, current, Origin::Changed) == Arrival::Replaced
                {
                    self.replaced();
                }
            }
            Err(source) => {
                let snapshot = match std::mem::replace(&mut draft.remote, Remote::Unloaded(None)) {
                    Remote::Loaded(snapshot) | Remote::Ambiguous { snapshot, .. } => snapshot,
                    Remote::Unloaded(_) => {
                        unreachable!("invariant: draft {} wrote before it loaded", self.scope)
                    }
                };
                draft.remote = Remote::Ambiguous { snapshot, written };
                let failure = DraftFailure::Save {
                    scope: self.scope.clone(),
                    source,
                };
                if draft.fail(&self.scope, failure) {
                    self.handed_back();
                }
            }
        }
    }

    pub(crate) fn posted_set_aside(&mut self, result: Result<(), PostMessageError>) -> bool {
        let State::Open(draft) = &mut self.state else {
            self.dropped("a set-aside message's result");
            return false;
        };
        let request = std::mem::replace(&mut draft.request, Request::Idle);
        assert!(
            matches!(request, Request::PostingSetAside),
            "invariant: draft {} finished a set-aside post it did not start",
            self.scope
        );
        match result {
            Ok(()) => {
                draft.set_aside.remove(0);
                false
            }
            Err(source) if source.refusal() == Refusal::Permanent => {
                let failure = DraftFailure::SetAside {
                    scope: self.scope.clone(),
                    source,
                };
                tracing::warn!(
                    scope = %self.scope,
                    error = %diagnostics::chain(&failure),
                    "Forge refused a message sent from a draft the user set aside for good; handing its text back"
                );
                let refused = draft.set_aside.remove(0).request;
                draft.hand_back_set_aside(refused, failure);
                self.handed_back();
                true
            }
            Err(source) => {
                let failure = DraftFailure::SetAside {
                    scope: self.scope.clone(),
                    source,
                };
                tracing::warn!(
                    scope = %self.scope,
                    error = %diagnostics::chain(&failure),
                    "a message sent from a draft the user set aside failed; it waits for Try again"
                );
                draft.set_aside[0].stage = SetAsideStage::Failed(failure);
                false
            }
        }
    }

    pub fn posted(&mut self, result: Result<(), PostMessageError>, thread: ThreadId) {
        let State::Open(draft) = &mut self.state else {
            self.dropped("a sent message's result");
            return;
        };
        let request = std::mem::replace(&mut draft.request, Request::Idle);
        assert!(
            matches!(request, Request::Posting),
            "invariant: draft {} finished a post it did not start",
            self.scope
        );
        let mut replaced = false;
        match result {
            Ok(()) => {
                let Send::Outgoing(outgoing) =
                    std::mem::replace(&mut draft.send, Send::Accepted(thread))
                else {
                    unreachable!(
                        "invariant: draft {} posted a message it was not sending",
                        self.scope
                    );
                };
                if let Some(cleared) = &outgoing.request.message.draft {
                    draft.remote = Remote::Unloaded(Some(Base {
                        revision: cleared.revision,
                        written: None,
                    }));
                }
                draft.requeue_waiting();
                if outgoing.edited == draft.edits.latest && draft.body == outgoing.sent {
                    let mut waiting = outgoing.sent.follow_ups;
                    if waiting.is_empty() {
                        let left = draft
                            .snapshot()
                            .filter(|_| outgoing.request.message.draft.is_none())
                            .map_or_else(DraftBody::default, |snapshot| snapshot.body.shown());
                        draft.edits.settle();
                        replaced = draft.show(left) == Arrival::Replaced;
                    } else {
                        let mut next = waiting.remove(0);
                        next.follow_ups = waiting;
                        draft.replace_body(next);
                        draft.edits.edit();
                        replaced = true;
                    }
                } else {
                    let body = keep_parked(&outgoing.sent, draft.body.clone());
                    if body != draft.body {
                        draft.body = body;
                        draft.edits.edit();
                        replaced = true;
                    }
                }
                if !draft.edits.unsaved() {
                    draft.halt = match std::mem::replace(&mut draft.halt, Halt::Clear) {
                        Halt::Conflict {
                            failed: Some(failure),
                        } => Halt::Failed(failure),
                        Halt::Clear | Halt::Conflict { failed: None } => Halt::Clear,
                        failed @ Halt::Failed(_) => failed,
                    };
                }
            }
            Err(source) => {
                let failure = DraftFailure::Send {
                    scope: self.scope.clone(),
                    source,
                };
                if draft.fail(&self.scope, failure) {
                    self.handed_back();
                }
            }
        }
        if replaced {
            self.replaced();
        }
    }
}

#[cfg(test)]
#[path = "../../tests/composer/draft_session.rs"]
mod tests;
