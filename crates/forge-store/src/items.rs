use crate::content::ContentError;
use crate::error::AtStep as _;
use crate::error::{StorageError, operation_error};
use crate::item_row::Prior;
use crate::writer::{InputFailure, Tx, WriteFailure, saved_item};
use crate::{
    AnswerRefused, CreateThreadError, NewItem, ParentAsked, PendingInputs, SendRejected, Store,
    collection, content, fresh_item, read,
};
use artisan_api::{
    CreateThread, EngineId, Item, ItemId, ItemKind, ItemsPage, ItemsQuery, Phase, ProjectId,
    RowsPage, RowsView, Run, RunId, RunStatus, SendMessage, Seq, Status, Thread, ThreadId,
};
use forge_content::ItemTexts as _;
use rusqlite::{OptionalExtension as _, params};
use std::borrow::Cow;
use std::collections::HashMap;

pub(crate) const TRANSCRIPT_UNCHANGED: &str = concat!(
    include_str!("sql/state/max_seq.sql"),
    include_str!("sql/state/transcript_unchanged.sql")
);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ItemStatus {
    pub status: Status,
    pub is_agent: bool,
}

#[derive(Debug)]
pub enum TranscriptRefresh {
    Unchanged,
    Items(ItemsPage),
    Rows(RowsPage),
}

fn transcript_unchanged(
    conn: &rusqlite::Connection,
    thread: &ThreadId,
    since: Seq,
) -> Result<bool, StorageError> {
    let step = "state/transcript_unchanged.sql";
    let head = conn
        .prepare_cached(TRANSCRIPT_UNCHANGED)
        .at(step)?
        .query_row(params![thread.as_str(), since], |row| row.get::<_, Seq>(0))
        .optional()
        .at(step)?;
    Ok(head.is_some_and(|head| since <= head))
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Acceptance {
    pub title: Option<String>,
    pub remember_config: bool,
    pub from_agent: Option<ItemId>,
    pub sender: Option<artisan_api::Sender>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RequestKind {
    Question,
    Approval,
}

#[derive(Debug, PartialEq, Eq)]
pub struct PendingRequest {
    pub id: ItemId,
    pub thread_title: Option<String>,
    pub kind: RequestKind,
}

#[derive(Debug, thiserror::Error)]
pub enum SpawnFailure {
    #[error("task {agent} was already accepted")]
    Accepted { agent: ItemId },
    #[error(
        "thread {parent} already has {limit} active subagents. Wait for one to finish before starting another"
    )]
    AtCapacity {
        parent: ThreadId,
        limit: std::num::NonZeroU32,
    },
    #[error(transparent)]
    Thread(#[from] CreateThreadError),
    #[error(transparent)]
    Input(#[from] InputFailure),
}

fn check_capacity(conn: &rusqlite::Connection, parent: &ThreadId) -> Result<(), SpawnFailure> {
    if let Some(limit) = read::reached_agent_limit(conn, parent)? {
        return Err(SpawnFailure::AtCapacity {
            parent: parent.clone(),
            limit,
        });
    }
    Ok(())
}

fn check_daemon_capacity(
    conn: &rusqlite::Connection,
    project: &ProjectId,
    parent: &ThreadId,
    agent: &ItemId,
) -> Result<(), SpawnFailure> {
    let profile: artisan_api::daemon::Profile = read::setting(conn, artisan_api::daemon::PROFILE)?
        .map_or_else(
            || Ok(artisan_api::daemon::Profile::default()),
            read::from_value,
        )?;
    let mut active = conn
        .prepare_cached(include_str!("sql/daemon/active_workers.sql"))
        .at("daemon/active_workers.sql")?;
    let workers = active
        .query_map([project.as_str()], |row| {
            row.get::<_, String>(0).map(ItemId)
        })
        .at("daemon/active_workers.sql")?;
    let repair =
        |id: &ItemId| id.announcement() == Some(artisan_api::daemon::board::Announcement::Incident);
    let mut exclusive = repair(agent);
    let mut count = 0;
    for worker in workers {
        let worker = worker.at("daemon/active_workers.sql")?;
        count += 1;
        exclusive |= repair(&worker);
    }
    let limit = if exclusive {
        1
    } else {
        profile.concurrency(project)
    };
    if count >= limit {
        return Err(SpawnFailure::AtCapacity {
            parent: parent.clone(),
            limit: std::num::NonZeroU32::new(
                u32::try_from(limit).expect("invariant: concurrency is a byte"),
            )
            .expect("invariant: validated concurrency is at least one"),
        });
    }
    Ok(())
}

impl From<StorageError> for SpawnFailure {
    fn from(error: StorageError) -> Self {
        Self::Input(error.into())
    }
}

impl From<WriteFailure> for SpawnFailure {
    fn from(error: WriteFailure) -> Self {
        Self::Input(error.into())
    }
}

#[derive(Debug, thiserror::Error)]
pub enum AnswerFailure {
    #[error("the item does not exist")]
    NotFound,
    #[error(transparent)]
    Refused(#[from] AnswerRefused),
    #[error(transparent)]
    Content(ContentError),
    #[error(transparent)]
    Input(#[from] InputFailure),
}

impl From<ContentError> for AnswerFailure {
    fn from(error: ContentError) -> Self {
        if let ContentError::Refused(refused) = error {
            Self::Refused(refused)
        } else {
            Self::Content(error)
        }
    }
}

impl From<StorageError> for AnswerFailure {
    fn from(error: StorageError) -> Self {
        Self::Content(error.into())
    }
}

impl From<WriteFailure> for AnswerFailure {
    fn from(error: WriteFailure) -> Self {
        if let WriteFailure::Content(content) = error {
            content.into()
        } else {
            Self::Input(error.into())
        }
    }
}

operation_error!(UpsertItemError(WriteFailure), "save item {item} of thread {thread}", item: ItemId, thread: ThreadId);
operation_error!(ReopenAgentError(WriteFailure), "reopen agent {item} in run {run}", item: ItemId, run: RunId);
operation_error!(InsertMessageError(InputFailure), "insert message {item} into thread {thread}", item: ItemId, thread: ThreadId);
operation_error!(SendMessageError(InputFailure), "send message {item} to thread {thread}", item: ItemId, thread: ThreadId);
operation_error!(SettleAgentError(InputFailure), "report an agent's end to thread {thread}", thread: ThreadId);
operation_error!(AskParentError(InputFailure), "bring an agent's question to thread {thread}", thread: ThreadId);
operation_error!(OpenQuestionsError(ContentError), "read the open questions of thread {thread}", thread: ThreadId);
operation_error!(CloseQuestionsError(WriteFailure), "close the questions thread {thread} left open", thread: ThreadId);
operation_error!(SpawnAgentError(SpawnFailure), "spawn agent {agent} of thread {thread}", agent: ItemId, thread: ThreadId);
operation_error!(AcceptInputsError(WriteFailure), "accept the inputs of thread {thread} into run {run}", thread: ThreadId, run: RunId);
operation_error!(SetItemStatusError(WriteFailure), "set the status of item {item}", item: ItemId);
operation_error!(SupersedeReplyError(WriteFailure), "collapse the superseded reply {native:?} of thread {thread}", thread: ThreadId, native: String);
operation_error!(RequestContinueError(StorageError), "ask thread {thread} to continue", thread: ThreadId);
operation_error!(CarriedItemsError(StorageError), "read the items thread {thread} carries from a parked session", thread: ThreadId);
operation_error!(SettleCarriedError(WriteFailure), "settle the items thread {thread} carried from a parked session", thread: ThreadId);
operation_error!(ReadContinueError(StorageError), "read the continue request of thread {thread}", thread: ThreadId);
operation_error!(BeginRunError(WriteFailure), "begin run {run} of thread {thread}", run: RunId, thread: ThreadId);
operation_error!(TakeContinueError(StorageError), "take the continue request of thread {thread}", thread: ThreadId);
operation_error!(UnparkError(StorageError), "unpark thread {thread}", thread: ThreadId);
operation_error!(ContinuationChainError(StorageError), "count the continuations of thread {thread}", thread: ThreadId);
operation_error!(
    NextParkedError(StorageError),
    "read when the next parked turn is due"
);
operation_error!(ContinuePendingError(StorageError), "read whether thread {thread} waits to continue", thread: ThreadId);
operation_error!(CancelledItemsError(StorageError), "read the items run {run} left open", run: RunId);
operation_error!(RestoreInputsError(WriteFailure), "restore the undelivered inputs of thread {thread}", thread: ThreadId);
operation_error!(CancelInputsError(WriteFailure), "cancel the inputs of thread {thread} through seq {through}", thread: ThreadId, through: Seq);
operation_error!(SettleRunError(WriteFailure), "settle run {run} of thread {thread}", run: RunId, thread: ThreadId);
operation_error!(AnswerQuestionError(AnswerFailure), "answer question {item}", item: ItemId);
operation_error!(ValidateAnswersError(AnswerFailure), "check the answers to question {item}", item: ItemId);
operation_error!(ResolveCollectionsError(ContentError), "resolve the collections of item {item}", item: ItemId);
operation_error!(ReadItemError(StorageError), "read item {item}", item: ItemId);
operation_error!(NeedsRootNoticeError(StorageError), "check notice {item} in root thread {thread}", item: ItemId, thread: ThreadId);
operation_error!(ReadScopedItemError(StorageError), "read item {item} in project {project}", item: ItemId, project: ProjectId);
operation_error!(AgentLabelsError(StorageError), "read agent labels for items {items:?}", items: Vec<ItemId>);
operation_error!(NativeIdError(StorageError), "read the engine id of item {item}", item: ItemId);
operation_error!(AgentTargetsError(StorageError), "resolve {count} agent addresses in thread {thread}", thread: ThreadId, count: usize);
operation_error!(AgentByAddressError(StorageError), "find the agent thread {thread}'s engine calls {address}", thread: ThreadId, address: String);
operation_error!(ItemByNativeError(StorageError), "find item {native:?} of thread {thread}", thread: ThreadId, native: String);
operation_error!(ItemsPageError(StorageError), "page the items of thread {thread}", thread: ThreadId);
operation_error!(ItemContextError(StorageError), "read the transcript around item {item}", item: ItemId);
operation_error!(AgentPageError(StorageError), "page agent {agent} in thread {thread}", agent: ItemId, thread: ThreadId);
operation_error!(TranscriptPageError(StorageError), "page the transcript of thread {thread}", thread: ThreadId);
operation_error!(TranscriptRowsError(StorageError), "page the transcript rows of thread {thread}", thread: ThreadId);
operation_error!(WorkPageError(StorageError), "page the work of thread {thread}", thread: ThreadId);
operation_error!(
    AwaitingItemsError(StorageError),
    "read the items waiting on the user"
);
operation_error!(
    PendingRequestsError(StorageError),
    "read the requests waiting on the user and their thread titles"
);
operation_error!(
    TurnHoldersError(StorageError),
    "read the foreground tools holding a turn"
);
operation_error!(
    StreamSeedError(StorageError),
    "seed the event stream's active state"
);
operation_error!(
    PendingThreadsError(StorageError),
    "read the threads with pending input"
);
operation_error!(RunnableInputError(StorageError), "read whether thread {thread} has runnable input", thread: ThreadId);
operation_error!(PendingInputsError(StorageError), "read the pending inputs of thread {thread}", thread: ThreadId);

#[derive(Debug, thiserror::Error)]
pub enum PendingTurnError {
    #[error("read the pending turn of thread {thread}")]
    Read {
        thread: ThreadId,
        #[source]
        source: Box<StorageError>,
    },
    #[error(transparent)]
    Restore(#[from] RestoreInputsError),
}

#[derive(Debug)]
pub enum PendingTurn {
    Idle,
    ThreadGone,
    Messages {
        thread: Box<Thread>,
        inputs: PendingInputs,
    },
    Continue {
        thread: Box<Thread>,
        reason: artisan_api::Continuation,
    },
}

enum TurnRead {
    Restore,
    Observed(PendingTurn),
}

fn pending_turn(
    conn: &rusqlite::Connection,
    id: &ThreadId,
    blobs: &std::path::Path,
    continuation: Option<artisan_api::Continuation>,
) -> Result<PendingTurn, StorageError> {
    let inputs = read::pending_inputs(conn, id, blobs)?;
    let continuation = continuation.filter(|_| inputs.items.is_empty());
    if inputs.items.is_empty() && continuation.is_none() {
        return Ok(PendingTurn::Idle);
    }
    let Some(thread) = read::thread(conn, id)? else {
        return Ok(PendingTurn::ThreadGone);
    };
    let thread = Box::new(thread);
    Ok(match continuation {
        Some(reason) => PendingTurn::Continue { thread, reason },
        None => PendingTurn::Messages { thread, inputs },
    })
}

impl Store {
    pub async fn upsert_item(&self, new: NewItem) -> Result<Item, UpsertItemError> {
        self.upsert_with(new, saved_item).await
    }

    pub async fn record_engine_item(&self, new: NewItem) -> Result<ItemStatus, UpsertItemError> {
        self.upsert_with(new, |saved| ItemStatus {
            status: saved.status,
            is_agent: matches!(saved.kind, ItemKind::Agent { .. }),
        })
        .await
    }

    async fn upsert_with<T: Send + 'static>(
        &self,
        new: NewItem,
        result: fn(Cow<'_, Item>) -> T,
    ) -> Result<T, UpsertItemError> {
        let (item, thread) = (new.id.clone(), new.thread_id.clone());
        let bytes = crate::encoded::len(&new.kind);
        self.write_carrying(bytes, move |tx| tx.upsert_with(new, result))
            .await
            .map_err(|cause| UpsertItemError {
                item,
                thread,
                cause: Box::new(cause),
            })
    }

    pub async fn reopen_agent(
        &self,
        id: &ItemId,
        run: &RunId,
    ) -> Result<Option<Item>, ReopenAgentError> {
        let (item, reopened_in) = (id.clone(), run.clone());
        let (id, run) = (id.clone(), run.clone());
        self.write(move |tx| {
            let Some(old) = read::item(tx, &id)? else {
                return Ok(None);
            };
            if !matches!(old.kind, ItemKind::Agent { .. }) || !old.status.is_terminal() {
                return Ok(Some(old));
            }
            let item = Item {
                run_id: old.run_id.clone().or(Some(run)),
                status: Status::Running,
                ..old.clone()
            };
            tx.save_item(item, Some(old)).map(Some)
        })
        .await
        .map_err(|cause| ReopenAgentError {
            item,
            run: reopened_in,
            cause: Box::new(cause),
        })
    }

    pub async fn insert_user_message(
        &self,
        new: NewItem,
    ) -> Result<(Item, bool), InsertMessageError> {
        let blob_dir = self.inner.blob_dir.clone();
        let (item, thread) = (new.id.clone(), new.thread_id.clone());
        let bytes = crate::encoded::len(&new.kind);
        self.write_carrying(bytes, move |tx| tx.insert_input(new, &blob_dir))
            .await
            .map_err(|cause| InsertMessageError {
                item,
                thread,
                cause: Box::new(cause),
            })
    }

    pub async fn send_message(
        &self,
        thread_id: ThreadId,
        message: SendMessage,
        acceptance: Acceptance,
    ) -> Result<(Item, bool, EngineId), SendMessageError> {
        let blob_dir = self.inner.blob_dir.clone();
        let (item, thread) = (message.id.clone(), thread_id.clone());
        let bytes = crate::encoded::len(&message);
        self.write_carrying(bytes, move |tx| {
            tx.send_message(thread_id, message, acceptance, &blob_dir)
        })
        .await
        .map_err(|cause| SendMessageError {
            item,
            thread,
            cause: Box::new(cause),
        })
    }

    pub async fn settle_agent(
        &self,
        agent: Option<NewItem>,
        report: crate::AgentReport,
    ) -> Result<Option<(Item, EngineId)>, SettleAgentError> {
        let blob_dir = self.inner.blob_dir.clone();
        let parent = report.thread.clone();
        let bytes = agent
            .as_ref()
            .map_or(0, |agent| crate::encoded::len(&agent.kind))
            .saturating_add(crate::encoded::len(&report.message));
        self.write_carrying(bytes, move |tx| {
            let muted = read::thread(tx, &report.thread)?
                .is_some_and(|parent| parent.archived || parent.settled_seq >= parent.activity_seq);
            let checked = if report.thread.is_daemon()
                && let Some(id) = &report.acceptance.from_agent
            {
                let source = read::item(tx, id)?;
                if source.as_ref().is_none_or(|item| item.status.is_terminal()) {
                    return Ok(None);
                }
                source
            } else {
                None
            };
            if let Some(agent) = agent {
                tx.update_agent(agent, checked)?;
            }
            if muted {
                return Ok(None);
            }
            let crate::AgentReport {
                thread,
                message,
                acceptance,
            } = report;
            let (item, _, engine) = tx.send_message(thread, message, acceptance, &blob_dir)?;
            Ok(Some((item, engine)))
        })
        .await
        .map_err(|cause| SettleAgentError {
            thread: parent,
            cause: Box::new(cause),
        })
    }

    pub async fn ask_parent(
        &self,
        report: crate::AgentReport,
    ) -> Result<ParentAsked, AskParentError> {
        let blob_dir = self.inner.blob_dir.clone();
        let parent = report.thread.clone();
        let bytes = crate::encoded::len(&report.message);
        self.write_carrying(bytes, move |tx| {
            if read::thread(tx, &report.thread)?.is_none_or(|parent| parent.archived) {
                return Ok(ParentAsked::Archived);
            }
            let crate::AgentReport {
                thread,
                message,
                acceptance,
            } = report;
            let known = read::item(tx, &message.id)?.is_some();
            if known {
                return Ok(ParentAsked::Before);
            }
            let (item, _, engine) = tx.send_message(thread, message, acceptance, &blob_dir)?;
            Ok(ParentAsked::Now(Box::new(item), engine))
        })
        .await
        .map_err(|cause| AskParentError {
            thread: parent,
            cause: Box::new(cause),
        })
    }

    pub async fn open_questions(
        &self,
        thread: &ThreadId,
    ) -> Result<Vec<artisan_api::AgentQuestion>, OpenQuestionsError> {
        let child = thread.clone();
        self.read(move |conn| {
            let mut open = Vec::new();
            for item in read::open_questions(conn, &child)? {
                open.extend(read::open_question(conn, item)?);
            }
            Ok(open)
        })
        .await
        .map_err(|cause| OpenQuestionsError {
            thread: thread.clone(),
            cause: Box::new(cause),
        })
    }

    pub async fn close_questions(
        &self,
        thread: &ThreadId,
    ) -> Result<Vec<artisan_api::AgentQuestion>, CloseQuestionsError> {
        let child = thread.clone();
        self.write(move |tx| {
            let mut closed = Vec::new();
            for old in read::open_questions(tx, &child)? {
                closed.extend(read::open_question(tx, old.clone())?);
                let item = Item {
                    status: Status::Cancelled,
                    ..old.clone()
                };
                tx.save_item(item, Some(old))?;
            }
            Ok(closed)
        })
        .await
        .map_err(|cause| CloseQuestionsError {
            thread: thread.clone(),
            cause: Box::new(cause),
        })
    }

    pub async fn check_agent_capacity(&self, parent: &ThreadId) -> Result<(), SpawnFailure> {
        let parent = parent.clone();
        self.read(move |conn| check_capacity(conn, &parent)).await
    }

    pub async fn spawn_agent(
        &self,
        agent: NewItem,
        child: CreateThread,
        prompt: SendMessage,
        acceptance: Acceptance,
    ) -> Result<(Item, Thread, Item), SpawnAgentError> {
        let blob_dir = self.inner.blob_dir.clone();
        let (agent_id, parent) = (agent.id.clone(), agent.thread_id.clone());
        let bytes = crate::encoded::len(&agent.kind)
            .saturating_add(crate::encoded::len(&child))
            .saturating_add(crate::encoded::len(&prompt));
        self.write_carrying(bytes, move |tx| {
            let daemon = agent.thread_id.is_daemon();
            if daemon {
                if read::item(tx, &agent.id)?.is_some() {
                    return Err(SpawnFailure::Accepted { agent: agent.id });
                }
                check_daemon_capacity(tx, &child.project_id, &agent.thread_id, &agent.id)?;
            }
            check_capacity(tx, &agent.thread_id)?;
            let agent = if daemon {
                let mut fresh = agent;
                let native_id = fresh.native_id.take();
                tx.apply_item(fresh, None, native_id.as_deref())?
            } else {
                tx.upsert_item(agent)?
            };
            let child = tx.create_thread(child, Some(&agent))?;
            let (prompt, _, _) =
                tx.send_message(child.id.clone(), prompt, acceptance, &blob_dir)?;
            Ok((agent, child, prompt))
        })
        .await
        .map_err(|cause| SpawnAgentError {
            agent: agent_id,
            thread: parent,
            cause: Box::new(cause),
        })
    }

    pub async fn accept_inputs(
        &self,
        thread: ThreadId,
        run: RunId,
        ids: Vec<ItemId>,
        delivered: crate::Delivered,
    ) -> Result<(), AcceptInputsError> {
        if ids.is_empty() {
            return Ok(());
        }
        let (accepting, into) = (thread.clone(), run.clone());
        self.write(move |tx| {
            for id in ids {
                let prior = Prior::for_revision(tx, &id, |old| {
                    if old.thread_id != thread {
                        return Err(WriteFailure::ItemMoved {
                            item: id.clone(),
                            stored: old.thread_id.clone(),
                            requested: thread.clone(),
                        });
                    }
                    if !matches!(old.kind, ItemKind::UserMessage { .. }) {
                        return Err(WriteFailure::NotAnInput { item: id.clone() });
                    }
                    Ok(matches!(old.status, Status::Running | Status::Cancelled))
                })?;
                if let Some(prior) = prior {
                    let mut item = prior.item.clone();
                    if let ItemKind::UserMessage { steer, .. } = &mut item.kind {
                        *steer = delivered == crate::Delivered::Steer;
                    }
                    item.run_id = Some(run.clone());
                    item.status = Status::Done;
                    tx.save_revision(item, prior)?;
                }
            }
            Ok(())
        })
        .await
        .map_err(|cause| AcceptInputsError {
            thread: accepting,
            run: into,
            cause: Box::new(cause),
        })
    }

    pub async fn set_item_status(
        &self,
        id: ItemId,
        status: Status,
    ) -> Result<Option<ItemStatus>, SetItemStatusError> {
        let item = id.clone();
        self.write(move |tx| {
            let Some(old) = read::item(tx, &id)? else {
                return Ok(None);
            };
            let status = old.next_status(status);
            let is_agent = matches!(old.kind, ItemKind::Agent { .. });
            tx.save_status(Prior::unplaced(old), status)?;
            Ok(Some(ItemStatus { status, is_agent }))
        })
        .await
        .map_err(|cause| SetItemStatusError {
            item,
            cause: Box::new(cause),
        })
    }

    pub async fn supersede_reply(
        &self,
        thread_id: &ThreadId,
        native_id: &str,
    ) -> Result<bool, SupersedeReplyError> {
        let (thread, native) = (thread_id.clone(), native_id.to_owned());
        self.write(move |tx| {
            let Some(old) = read::item_by_native(tx, &thread, None, &native)? else {
                return Ok(false);
            };
            let mut item = old.clone();
            if let ItemKind::AssistantMessage { phase, .. } = &mut item.kind {
                *phase = Phase::Commentary;
                tx.save_revision(item, Prior::unplaced(old))?;
            }
            Ok(true)
        })
        .await
        .map_err(|cause| SupersedeReplyError {
            thread: thread_id.clone(),
            native: native_id.to_owned(),
            cause: Box::new(cause),
        })
    }

    pub async fn request_continue(&self, thread: ThreadId) -> Result<(), RequestContinueError> {
        let asked = thread.clone();
        self.write(move |tx| tx.request_continue(&thread, artisan_api::Continuation::Requested))
            .await
            .map_err(|cause| RequestContinueError {
                thread: asked,
                cause: Box::new(cause),
            })
    }

    pub async fn request_wake(&self, thread: ThreadId) -> Result<(), RequestContinueError> {
        let asked = thread.clone();
        self.write(move |tx| {
            if read::thread(tx, &thread)?
                .is_some_and(|saved| !saved.archived && saved.settled_seq < saved.activity_seq)
            {
                tx.request_continue(&thread, artisan_api::Continuation::Background)?;
            }
            Ok(())
        })
        .await
        .map_err(|cause| RequestContinueError {
            thread: asked,
            cause: Box::new(cause),
        })
    }

    pub async fn carried_items(
        &self,
        thread: &ThreadId,
    ) -> Result<Vec<read::Carried>, CarriedItemsError> {
        let asked = thread.clone();
        self.read(move |conn| read::carried(conn, &asked))
            .await
            .map_err(|cause| CarriedItemsError {
                thread: thread.clone(),
                cause: Box::new(cause),
            })
    }

    pub async fn settle_carried(
        &self,
        thread: ThreadId,
        carried: Vec<String>,
        settled: Vec<(String, Status)>,
    ) -> Result<usize, SettleCarriedError> {
        let asked = thread.clone();
        self.write(move |tx| tx.settle_carried(&thread, &carried, &settled))
            .await
            .map_err(|cause| SettleCarriedError {
                thread: asked,
                cause: Box::new(cause),
            })
    }

    pub async fn continue_request(
        &self,
        thread: &ThreadId,
    ) -> Result<Option<artisan_api::Continuation>, ReadContinueError> {
        let asked = thread.clone();
        self.read(move |conn| read::continue_request(conn, &asked))
            .await
            .map_err(|cause| ReadContinueError {
                thread: thread.clone(),
                cause: Box::new(cause),
            })
    }

    pub async fn begin_run(&self, run: Run) -> Result<Run, BeginRunError> {
        self.begin_run_for_account(run, None).await
    }

    pub async fn begin_run_for_account(
        &self,
        run: Run,
        account: Option<String>,
    ) -> Result<Run, BeginRunError> {
        let (id, thread) = (run.id.clone(), run.thread_id.clone());
        self.write(move |tx| tx.begin_run(run, account))
            .await
            .map_err(|cause| BeginRunError {
                run: id,
                thread,
                cause: Box::new(cause),
            })
    }

    pub async fn claim_run(
        &self,
        run: Run,
        account: Option<String>,
    ) -> Result<Option<Run>, BeginRunError> {
        let (id, thread) = (run.id.clone(), run.thread_id.clone());
        self.write(move |tx| {
            let pending = match run.continuation {
                Some(reason) => read::continue_request(tx, &run.thread_id)? == Some(reason),
                None => tx
                    .prepare_cached(include_str!("sql/pending/observed_input.sql"))
                    .at("pending/observed_input.sql")?
                    .query_row(params![run.thread_id.as_str(), run.input_cutoff], |row| {
                        row.get(0)
                    })
                    .at("pending/observed_input.sql")?,
            };
            if !pending {
                return Ok(None);
            }
            tx.begin_run(run, account).map(Some)
        })
        .await
        .map_err(|cause| BeginRunError {
            run: id,
            thread,
            cause: Box::new(cause),
        })
    }

    pub async fn take_continue(
        &self,
        thread: ThreadId,
    ) -> Result<Option<artisan_api::Continuation>, TakeContinueError> {
        let taken = thread.clone();
        self.write(move |tx| tx.take_continue(&thread).map(|(reason, _)| reason))
            .await
            .map_err(|cause| TakeContinueError {
                thread: taken,
                cause: Box::new(cause),
            })
    }

    pub async fn cancel_restart(
        &self,
        thread: ThreadId,
        run: RunId,
        due_at: artisan_api::Timestamp,
    ) -> Result<bool, UnparkError> {
        let unparked = thread.clone();
        self.write(move |tx| {
            if let Some(saved) = read::thread(tx, &thread)?
                && saved.parked_until == Some(due_at)
                && read::latest_run(tx, &thread)?.is_some_and(|latest| latest.id == run)
            {
                tx.unpark_saved(&thread, Some(saved))
            } else {
                Ok(false)
            }
        })
        .await
        .map_err(|cause| UnparkError {
            thread: unparked,
            cause: Box::new(cause),
        })
    }

    pub async fn unpark(&self, thread: ThreadId) -> Result<bool, UnparkError> {
        let unparked = thread.clone();
        self.write(move |tx| tx.unpark(&thread))
            .await
            .map_err(|cause| UnparkError {
                thread: unparked,
                cause: Box::new(cause),
            })
    }

    pub async fn continuation_chain(
        &self,
        thread: ThreadId,
        continuation: artisan_api::Continuation,
        limit: usize,
    ) -> Result<usize, ContinuationChainError> {
        let counted = thread.clone();
        self.write(move |tx| tx.continuation_chain(&thread, continuation, limit))
            .await
            .map_err(|cause| ContinuationChainError {
                thread: counted,
                cause: Box::new(cause),
            })
    }

    pub async fn next_parked(&self) -> Result<Option<artisan_api::Timestamp>, NextParkedError> {
        self.read(|conn| {
            conn.prepare_cached(include_str!("sql/continues/next_due.sql"))
                .at("continues/next_due.sql")?
                .query_row([], |row| row.get(0))
                .at("continues/next_due.sql")
        })
        .await
        .map_err(|cause| NextParkedError {
            cause: Box::new(cause),
        })
    }

    pub async fn continue_pending(&self, thread: &ThreadId) -> Result<bool, ContinuePendingError> {
        let asked = thread.clone();
        self.read(move |conn| read::continue_pending(conn, &asked))
            .await
            .map_err(|cause| ContinuePendingError {
                thread: thread.clone(),
                cause: Box::new(cause),
            })
    }

    pub async fn cancelled_work_kinds(
        &self,
        run: &RunId,
    ) -> Result<Vec<ItemKind>, CancelledItemsError> {
        #[derive(serde::Deserialize)]
        struct Work {
            kind: ItemKind,
        }

        let stopped = run.clone();
        self.read(move |conn| {
            read::many::<Work>(
                conn,
                "items/cancelled.sql",
                include_str!("sql/items/cancelled.sql"),
                [stopped.as_str()],
            )
        })
        .await
        .map(|items| items.into_iter().map(|item| item.kind).collect())
        .map_err(|cause| CancelledItemsError {
            run: run.clone(),
            cause: Box::new(cause),
        })
    }

    pub async fn restore_undelivered_inputs(
        &self,
        thread: ThreadId,
    ) -> Result<usize, RestoreInputsError> {
        let restored = thread.clone();
        self.write(move |tx| {
            if read::continue_request(tx, &thread)? != Some(artisan_api::Continuation::Requested) {
                return Ok(0);
            }
            let inputs = Prior::batch(
                tx,
                "pending/undelivered_inputs.sql",
                include_str!("sql/pending/undelivered_inputs.sql"),
                params![thread.as_str()],
            )?;
            let count = inputs.len();
            let mut activity = None;
            for old in inputs {
                activity = Some(tx.save_status(old, Status::Running)?);
            }
            if let Some(seq) = activity {
                tx.mark_activity(&thread, seq)?;
            }
            Ok(count)
        })
        .await
        .map_err(|cause| RestoreInputsError {
            thread: restored,
            cause: Box::new(cause),
        })
    }

    pub async fn cancel_pending_inputs(
        &self,
        thread: ThreadId,
        through: Seq,
    ) -> Result<(), CancelInputsError> {
        let cancelled = thread.clone();
        self.write(move |tx| {
            let (_, current) = tx.take_continue(&thread)?;
            if let Some(seq) = tx.cancel_inputs(&thread, through)? {
                let saved = current.ok_or(WriteFailure::ThreadNotFound { thread })?;
                tx.advance_activity(saved, seq)?;
            }
            Ok(())
        })
        .await
        .map_err(|cause| CancelInputsError {
            thread: cancelled,
            through,
            cause: Box::new(cause),
        })
    }

    pub async fn settle_run(
        &self,
        settlement: crate::Settlement,
    ) -> Result<(Run, bool), SettleRunError> {
        let crate::Settlement {
            run,
            open,
            attempted,
            park,
            note,
            background_work,
        } = settlement;
        let (id, thread) = (run.id.clone(), run.thread_id.clone());
        self.write(move |tx| {
            if let Some(note) = note {
                tx.upsert_item(note)?;
            }
            let status = if run.status() == RunStatus::Done {
                Status::Done
            } else {
                Status::Cancelled
            };
            for id in open {
                let prior = Prior::for_revision(tx, &id, |old| {
                    if old.status.is_terminal() {
                        return Ok(false);
                    }
                    if old.thread_id != run.thread_id {
                        return Err(WriteFailure::ItemMoved {
                            item: id.clone(),
                            stored: old.thread_id.clone(),
                            requested: run.thread_id.clone(),
                        });
                    }
                    let leave_question_open = run.status() != RunStatus::Cancelled
                        && old.status == Status::AwaitingUser
                        && matches!(
                            old.kind,
                            ItemKind::Question {
                                blocking: false,
                                ..
                            }
                        );
                    Ok(!leave_question_open)
                })?;
                if let Some(prior) = prior {
                    let next = if prior.item.status == Status::AwaitingUser {
                        Status::Cancelled
                    } else {
                        status
                    };
                    tx.save_status(prior, next)?;
                }
            }
            let current = tx.settle_thread(&run, background_work, park, &attempted)?;
            let parked = run.status() == RunStatus::Failed
                && current
                    .as_ref()
                    .is_some_and(|thread| thread.parked_until.is_some());
            let undelivered = match run.status() {
                RunStatus::Failed | RunStatus::Refused if !parked => Some(Status::Failed),
                RunStatus::Cancelled => Some(Status::Cancelled),
                RunStatus::Failed
                | RunStatus::Refused
                | RunStatus::Running
                | RunStatus::Done
                | RunStatus::Interrupted => None,
            };
            if let Some(undelivered) = undelivered {
                for id in attempted {
                    if let Some(prior) = Prior::for_revision(tx, &id, |old| {
                        Ok(old.status == Status::Running
                            && matches!(old.kind, ItemKind::UserMessage { .. }))
                    })? {
                        tx.save_status(prior, undelivered)?;
                    }
                }
            }
            let run = tx.settle_run(run, current)?;
            if run.status() == RunStatus::Done {
                tx.deliver_next_queued(&run.thread_id)?;
            }
            Ok((run, parked))
        })
        .await
        .map_err(|cause| SettleRunError {
            run: id,
            thread,
            cause: Box::new(cause),
        })
    }

    pub async fn answer_question(
        &self,
        id: ItemId,
        answers: Vec<Option<artisan_api::QuestionAnswer>>,
    ) -> Result<Item, AnswerQuestionError> {
        let blob_dir = self.inner.blob_dir.clone();
        let item = id.clone();
        let bytes = crate::encoded::len(&answers);
        self.write_carrying(bytes, move |tx| answer(tx, &id, answers, &blob_dir))
            .await
            .map_err(|cause| AnswerQuestionError {
                item,
                cause: Box::new(cause),
            })
    }

    pub async fn validate_question_answers(
        &self,
        id: &ItemId,
        answers: Vec<Option<artisan_api::QuestionAnswer>>,
    ) -> Result<Vec<Option<artisan_api::QuestionAnswer>>, ValidateAnswersError> {
        let question = id.clone();
        self.read(move |conn| {
            let item = read::item(conn, &question)?.ok_or(AnswerFailure::NotFound)?;
            let ItemKind::Question { questions, .. } = item.kind else {
                return Err(AnswerRefused::NotAQuestion { item: question }.into());
            };
            collection::validate_answers(conn, &questions, &answers)?;
            Ok(answers)
        })
        .await
        .map_err(|cause| ValidateAnswersError {
            item: id.clone(),
            cause: Box::new(cause),
        })
    }

    pub async fn resolve_item_collections(
        &self,
        mut item: Item,
    ) -> Result<Item, ResolveCollectionsError> {
        let mut stored = false;
        let Ok(()) = item.kind.try_visit_collection_sources(|_| {
            stored = true;
            Ok::<_, std::convert::Infallible>(())
        });
        if !stored {
            return Ok(item);
        }
        let id = item.id.clone();
        self.read(move |conn| {
            collection::hydrate_item(conn, &mut item.kind)?;
            Ok(item)
        })
        .await
        .map_err(|cause| ResolveCollectionsError {
            item: id,
            cause: Box::new(cause),
        })
    }

    pub async fn item(&self, id: &ItemId) -> Result<Option<Item>, ReadItemError> {
        let item = id.clone();
        self.read(move |conn| read::item(conn, &item))
            .await
            .map_err(|cause| ReadItemError {
                item: id.clone(),
                cause: Box::new(cause),
            })
    }

    pub async fn needs_root_notice(
        &self,
        thread: &ThreadId,
        item: &ItemId,
    ) -> Result<bool, NeedsRootNoticeError> {
        let ids = (thread.clone(), item.clone());
        self.read(move |conn| {
            let (thread, item) = ids;
            conn.prepare_cached(include_str!("sql/items/needs_root_notice.sql"))
                .at("items/needs_root_notice.sql")?
                .query_row(params![thread.as_str(), item.as_str()], |row| row.get(0))
                .at("items/needs_root_notice.sql")
        })
        .await
        .map_err(|cause| NeedsRootNoticeError {
            item: item.clone(),
            thread: thread.clone(),
            cause: Box::new(cause),
        })
    }

    pub async fn item_in_project(
        &self,
        id: &ItemId,
        project: &ProjectId,
    ) -> Result<Option<Item>, ReadScopedItemError> {
        let item = id.clone();
        let scope = project.clone();
        self.read(move |conn| read::item_in_project(conn, &item, &scope))
            .await
            .map_err(|cause| ReadScopedItemError {
                item: id.clone(),
                project: project.clone(),
                cause: Box::new(cause),
            })
    }

    pub async fn agent_labels(
        &self,
        ids: &[ItemId],
    ) -> Result<HashMap<ItemId, String>, AgentLabelsError> {
        let failure = |cause| AgentLabelsError {
            items: ids.to_vec(),
            cause: Box::new(cause),
        };
        let requested = read::to_body(ids).map_err(failure)?;
        self.read(move |conn| {
            let step = "items/by_ids.sql";
            let mut statement = conn
                .prepare_cached(include_str!("sql/items/by_ids.sql"))
                .at(step)?;
            let mut rows = statement.query([requested]).at(step)?;
            let mut labels = HashMap::new();
            while let Some(row) = rows.next().at(step)? {
                let item = read::item_row(row).at(step)?;
                if let Some(label) = item.agent_label() {
                    labels.insert(item.id, label);
                }
            }
            Ok(labels)
        })
        .await
        .map_err(failure)
    }

    pub async fn native_id(&self, id: &ItemId) -> Result<Option<String>, NativeIdError> {
        let item = id.clone();
        self.read(move |conn| {
            conn.prepare_cached(include_str!("sql/items/native_id.sql"))
                .at("items/native_id.sql")?
                .query_row([item.as_str()], |row| row.get::<_, Option<String>>(0))
                .optional()
                .map(Option::flatten)
                .at("items/native_id.sql")
        })
        .await
        .map_err(|cause| NativeIdError {
            item: id.clone(),
            cause: Box::new(cause),
        })
    }

    pub async fn agent_targets(
        &self,
        thread: &ThreadId,
        addresses: &[String],
    ) -> Result<Vec<ItemId>, AgentTargetsError> {
        if addresses.is_empty() {
            return Ok(Vec::new());
        }
        let failure = |cause| AgentTargetsError {
            thread: thread.clone(),
            count: addresses.len(),
            cause: Box::new(cause),
        };
        let id = thread.clone();
        let wanted = addresses.iter().collect::<std::collections::HashSet<_>>();
        let count = wanted.len();
        let requested = read::to_body(&wanted).map_err(failure)?;
        let found = self
            .read(move |conn| {
                let step = "items/agent_targets.sql";
                let mut query = conn
                    .prepare_cached(include_str!("sql/items/agent_targets.sql"))
                    .at(step)?;
                let mut rows = query.query([id.as_str(), &requested]).at(step)?;
                let mut found = HashMap::new();
                while let Some(row) = rows.next().at(step)? {
                    let address: String = row.get(1).at(step)?;
                    if let std::collections::hash_map::Entry::Vacant(entry) = found.entry(address) {
                        entry.insert(ItemId(row.get(0).at(step)?));
                        if found.len() == count {
                            break;
                        }
                    }
                }
                Ok(found)
            })
            .await
            .map_err(failure)?;
        Ok(addresses
            .iter()
            .filter_map(|address| found.get(address).cloned())
            .collect())
    }

    pub async fn agent_by_address(
        &self,
        thread_id: &ThreadId,
        address: &str,
    ) -> Result<Option<ItemId>, AgentByAddressError> {
        let (thread, called) = (thread_id.clone(), address.to_owned());
        self.read(move |conn| read::agent_by_address(conn, &thread, &called))
            .await
            .map_err(|cause| AgentByAddressError {
                thread: thread_id.clone(),
                address: address.to_owned(),
                cause: Box::new(cause),
            })
    }

    pub async fn item_by_native(
        &self,
        thread_id: &ThreadId,
        run: Option<&RunId>,
        native_id: &str,
    ) -> Result<Option<Item>, ItemByNativeError> {
        let (thread, run, native) = (thread_id.clone(), run.cloned(), native_id.to_owned());
        self.read(move |conn| read::item_by_native(conn, &thread, run.as_ref(), &native))
            .await
            .map_err(|cause| ItemByNativeError {
                thread: thread_id.clone(),
                native: native_id.to_owned(),
                cause: Box::new(cause),
            })
    }

    pub async fn items_page(
        &self,
        thread_id: &ThreadId,
        query: ItemsQuery,
    ) -> Result<ItemsPage, ItemsPageError> {
        let thread = thread_id.clone();
        self.read(move |conn| read::items_page(conn, &thread, &query))
            .await
            .map_err(|cause| ItemsPageError {
                thread: thread_id.clone(),
                cause: Box::new(cause),
            })
    }

    pub async fn transcript_page(
        &self,
        thread_id: &ThreadId,
        parent: Option<&ItemId>,
        query: ItemsQuery,
    ) -> Result<ItemsPage, TranscriptPageError> {
        let parent = parent.cloned();
        self.read_transcript(thread_id, move |conn, thread| {
            read::scoped_items_page(conn, thread, &query, parent.as_ref())?.with_runs(conn)
        })
        .await
    }

    pub async fn transcript_items(
        &self,
        thread_id: &ThreadId,
        parent: Option<&ItemId>,
        query: ItemsQuery,
    ) -> Result<read::TranscriptItems, TranscriptPageError> {
        let parent = parent.cloned();
        self.read_transcript(thread_id, move |conn, thread| {
            read::scoped_items_page(conn, thread, &query, parent.as_ref())
        })
        .await
    }

    pub async fn item_context(
        &self,
        item: &ItemId,
        thread: Option<&ThreadId>,
        before: u32,
        after: u32,
    ) -> Result<read::ItemContext, ItemContextError> {
        let id = item.clone();
        let thread = thread.cloned();
        self.read(move |conn| {
            let snapshot =
                rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Deferred)
                    .at("begin a read snapshot")?;
            let context = read::item_context(&snapshot, &id, thread.as_ref(), before, after)?;
            snapshot.commit().at("finish the item context snapshot")?;
            Ok(context)
        })
        .await
        .map_err(|cause| ItemContextError {
            item: item.clone(),
            cause: Box::new(cause),
        })
    }

    pub async fn thread_transcript(
        &self,
        thread_id: &ThreadId,
        query: ItemsQuery,
    ) -> Result<Option<(Thread, read::TranscriptItems)>, TranscriptPageError> {
        self.read_transcript(thread_id, move |conn, thread| {
            read::thread_transcript(conn, thread, &query)
        })
        .await
    }

    async fn read_transcript<T: Send + 'static>(
        &self,
        thread_id: &ThreadId,
        load: impl FnOnce(&rusqlite::Connection, &ThreadId) -> Result<T, StorageError> + Send + 'static,
    ) -> Result<T, TranscriptPageError> {
        let thread = thread_id.clone();
        self.read(move |conn| {
            let snapshot =
                rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Deferred)
                    .at("begin a read snapshot")?;
            let page = load(&snapshot, &thread)?;
            snapshot.commit().at("finish an items read snapshot")?;
            Ok(page)
        })
        .await
        .map_err(|cause| TranscriptPageError {
            thread: thread_id.clone(),
            cause: Box::new(cause),
        })
    }

    pub async fn refresh_transcript(
        &self,
        thread_id: &ThreadId,
        limit: Option<u32>,
        view: Option<RowsView>,
        since: Seq,
    ) -> Result<TranscriptRefresh, TranscriptRowsError> {
        let thread = thread_id.clone();
        self.read(move |conn| {
            if i64::try_from(since).is_ok() && transcript_unchanged(conn, &thread, since)? {
                return Ok(TranscriptRefresh::Unchanged);
            }
            let query = ItemsQuery {
                limit,
                before: None,
                after: None,
            };
            match view {
                None => read::transcript_page(conn, &thread, &query).map(TranscriptRefresh::Items),
                Some(view) => {
                    read::rows_page(conn, &thread, read::RowsOf::Transcript, &query, view)
                        .map(TranscriptRefresh::Rows)
                }
            }
        })
        .await
        .map_err(|cause| TranscriptRowsError {
            thread: thread_id.clone(),
            cause: Box::new(cause),
        })
    }

    pub async fn transcript_unchanged(
        &self,
        thread_id: &ThreadId,
        since: Seq,
    ) -> Result<bool, TranscriptRowsError> {
        if i64::try_from(since).is_err() {
            return Ok(false);
        }
        let thread = thread_id.clone();
        self.read(move |conn| transcript_unchanged(conn, &thread, since))
            .await
            .map_err(|cause| TranscriptRowsError {
                thread: thread_id.clone(),
                cause: Box::new(cause),
            })
    }

    pub async fn transcript_rows(
        &self,
        thread_id: &ThreadId,
        query: ItemsQuery,
    ) -> Result<ItemsPage, TranscriptRowsError> {
        let thread = thread_id.clone();
        self.read(move |conn| read::transcript_page(conn, &thread, &query))
            .await
            .map_err(|cause| TranscriptRowsError {
                thread: thread_id.clone(),
                cause: Box::new(cause),
            })
    }

    pub async fn transcript_row_page(
        &self,
        thread_id: &ThreadId,
        query: ItemsQuery,
        view: RowsView,
    ) -> Result<RowsPage, TranscriptRowsError> {
        let thread = thread_id.clone();
        self.read(move |conn| {
            read::rows_page(conn, &thread, read::RowsOf::Transcript, &query, view)
        })
        .await
        .map_err(|cause| TranscriptRowsError {
            thread: thread_id.clone(),
            cause: Box::new(cause),
        })
    }

    pub async fn work_row_page(
        &self,
        thread_id: &ThreadId,
        query: ItemsQuery,
        view: RowsView,
    ) -> Result<RowsPage, WorkPageError> {
        let thread = thread_id.clone();
        self.read(move |conn| read::rows_page(conn, &thread, read::RowsOf::Work, &query, view))
            .await
            .map_err(|cause| WorkPageError {
                thread: thread_id.clone(),
                cause: Box::new(cause),
            })
    }

    pub async fn agent_page(
        &self,
        thread: &ThreadId,
        agent: &ItemId,
        query: ItemsQuery,
        view: Option<RowsView>,
    ) -> Result<read::AgentPage, AgentPageError> {
        let id = agent.clone();
        self.read_transcript(thread, move |conn, thread| {
            read::agent_page(conn, thread, &id, &query, view)
        })
        .await
        .map_err(|error| AgentPageError {
            agent: agent.clone(),
            thread: error.thread,
            cause: error.cause,
        })
    }

    pub async fn agent_row_page(
        &self,
        thread_id: &ThreadId,
        agent: &ItemId,
        query: ItemsQuery,
        view: RowsView,
    ) -> Result<RowsPage, TranscriptPageError> {
        let (thread, agent) = (thread_id.clone(), agent.clone());
        self.read(move |conn| {
            read::rows_page(conn, &thread, read::RowsOf::Agent(&agent), &query, view)
        })
        .await
        .map_err(|cause| TranscriptPageError {
            thread: thread_id.clone(),
            cause: Box::new(cause),
        })
    }

    pub async fn work_page(
        &self,
        thread_id: &ThreadId,
        query: ItemsQuery,
    ) -> Result<ItemsPage, WorkPageError> {
        let thread = thread_id.clone();
        self.read(move |conn| read::work_page(conn, &thread, &query))
            .await
            .map_err(|cause| WorkPageError {
                thread: thread_id.clone(),
                cause: Box::new(cause),
            })
    }

    pub async fn items_awaiting_user(
        &self,
    ) -> Result<Vec<artisan_api::PendingItem>, AwaitingItemsError> {
        self.read(read::items_awaiting_user)
            .await
            .map_err(|cause| AwaitingItemsError {
                cause: Box::new(cause),
            })
    }

    pub async fn pending_requests(&self) -> Result<Vec<PendingRequest>, PendingRequestsError> {
        self.read(|conn| {
            let step = "items/pending_requests.sql";
            conn.prepare_cached(include_str!("sql/items/pending_requests.sql"))
                .at(step)?
                .query_map([read::WAITING_ITEMS], |row| {
                    Ok(PendingRequest {
                        id: ItemId(row.get(0)?),
                        thread_title: row.get(1)?,
                        kind: if row.get(2)? {
                            RequestKind::Question
                        } else {
                            RequestKind::Approval
                        },
                    })
                })
                .at(step)?
                .collect::<rusqlite::Result<_>>()
                .at(step)
        })
        .await
        .map_err(|cause| PendingRequestsError {
            cause: Box::new(cause),
        })
    }

    pub async fn items_holding_the_turn(
        &self,
    ) -> Result<Vec<artisan_api::PendingItem>, TurnHoldersError> {
        self.read(read::items_holding_the_turn)
            .await
            .map_err(|cause| TurnHoldersError {
                cause: Box::new(cause),
            })
    }

    pub async fn stream_seed(&self, since: Seq) -> Result<read::StreamSeed, StreamSeedError> {
        self.read(move |conn| read::stream_seed(conn, since))
            .await
            .map_err(|cause| StreamSeedError {
                cause: Box::new(cause),
            })
    }

    pub async fn pending_threads(
        &self,
        limit: usize,
        excluded: Vec<ThreadId>,
    ) -> Result<Vec<ThreadId>, PendingThreadsError> {
        let limit = limit.min(8);
        let now = self.now();
        self.read(move |conn| read::pending_threads(conn, limit, &excluded, now))
            .await
            .map_err(|cause| PendingThreadsError {
                cause: Box::new(cause),
            })
    }

    pub async fn has_runnable_input(
        &self,
        thread_id: &ThreadId,
    ) -> Result<bool, RunnableInputError> {
        let thread = thread_id.clone();
        self.read(move |conn| read::ChildStates::new(conn).has_runnable_input(&thread))
            .await
            .map_err(|cause| RunnableInputError {
                thread: thread_id.clone(),
                cause: Box::new(cause),
            })
    }

    pub async fn pending_turn(&self, thread: &ThreadId) -> Result<PendingTurn, PendingTurnError> {
        let failed = |source| PendingTurnError::Read {
            thread: thread.clone(),
            source: Box::new(source),
        };
        let id = thread.clone();
        let blobs = self.inner.blob_dir.clone();
        let observed = self
            .read(move |conn| {
                let reason = read::continue_request(conn, &id)?;
                if reason == Some(artisan_api::Continuation::Requested) {
                    return Ok(TurnRead::Restore);
                }
                pending_turn(conn, &id, &blobs, reason).map(TurnRead::Observed)
            })
            .await
            .map_err(failed)?;
        match observed {
            TurnRead::Observed(turn) => Ok(turn),
            TurnRead::Restore => {
                self.restore_undelivered_inputs(thread.clone()).await?;
                let id = thread.clone();
                let blobs = self.inner.blob_dir.clone();
                self.read(move |conn| {
                    pending_turn(
                        conn,
                        &id,
                        &blobs,
                        Some(artisan_api::Continuation::Requested),
                    )
                })
                .await
                .map_err(failed)
            }
        }
    }

    pub async fn pending_inputs(
        &self,
        thread_id: &ThreadId,
    ) -> Result<PendingInputs, PendingInputsError> {
        let thread = thread_id.clone();
        let blob_dir = self.inner.blob_dir.clone();
        self.read(move |conn| read::pending_inputs(conn, &thread, &blob_dir))
            .await
            .map_err(|cause| PendingInputsError {
                thread: thread_id.clone(),
                cause: Box::new(cause),
            })
    }
}

fn answer(
    tx: &mut Tx<'_>,
    id: &ItemId,
    answers: Vec<Option<artisan_api::QuestionAnswer>>,
    blob_dir: &std::path::Path,
) -> Result<Item, AnswerFailure> {
    let old = read::item(tx, id)?.ok_or(AnswerFailure::NotFound)?;
    let mut item = old.clone();
    let ItemKind::Question {
        blocking: false,
        questions,
        answers: saved,
        answer_text,
    } = &mut item.kind
    else {
        return Err(AnswerRefused::EngineStopped.into());
    };
    let input_id = ItemId(format!("answer-{id}"));
    if item.status != Status::AwaitingUser {
        collection::validate_answers(tx, questions, &answers)?;
        if !item.status.is_terminal() {
            return Err(AnswerRefused::NotWaiting.into());
        }
        if !collection::answers_equal(tx, saved.as_ref(), &answers)? {
            return Err(AnswerRefused::AnsweredDifferently.into());
        }
        return read::item(tx, &input_id)?.ok_or(AnswerFailure::NotFound);
    }
    let mut display = answer_text.is_none().then(String::new);
    let mut text = String::from("Answers to the agent's questions:\n");
    collection::render_answers(tx, questions, &answers, |index, question| {
        text.push_str(&content::resolve(tx, &question.text)?);
        text.push_str("\nAnswer: ");
        let rendered = answers[index]
            .as_ref()
            .map(|answer| collection::answer_text(tx, question, answer))
            .transpose()?;
        text.push_str(rendered.as_deref().unwrap_or("Skipped"));
        text.push_str("\n\n");
        if let Some(display) = &mut display {
            collection::append_display_answer(
                display,
                questions.len(),
                index,
                rendered.as_deref(),
            )?;
        }
        Ok(())
    })?;
    if let Some(display) = display {
        *answer_text = Some(display.into());
    }
    *saved = Some(answers.into());
    item.status = Status::Done;
    let item = tx.save_item(item, Some(old))?;
    let (input, created) = tx.insert_input(
        NewItem {
            id: input_id,
            thread_id: item.thread_id,
            run_id: None,
            parent_id: None,
            native_id: None,
            status: Status::Running,
            kind: ItemKind::UserMessage {
                text: text.into(),
                images: Vec::new(),
                steer: false,
                from_agent: None,
                sender: None,
            },
        },
        blob_dir,
    )?;
    if !created {
        tx.mark_activity(&input.thread_id, input.seq)?;
    }
    Ok(input)
}

impl Tx<'_> {
    fn begin_run(&mut self, run: Run, account: Option<String>) -> Result<Run, WriteFailure> {
        let (_, current) = self.take_continue(&run.thread_id)?;
        let saved = self.upsert_run(run, current)?;
        if let Some(account) = account {
            self.prepare_cached(include_str!("sql/runs/account.sql"))
                .at("runs/account.sql")?
                .execute(params![saved.id.as_str(), account])
                .at("runs/account.sql")?;
        }
        Ok(saved)
    }

    pub(crate) fn upsert_item(&mut self, new: NewItem) -> Result<Item, WriteFailure> {
        self.upsert_with(new, saved_item)
    }

    fn upsert_with<T>(
        &mut self,
        mut new: NewItem,
        result: fn(Cow<'_, Item>) -> T,
    ) -> Result<T, WriteFailure> {
        let requested = new.native_id.take();
        let (old, native_id) = read::item_for_update(self, &new.id, requested.as_deref())?;
        self.apply_with(new, old, native_id, result)
    }

    pub(crate) fn update_agent(
        &mut self,
        update: NewItem,
        checked: Option<Item>,
    ) -> Result<Item, WriteFailure> {
        if let Some(prior) = checked
            && prior.id == update.id
            && update.native_id.is_none()
        {
            self.apply_item(update, Some(prior), None)
        } else {
            self.upsert_item(update)
        }
    }

    pub(crate) fn apply_item(
        &mut self,
        new: NewItem,
        old: Option<Item>,
        native_id: Option<&str>,
    ) -> Result<Item, WriteFailure> {
        self.apply_with(new, old.map(Prior::unplaced), native_id, saved_item)
    }

    fn apply_with<T>(
        &mut self,
        mut new: NewItem,
        prior: Option<Prior>,
        native_id: Option<&str>,
        result: fn(Cow<'_, Item>) -> T,
    ) -> Result<T, WriteFailure> {
        let old = prior.as_ref().map(|previous| &previous.item);
        if new.thread_id.is_daemon() {
            self.normalize_acknowledgement(&mut new, old.is_none())?;
        }
        if let ItemKind::Agent { label, .. } = &mut new.kind {
            let kept = label
                .take()
                .filter(|label| !label.trim().is_empty())
                .or_else(|| {
                    old.and_then(|item| match &item.kind {
                        ItemKind::Agent { label, .. } => label
                            .as_ref()
                            .filter(|label| !label.trim().is_empty())
                            .cloned(),
                        ItemKind::UserMessage { .. }
                        | ItemKind::AssistantMessage { .. }
                        | ItemKind::Tool { .. }
                        | ItemKind::Question { .. }
                        | ItemKind::Plan { .. }
                        | ItemKind::Image { .. }
                        | ItemKind::Compaction { .. }
                        | ItemKind::Notice { .. }
                        | ItemKind::Error { .. } => None,
                    })
                });
            let wakes =
                !new.status.is_terminal() && old.is_none_or(|item| item.status.is_terminal());
            *label = Some(match kept {
                Some(kept) if !wakes => kept,
                kept => {
                    let held = read::held_agent_labels(self, &new.thread_id, &new.id)?;
                    artisan_api::HeldAgentNames::new(held.iter().map(String::as_str))
                        .keep_or_choose(kept, new.id.as_str())
                }
            });
        }
        if let Some(old) = old {
            if old.thread_id != new.thread_id {
                return Err(WriteFailure::ItemMoved {
                    item: new.id,
                    stored: old.thread_id.clone(),
                    requested: new.thread_id,
                });
            }
            let mut kind = new.kind;
            keep_agent_details(&mut kind, &old.kind);
            let item = Item {
                id: old.id.clone(),
                thread_id: old.thread_id.clone(),
                position: old.position,
                seq: old.seq,
                run_id: old.run_id.clone().or(new.run_id),
                parent_id: new.parent_id.or_else(|| old.parent_id.clone()),
                status: old.next_status(new.status),
                created_at: old.created_at,
                updated_at: old.updated_at,
                kind,
            };
            let saved = self.record_item(item, prior, None, result)?;
            self.set_native_id(&new.id, native_id)?;
            Ok(saved)
        } else {
            let created_at = self.now();
            self.record_item(fresh_item(new, created_at), None, native_id, result)
        }
    }

    fn message_target(
        &self,
        thread_id: &ThreadId,
        message: &SendMessage,
    ) -> Result<(Thread, crate::writer::ItemTarget<Item>), InputFailure> {
        use crate::writer::ItemTarget;
        let step = "items/message_target.sql";
        let mut query = self
            .prepare_cached(include_str!("sql/items/message_target.sql"))
            .at(step)?;
        let mut rows = query
            .query([thread_id.as_str(), message.id.as_str()])
            .at(step)?;
        let row = rows
            .next()
            .at(step)?
            .ok_or_else(|| SendRejected::ThreadNotFound(thread_id.clone()))?;
        let thread = read::json_column(row, 4)
            .at(step)?
            .map_err(StorageError::decode::<Thread>)?;
        content::check_source_bytes(message.text.len() as u64)?;
        let target = if matches!(row.get_ref(1).at(step)?, rusqlite::types::ValueRef::Null) {
            ItemTarget::KnownThread {
                number: row.get(5).at(step)?,
            }
        } else {
            ItemTarget::Existing(read::item_row(row).at(step)?)
        };
        Ok((thread, target))
    }

    pub(crate) fn send_message(
        &mut self,
        thread_id: ThreadId,
        message: SendMessage,
        acceptance: Acceptance,
        blob_dir: &std::path::Path,
    ) -> Result<(Item, bool, EngineId), InputFailure> {
        let (mut thread, target) = self.message_target(&thread_id, &message)?;
        let engine = thread.config.engine;
        let from_user = acceptance.from_agent.is_none() && acceptance.sender.is_none();
        let (item, created) = self.admit_input(
            NewItem {
                id: message.id,
                thread_id,
                run_id: None,
                parent_id: None,
                native_id: None,
                status: Status::Running,
                kind: ItemKind::UserMessage {
                    text: message.text.into(),
                    images: message.images,
                    steer: false,
                    from_agent: acceptance.from_agent,
                    sender: acceptance.sender,
                },
            },
            target,
            blob_dir,
        )?;
        if created {
            self.answered_daemon(&thread, &item)?;
            if let Some(config) = message.config {
                crate::writer::check_config(&config)?;
                thread.config = config;
            }
            if thread.title.is_none() {
                thread.title = acceptance.title;
            }
            if from_user {
                thread.prompted_at = Some(item.created_at);
            }
            self.accept_command(
                thread,
                item.seq,
                acceptance.remember_config,
                message.draft.as_ref(),
            )?;
        }
        Ok((item, created, engine))
    }
}

fn keep_agent_details(kind: &mut ItemKind, old: &ItemKind) {
    if let (
        ItemKind::Agent {
            prompt,
            agent_id,
            context_used,
            model,
            ..
        },
        ItemKind::Agent {
            prompt: old_prompt,
            agent_id: old_agent_id,
            context_used: old_context,
            model: old_model,
            ..
        },
    ) = (kind, old)
    {
        for (slot, old) in [(agent_id, old_agent_id), (model, old_model)] {
            if slot.is_none() {
                slot.clone_from(old);
            }
        }
        if prompt.is_none() {
            prompt.clone_from(old_prompt);
        }
        if context_used.is_none() {
            *context_used = *old_context;
        }
    }
}
