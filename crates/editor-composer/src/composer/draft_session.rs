use super::attachment::{PendingUpload, ReadImageError};
use super::controller::SendRefusal;
use super::draft_body::DraftBody;
use super::image_marks::{self, Position};
use super::shelf::{KeepImageError, ReadKeptImageError};
use artisan_api::{BlobHash, CreateThread, ItemId, SendMessage, ThreadId, Timestamp};
use editor_core::{HostId, client::CallError};
use serde::{Deserialize, Serialize};
use std::time::Duration;

pub(crate) const SAVE_DELAY: Duration = Duration::from_millis(400);

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DraftHome {
    NewThread,
    Thread { host: HostId, thread: ThreadId },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Shelving {
    #[default]
    InComposer,
    Stashed,
}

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
    #[error("read image {image} of message {message}")]
    ReadImage {
        message: ItemId,
        image: BlobHash,
        #[source]
        source: ReadKeptImageError,
    },
    #[error("the task reading image {image} of message {message} stopped")]
    ReadTask {
        message: ItemId,
        image: BlobHash,
        #[source]
        source: editor_core::runtime::JoinError,
    },
    #[error("send image {image} of message {message}")]
    SendImage {
        message: ItemId,
        image: BlobHash,
        #[source]
        source: CallError,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum AdoptImageError {
    #[error("read the image")]
    Read(#[source] ReadImageError),
    #[error("convert the image")]
    Convert(#[source] super::encode::EncodeError),
    #[error("keep the image on this device")]
    Keep(#[source] KeepImageError),
    #[error("the image conversion task stopped")]
    Task(#[source] editor_core::runtime::JoinError),
}

#[derive(Debug, thiserror::Error)]
#[error("Couldn't send the message")]
pub struct SendDraftError {
    #[source]
    source: PostMessageError,
}

impl SendDraftError {
    fn problem(&self) -> editor_core::Problem {
        editor_core::Problem::caused_by(format!("{self}."), &self.source)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct UnsentPost {
    pub(crate) host: HostId,
    pub(crate) submission: Submission,
    pub(crate) sent: DraftBody,
    #[serde(default)]
    pub(crate) released: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct KeptLostImage {
    pub(crate) name: String,
    pub(crate) reason: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct KeptDraft {
    pub(crate) home: DraftHome,
    #[serde(default)]
    pub(crate) shelving: Shelving,
    pub(crate) edited_at: Timestamp,
    pub(crate) body: DraftBody,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) post: Option<UnsentPost>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) lost: Vec<KeptLostImage>,
}

impl KeptDraft {
    pub(crate) fn image_hashes(&self) -> impl Iterator<Item = &BlobHash> {
        self.body
            .image_hashes()
            .chain(self.post.iter().flat_map(|post| post.sent.image_hashes()))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Interrupted,
    Running,
    Released,
}

#[derive(Debug)]
struct Outgoing {
    host: HostId,
    request: Submission,
    sent: DraftBody,
    stage: Stage,
    edited: u64,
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

#[derive(Debug)]
struct Adoption {
    key: AdoptionKey,
    positions: Vec<Position>,
    name: String,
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
pub(crate) enum Resumption {
    Nothing,
    Post(Box<Submission>),
    HandedBack,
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
    let mut rest = typed;
    let mut parked = sent.follow_ups.clone();
    for body in std::mem::take(&mut rest.follow_ups) {
        park(&mut parked, body);
    }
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

#[derive(Debug)]
pub struct DraftSession {
    home: DraftHome,
    shelving: Shelving,
    edited_at: Timestamp,
    epoch: u64,
    handed_back: Option<u64>,
    body: DraftBody,
    edits: u64,
    adopting: Vec<Adoption>,
    lost: Vec<LostImage>,
    next_key: u64,
    send: Send,
    failure: Option<SendDraftError>,
}

impl DraftSession {
    #[must_use]
    pub fn new(home: DraftHome, now: Timestamp) -> Self {
        Self {
            home,
            shelving: Shelving::InComposer,
            edited_at: now,
            epoch: 0,
            handed_back: None,
            body: DraftBody::default(),
            edits: 0,
            adopting: Vec::new(),
            lost: Vec::new(),
            next_key: 0,
            send: Send::Idle,
            failure: None,
        }
    }

    #[must_use]
    pub(crate) fn recovered(kept: KeptDraft) -> Self {
        let mut session = Self::new(kept.home, kept.edited_at);
        session.shelving = kept.shelving;
        if let Some(post) = kept.post {
            session.send = Send::Outgoing(Box::new(Outgoing {
                host: post.host,
                request: post.submission,
                sent: post.sent,
                stage: if post.released {
                    Stage::Released
                } else {
                    Stage::Interrupted
                },
                edited: 0,
            }));
        }
        session.body = kept.body;
        for lost in kept.lost {
            session.lose(lost.name, lost.reason);
        }
        session
    }

    #[must_use]
    pub(crate) fn kept(&self) -> Option<KeptDraft> {
        let post = self.outgoing().map(|outgoing| UnsentPost {
            host: outgoing.host.clone(),
            submission: outgoing.request.clone(),
            sent: outgoing.sent.clone(),
            released: outgoing.stage == Stage::Released,
        });
        (!self.body.is_empty() || post.is_some() || !self.lost.is_empty()).then(|| KeptDraft {
            home: self.home.clone(),
            shelving: self.shelving,
            edited_at: self.edited_at,
            body: self.body.clone(),
            post,
            lost: self
                .lost
                .iter()
                .map(|lost| KeptLostImage {
                    name: lost.name.clone(),
                    reason: lost.reason.clone(),
                })
                .collect(),
        })
    }

    #[must_use]
    pub const fn home(&self) -> &DraftHome {
        &self.home
    }

    pub(crate) fn rehome(&mut self, home: DraftHome) {
        self.home = home;
    }

    pub(crate) const fn stashed(&self) -> bool {
        matches!(self.shelving, Shelving::Stashed)
    }

    pub(crate) const fn shelve(&mut self, shelving: Shelving) {
        self.shelving = shelving;
    }

    #[must_use]
    pub const fn edited_at(&self) -> Timestamp {
        self.edited_at
    }

    #[must_use]
    pub const fn epoch(&self) -> u64 {
        self.epoch
    }

    #[must_use]
    pub const fn body(&self) -> &DraftBody {
        &self.body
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

    const fn replaced(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
    }

    const fn edit(&mut self) {
        self.edits = self
            .edits
            .checked_add(1)
            .expect("invariant: a draft is edited fewer than u64::MAX times");
    }

    fn next_key(&mut self) -> u64 {
        let key = self.next_key;
        self.next_key = self
            .next_key
            .checked_add(1)
            .expect("invariant: a draft hands out fewer than u64::MAX image keys");
        key
    }

    #[must_use]
    pub(crate) fn shown(&self) -> Option<&DraftBody> {
        let sending_it = self
            .in_flight()
            .is_some_and(|outgoing| outgoing.sent == self.body);
        (!sending_it).then_some(&self.body)
    }

    #[must_use]
    pub fn unfinished(&self) -> bool {
        let running = self
            .outgoing()
            .is_some_and(|outgoing| outgoing.stage == Stage::Running && outgoing.sent == self.body);
        !running && (self.body.has_content() || !self.lost.is_empty())
    }

    #[must_use]
    pub(crate) fn vacant(&self) -> bool {
        !self.body.has_content()
            && self.outgoing().is_none()
            && self.adopting.is_empty()
            && self.lost.is_empty()
    }

    #[must_use]
    pub(crate) fn working(&self) -> bool {
        !self.adopting.is_empty()
            || self
                .outgoing()
                .is_some_and(|outgoing| outgoing.stage == Stage::Running)
    }

    #[must_use]
    pub fn error(&self) -> Option<editor_core::Problem> {
        self.failure.as_ref().map(SendDraftError::problem)
    }

    #[must_use]
    pub(crate) fn parked_beside_failed_send(&self) -> bool {
        self.released() && !self.body.follow_ups.is_empty()
    }

    pub(crate) fn lost(&self) -> &[LostImage] {
        &self.lost
    }

    fn lose(&mut self, name: String, reason: String) {
        let key = LostKey(self.next_key());
        self.lost.push(LostImage { key, name, reason });
    }

    pub(crate) fn dismiss_lost(&mut self, key: LostKey) {
        self.lost.retain(|lost| lost.key != key);
    }

    pub(crate) fn adopt(&mut self, image: &mut PendingUpload) -> AdoptionKey {
        let mut positions = std::mem::take(&mut image.positions);
        positions.retain(|position| self.body.text.is_char_boundary(position.byte));
        positions.sort_unstable();
        let key = AdoptionKey(self.next_key());
        self.adopting.push(Adoption {
            key,
            positions,
            name: image.name().to_owned(),
        });
        key
    }

    pub(crate) fn adopted(
        &mut self,
        key: AdoptionKey,
        result: Result<BlobHash, AdoptImageError>,
    ) -> Option<ArrivedImage> {
        let Some(index) = self
            .adopting
            .iter()
            .position(|adoption| adoption.key == key)
        else {
            tracing::info!("an image landed after its draft was discarded");
            return None;
        };
        let image = self.adopting.remove(index);
        match result {
            Ok(hash) => {
                let before = (!image.positions.is_empty()).then(|| self.body.text.clone());
                self.merge_image(hash.clone(), &image.positions);
                Some(ArrivedImage {
                    hash,
                    placement: before.map(|before| Placement {
                        before,
                        positions: image.positions,
                    }),
                })
            }
            Err(error) => {
                let reason = diagnostics::chain(&error);
                tracing::warn!(%reason, "an image pasted before leaving the draft can't be kept");
                self.lose(image.name, reason);
                None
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
        self.edit();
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

    #[must_use]
    pub fn sending(&self) -> bool {
        self.in_flight().is_some()
    }

    #[must_use]
    pub(crate) fn sending_draft(&self) -> Option<&DraftBody> {
        Some(&self.in_flight()?.sent)
    }

    #[must_use]
    pub(crate) fn awaiting_inline_image(&self) -> bool {
        self.adopting
            .iter()
            .any(|image| !image.positions.is_empty())
    }

    #[must_use]
    pub fn posting(&self) -> Posting {
        match &self.send {
            Send::Idle => Posting::Idle,
            Send::Accepted(thread) => Posting::Accepted(thread.clone()),
            Send::Outgoing(outgoing) if outgoing.stage == Stage::Released => Posting::Failed,
            Send::Outgoing(outgoing) => Posting::Sending(outgoing.request.thread.clone()),
        }
    }

    #[must_use]
    pub(crate) fn in_flight_message(&self) -> Option<(ThreadId, ItemId)> {
        self.in_flight().map(|outgoing| {
            (
                outgoing.request.thread.clone(),
                outgoing.request.message.id.clone(),
            )
        })
    }

    #[must_use]
    pub(crate) fn outgoing_submission(&self) -> Option<&Submission> {
        self.outgoing().map(|outgoing| &outgoing.request)
    }

    #[must_use]
    pub(crate) fn creating(&self) -> Option<&ThreadId> {
        self.outgoing()
            .filter(|outgoing| outgoing.request.create.is_some())
            .map(|outgoing| &outgoing.request.thread)
    }

    #[must_use]
    pub fn send_failed(&self) -> bool {
        self.released()
    }

    pub fn queue(&mut self, body: DraftBody, seen: u64, now: Timestamp) -> bool {
        let stale = seen != self.epoch;
        let over_hand_back = stale && self.handed_back == Some(self.epoch);
        let body = match self.outgoing().filter(|_| over_hand_back) {
            Some(failed) => fold_back(&failed.sent, body),
            None if stale => keep_parked(&self.body, body),
            None => body,
        };
        if self.body == body {
            return false;
        }
        self.replace_body(body);
        self.edit();
        self.edited_at = now;
        self.failure = None;
        true
    }

    pub(crate) fn replace(&mut self, body: DraftBody) {
        self.replace_body(body);
        self.edit();
        self.replaced();
    }

    pub fn submit(&mut self, host: HostId, submission: Submission) -> Result<(), SendRefusal> {
        if self.in_flight().is_some() {
            return Err(SendRefusal::AlreadySending);
        }
        let request = match std::mem::replace(&mut self.send, Send::Idle) {
            Send::Outgoing(failed)
                if failed.host == host && failed.request.resends(&submission) =>
            {
                failed
                    .request
                    .steered(submission.message.steer, submission.timing)
            }
            Send::Outgoing(failed) if failed.host == host => submission.retrying(&failed.request),
            Send::Outgoing(_) | Send::Idle | Send::Accepted(_) => submission,
        };
        self.send = Send::Outgoing(Box::new(Outgoing {
            host,
            request,
            sent: self.body.clone(),
            stage: Stage::Running,
            edited: self.edits,
        }));
        self.failure = None;
        Ok(())
    }

    pub(crate) fn resume(&mut self, host: &HostId) -> Resumption {
        let Send::Outgoing(outgoing) = &mut self.send else {
            return Resumption::Nothing;
        };
        match outgoing.stage {
            Stage::Running | Stage::Released => Resumption::Nothing,
            Stage::Interrupted if outgoing.host == *host => {
                outgoing.stage = Stage::Running;
                Resumption::Post(Box::new(outgoing.request.clone()))
            }
            Stage::Interrupted => {
                self.hand_back();
                Resumption::HandedBack
            }
        }
    }

    fn hand_back(&mut self) {
        let Send::Outgoing(outgoing) = &mut self.send else {
            unreachable!("invariant: only an outgoing message is handed back");
        };
        outgoing.stage = Stage::Released;
        if self.body != outgoing.sent {
            self.body = fold_back(&outgoing.sent, std::mem::take(&mut self.body));
            self.edit();
        }
        self.replaced();
        self.handed_back = Some(self.epoch);
    }

    pub fn posted(&mut self, result: Result<(), PostMessageError>) {
        assert!(
            self.outgoing()
                .is_some_and(|outgoing| outgoing.stage == Stage::Running),
            "invariant: a draft only finishes a post it started"
        );
        if let Err(source) = result {
            let failure = SendDraftError { source };
            tracing::warn!(
                error = %diagnostics::chain(&failure),
                "couldn't send a message; handing it back to its draft"
            );
            self.failure = Some(failure);
            self.hand_back();
            return;
        }
        let Send::Outgoing(outgoing) = std::mem::replace(&mut self.send, Send::Idle) else {
            unreachable!("invariant: the outgoing message was checked above");
        };
        self.send = Send::Accepted(outgoing.request.thread);
        let next = if outgoing.edited == self.edits && self.body == outgoing.sent {
            let mut waiting = outgoing.sent.follow_ups;
            if waiting.is_empty() {
                DraftBody::default()
            } else {
                let mut next = waiting.remove(0);
                next.follow_ups = waiting;
                next
            }
        } else {
            keep_parked(&outgoing.sent, self.body.clone())
        };
        if next != self.body {
            self.replace_body(next);
            self.edit();
            self.replaced();
        }
    }
}

#[cfg(test)]
#[path = "../../tests/composer/draft_session.rs"]
mod tests;
