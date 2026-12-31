use crate::changes::{Publisher, Publishing};
use crate::content::ContentError;
use crate::error::AtStep as _;
use crate::error::StorageError;
use crate::item_row::{self, Placement, Prior};
use crate::read::{self, tag, to_body, to_value};
use crate::{
    CONTINUE_AFTER_RESTART_KEY, CreateThreadError, MAX_RESTART_CONTINUATIONS, RunMoved,
    SendRejected, SynchronizeError,
};
use artisan_api::{
    BlobHash, Continuation, CreateThread, Envelope, Event, Item, ItemId, ItemKind, Project, Run,
    RunOutcome, RunStatus, Seq, Status, Thread, ThreadId, Timestamp, UpdateThread,
};
use forge_content::ItemTexts as _;
use rusqlite::{Connection, OptionalExtension as _, Transaction, TransactionBehavior, params};
use serde::Deserialize as _;
use std::borrow::Cow;
use std::ops::Deref;
use std::sync::Arc;
use tokio::sync::mpsc;

pub(crate) type Job = Box<dyn FnOnce(&mut Writer) + Send>;

pub const SETTINGS_BYTES: u64 = 8 * 1024 * 1024;
pub const MAX_MESSAGE_TEXT_BYTES: u64 = 32 * 1024 * 1024;

type Result<T, E = StorageError> = std::result::Result<T, E>;

#[derive(Debug, thiserror::Error)]
pub enum WriteFailure {
    #[error("thread {thread} does not exist")]
    ThreadNotFound { thread: ThreadId },
    #[error("item {item} belongs to thread {stored}, not {requested}")]
    ItemMoved {
        item: ItemId,
        stored: ThreadId,
        requested: ThreadId,
    },
    #[error("item {item} is not a user message")]
    NotAnInput { item: ItemId },
    #[error("saving setting {key} would make the settings {bytes} bytes; the limit is 8 MiB")]
    SettingsFull { key: String, bytes: u64 },
    #[error(transparent)]
    RunMoved(#[from] RunMoved),
    #[error(transparent)]
    Content(#[from] ContentError),
    #[error(transparent)]
    Storage(#[from] StorageError),
}

#[derive(Debug, thiserror::Error)]
pub enum InputFailure {
    #[error("the message was refused")]
    Rejected(#[source] SendRejected),
    #[error("read the metadata of image {}", path.display())]
    ImageMetadata {
        path: std::path::PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error(transparent)]
    Write(#[from] WriteFailure),
}

impl From<StorageError> for InputFailure {
    fn from(error: StorageError) -> Self {
        Self::Write(error.into())
    }
}

impl From<ContentError> for InputFailure {
    fn from(error: ContentError) -> Self {
        Self::Write(error.into())
    }
}

impl From<SendRejected> for InputFailure {
    fn from(rejected: SendRejected) -> Self {
        Self::Rejected(rejected)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum UpdateThreadFailure {
    #[error(transparent)]
    Cleanup(#[from] WriteFailure),
    #[error("the config sets a context window its engine does not offer")]
    InvalidConfig,
    #[error("the config is {bytes} bytes; the limit is {MAX_CONFIG_BYTES}")]
    ConfigTooLarge { bytes: usize },
    #[error("the title is {bytes} bytes; the limit is {MAX_TITLE_BYTES}")]
    TitleTooLong { bytes: usize },
    #[error(transparent)]
    Storage(#[from] StorageError),
}

pub const MAX_TITLE_BYTES: usize = 1024;
pub const MAX_CONFIG_BYTES: usize = 16 * 1024;

pub(crate) enum ItemTarget<T> {
    Existing(T),
    LookupThread,
    KnownThread { number: Option<i64> },
}

impl<T> From<Option<T>> for ItemTarget<T> {
    fn from(existing: Option<T>) -> Self {
        existing.map_or(Self::LookupThread, Self::Existing)
    }
}

pub(crate) enum ConfigProblem {
    ContextWindow,
    TooLarge { bytes: usize },
}

pub(crate) fn config_problem(config: &artisan_api::EngineConfig) -> Option<ConfigProblem> {
    let bytes = crate::encoded::len(config);
    if bytes > MAX_CONFIG_BYTES {
        return Some(ConfigProblem::TooLarge { bytes });
    }
    let offered = !config.options.contains_key("context_window")
        || (matches!(
            config.engine,
            artisan_api::EngineId::Claude | artisan_api::EngineId::Codex
        ) && config.context_window_override().is_some());
    (!offered).then_some(ConfigProblem::ContextWindow)
}

pub(crate) fn check_config(config: &artisan_api::EngineConfig) -> Result<(), SendRejected> {
    match config_problem(config) {
        Some(ConfigProblem::ContextWindow) => Err(SendRejected::InvalidConfig),
        Some(ConfigProblem::TooLarge { bytes }) => Err(SendRejected::ConfigTooLarge { bytes }),
        None => Ok(()),
    }
}

pub(crate) fn check_input(
    bytes: u64,
    images: &[BlobHash],
    blob_dir: &std::path::Path,
) -> Result<(), InputFailure> {
    check_text(bytes)?;
    crate::blobs::input_images(blob_dir, images).map(drop)
}

pub(crate) fn check_text(bytes: u64) -> Result<(), InputFailure> {
    if bytes > MAX_MESSAGE_TEXT_BYTES {
        return Err(SendRejected::TextTooLarge { bytes }.into());
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum SettingBytes {
    Stored(usize),
    Reencoded(usize),
}

fn setting_bytes(old: Option<&serde_json::Value>) -> Result<SettingBytes> {
    match old {
        Some(value) => crate::encoded::try_len(value)
            .map(SettingBytes::Reencoded)
            .map_err(StorageError::encode::<serde_json::Value>),
        None => Ok(SettingBytes::Stored(0)),
    }
}

fn model_candidate(value: &serde_json::Value, model: &str) -> bool {
    !value.is_object() || value.get("model").and_then(serde_json::Value::as_str) == Some(model)
}

pub(crate) struct ModelSettings {
    harnesses: Option<serde_json::Value>,
    models: Option<serde_json::Value>,
}

impl ModelSettings {
    pub(crate) fn new(
        harnesses: Option<serde_json::Value>,
        models: Option<serde_json::Value>,
    ) -> Self {
        Self { harnesses, models }
    }

    pub(crate) fn load(
        conn: &Connection,
        harnesses: Option<serde_json::Value>,
        model: Option<&str>,
    ) -> Result<Self> {
        let models = match model {
            Some(_) => read::setting(conn, artisan_api::MODEL_CONFIGS_KEY)?,
            None => None,
        };
        Ok(Self { harnesses, models })
    }

    pub(crate) fn harness(&self, engine: artisan_api::EngineId) -> Option<&serde_json::Value> {
        self.harnesses.as_ref()?.get(engine.as_str())
    }

    pub(crate) fn saved(
        &self,
        engine: artisan_api::EngineId,
        model: &str,
    ) -> Option<artisan_api::EngineConfig> {
        let stored = self.models.as_ref()?.as_object()?;
        let mut configs = std::collections::BTreeMap::new();
        for (key, value) in stored {
            if !model_candidate(value, model) {
                continue;
            }
            match artisan_api::EngineConfig::deserialize(value) {
                Ok(config) => {
                    configs.insert(key.clone(), config);
                }
                Err(error) => tracing::warn!(
                    key,
                    %error,
                    "a remembered model config doesn't read here, so it is kept but not used"
                ),
            }
        }
        artisan_api::saved_model_config(&configs, engine, model).cloned()
    }
}

pub(crate) fn title_too_long(title: Option<&String>) -> Option<usize> {
    title
        .map(String::len)
        .filter(|bytes| *bytes > MAX_TITLE_BYTES)
}

pub(crate) struct Commits {
    pub(crate) attention: tokio::sync::broadcast::Sender<crate::Attention>,
    pub(crate) count: Arc<crate::CommitCounts>,
    pub(crate) committed: std::sync::mpsc::SyncSender<()>,
}

impl Commits {
    fn note(&self) {
        if !self.count.record() {
            return;
        }
        match self.committed.try_send(()) {
            Ok(()) | Err(std::sync::mpsc::TrySendError::Full(())) => {}
            Err(std::sync::mpsc::TrySendError::Disconnected(())) => {
                tracing::warn!("the store checkpointer has stopped; the WAL grows until restart");
            }
        }
    }
}

pub(crate) struct Writer {
    conn: Connection,
    publisher: Publisher,
    commits: Commits,
    lock_waits: Arc<tokio::sync::watch::Sender<u64>>,
    clock: artisan_api::WallClock,
}

#[derive(Clone, Copy)]
enum OnHeldLock {
    GiveWay,
    Outwait,
}

impl Writer {
    pub(crate) fn new(
        mut conn: Connection,
        publishing: Publishing,
        commits: Commits,
        lock_waits: Arc<tokio::sync::watch::Sender<u64>>,
        clock: artisan_api::WallClock,
    ) -> Result<Self> {
        conn.pragma_update(None, "synchronous", "NORMAL")
            .at("set the commit durability")?;
        let snapshot = conn.transaction().at("begin a read snapshot")?;
        let publisher = Publisher::new(&snapshot, publishing)?;
        snapshot.commit().at("finish a read snapshot")?;
        conn.execute_batch(include_str!("retention/index.sql"))
            .at("retention/index.sql")?;
        Ok(Self {
            conn,
            publisher,
            commits,
            lock_waits,
            clock,
        })
    }

    pub(crate) fn run(mut self, mut jobs: mpsc::Receiver<Job>) {
        while let Some(job) = jobs.blocking_recv() {
            job(&mut self);
        }
    }

    pub(crate) const fn connection(&self) -> &Connection {
        &self.conn
    }

    pub(crate) fn publish_peers(&mut self) -> Result<Seq, SynchronizeError> {
        let published = self
            .conn
            .transaction()
            .at("begin a read snapshot")
            .and_then(|snapshot| self.publisher.publish_peers(&snapshot));
        published.map_err(|cause| SynchronizeError {
            cursor: self.publisher.through(),
            cause: Box::new(cause),
        })
    }

    pub(crate) fn transact_waiting_at_most<R, E: From<StorageError>>(
        &mut self,
        lock_wait: std::time::Duration,
        job: impl FnOnce(&mut Tx<'_>) -> Result<R, E>,
    ) -> Result<R, Attempt<E>> {
        ShortLockWait::begin(self, lock_wait)
            .map_err(|failure| Attempt::Failed(E::from(failure)))?
            .attempt(OnHeldLock::GiveWay, job)
    }

    pub(crate) fn transact<R, E: From<StorageError>>(
        &mut self,
        job: impl FnOnce(&mut Tx<'_>) -> Result<R, E>,
    ) -> Result<R, E> {
        self.attempt(OnHeldLock::Outwait, job)
            .map_err(Attempt::into_failure)
    }

    fn attempt<R, E: From<StorageError>>(
        &mut self,
        on_held_lock: OnHeldLock,
        job: impl FnOnce(&mut Tx<'_>) -> Result<R, E>,
    ) -> Result<R, Attempt<E>> {
        let failed = |failure: StorageError| Attempt::Failed(E::from(failure));
        let asked = std::time::Instant::now();
        let sql = loop {
            let begun = self
                .conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .at("begin a write transaction");
            match (begun, on_held_lock) {
                (Ok(sql), _) => break sql,
                (Err(failure), OnHeldLock::GiveWay) if held_elsewhere(&failure) => {
                    return Err(Attempt::LockHeld(failure));
                }
                (Err(failure), OnHeldLock::Outwait) if held_elsewhere(&failure) => {
                    self.lock_waits.send_modify(|waits| *waits += 1);
                    tracing::warn!(
                        waited_ms = asked.elapsed().as_millis(),
                        "another connection still holds the store's write lock; the write keeps waiting for it"
                    );
                }
                (Err(failure), OnHeldLock::GiveWay | OnHeldLock::Outwait) => {
                    return Err(failed(failure));
                }
            }
        };
        let (seq, peers) = self.publisher.prepare_commit(&sql).map_err(failed)?;
        let mut tx = Tx {
            sql,
            seq,
            settings_bytes: None,
            events: Vec::new(),
            attention: Vec::new(),
            clock: self.clock.clone(),
        };
        let result = job(&mut tx).map_err(Attempt::Failed)?;
        let (sql, seq, mut events) = (tx.sql, tx.seq, tx.events);
        events.sort_by_key(|envelope| envelope.seq);
        sql.commit().at("commit").map_err(failed)?;
        self.commits.note();
        for change in tx.attention {
            if self.commits.attention.send(change).is_err() {
                tracing::trace!("no device notification service is attached");
            }
        }
        self.publisher.committed(peers, seq, events);
        Ok(result)
    }
}

pub(crate) enum Attempt<E> {
    LockHeld(StorageError),
    Failed(E),
}

impl<E: From<StorageError>> Attempt<E> {
    fn into_failure(self) -> E {
        match self {
            Self::LockHeld(failure) => E::from(failure),
            Self::Failed(failure) => failure,
        }
    }
}

pub(crate) fn saved_item(saved: Cow<'_, Item>) -> Item {
    saved.into_owned()
}

fn interrupted_items(conn: &Connection, scope: Option<&str>) -> Result<Vec<Prior>> {
    let step = "recovery/items.sql";
    let mut statement = conn
        .prepare_cached(include_str!("sql/recovery/items.sql"))
        .at(step)?;
    let mut rows = statement.query([scope]).at(step)?;
    let mut interrupted = Vec::new();
    while let Some(row) = rows.next().at(step)? {
        let item = read::item_row(row).at(step)?;
        if matches!(
            item.kind,
            ItemKind::Question {
                blocking: false,
                ..
            }
        ) && item.status == Status::AwaitingUser
        {
            continue;
        }
        if matches!(
            item.kind,
            ItemKind::Agent {
                thread: Some(_),
                ..
            }
        ) {
            continue;
        }
        interrupted.push(Prior::with_placement(item, row).at(step)?);
    }
    Ok(interrupted)
}

fn held_elsewhere(failure: &StorageError) -> bool {
    matches!(
        failure,
        StorageError::Sql { source, .. }
            if source.sqlite_error_code() == Some(rusqlite::ErrorCode::DatabaseBusy)
    )
}

struct ShortLockWait<'w>(&'w mut Writer);

impl<'w> ShortLockWait<'w> {
    fn begin(writer: &'w mut Writer, lock_wait: std::time::Duration) -> Result<Self> {
        writer
            .conn
            .busy_timeout(lock_wait)
            .at("shorten the wait for the write lock")?;
        Ok(Self(writer))
    }
}

impl std::ops::DerefMut for ShortLockWait<'_> {
    fn deref_mut(&mut self) -> &mut Writer {
        self.0
    }
}

impl Deref for ShortLockWait<'_> {
    type Target = Writer;

    fn deref(&self) -> &Writer {
        self.0
    }
}

impl Drop for ShortLockWait<'_> {
    fn drop(&mut self) {
        self.0
            .conn
            .busy_timeout(crate::BUSY_TIMEOUT)
            .expect("invariant: SQLite always accepts a new busy timeout");
    }
}

struct SavedRun {
    run: Run,
    thread: Option<Thread>,
}

pub(crate) struct Tx<'c> {
    pub(crate) sql: Transaction<'c>,
    seq: Seq,
    settings_bytes: Option<u64>,
    events: Vec<Envelope>,
    attention: Vec<crate::Attention>,
    clock: artisan_api::WallClock,
}

impl Deref for Tx<'_> {
    type Target = Connection;

    fn deref(&self) -> &Connection {
        &self.sql
    }
}

impl Tx<'_> {
    pub(crate) fn create_thread(
        &mut self,
        request: CreateThread,
        saved: Option<&Item>,
    ) -> Result<Thread, CreateThreadError> {
        let storage = |source| CreateThreadError::Storage {
            thread: request.id.clone(),
            source,
        };
        if let Some(existing) = read::thread(self, &request.id).map_err(storage)? {
            return Ok(existing);
        }
        match config_problem(&request.config) {
            Some(ConfigProblem::ContextWindow) => {
                return Err(CreateThreadError::InvalidConfig { thread: request.id });
            }
            Some(ConfigProblem::TooLarge { bytes }) => {
                return Err(CreateThreadError::ConfigTooLarge {
                    thread: request.id,
                    bytes,
                });
            }
            None => {}
        }
        if let Some(bytes) = title_too_long(request.title.as_ref()) {
            return Err(CreateThreadError::TitleTooLong {
                thread: request.id,
                bytes,
            });
        }
        let project = read::project(self, &request.project_id)
            .map_err(storage)?
            .ok_or_else(|| CreateThreadError::ProjectNotFound {
                thread: request.id.clone(),
                project: request.project_id.clone(),
            })?;
        if project.removed {
            return Err(CreateThreadError::ProjectRemoved {
                thread: request.id,
                project: request.project_id,
            });
        }
        self.check_lineage(&request, saved)?;
        let created_at = self.now();
        let thread = request.id.clone();
        let created = Thread {
            id: request.id,
            project_id: request.project_id,
            title: request.title,
            config: request.config,
            activity_seq: 0,
            activity_at: created_at,
            prompted_at: Some(created_at),
            read_seq: 0,
            marked_unread: false,
            settled_seq: 0,
            seq: 0,
            created_at,
            updated_at: created_at,
            archived: false,
            parent_thread_id: request.parent_thread_id,
            spawned_by: request.spawned_by,
            parked_until: None,
            background_work: false,
            queued: Vec::new(),
        };
        self.write_thread(created, None)
            .map_err(|source| CreateThreadError::Storage { thread, source })
    }

    fn check_lineage(
        &self,
        request: &CreateThread,
        saved: Option<&Item>,
    ) -> Result<(), CreateThreadError> {
        let thread = &request.id;
        let storage = |source| CreateThreadError::Storage {
            thread: thread.clone(),
            source,
        };
        let Some(parent) = &request.parent_thread_id else {
            return match &request.spawned_by {
                None => Ok(()),
                Some(agent) => Err(CreateThreadError::AgentWithoutParent {
                    thread: thread.clone(),
                    agent: agent.clone(),
                }),
            };
        };
        if parent == thread || read::thread(self, parent).map_err(storage)?.is_none() {
            return Err(CreateThreadError::ParentNotFound {
                thread: thread.clone(),
                parent: parent.clone(),
            });
        }
        let Some(agent) = &request.spawned_by else {
            return Ok(());
        };
        let owns_child = |item: &Item| {
            item.thread_id == *parent
                && matches!(&item.kind, ItemKind::Agent { thread: runs, .. }
                    if runs.as_ref().is_none_or(|runs| runs == thread))
        };
        let runs_this_thread = match saved.filter(|item| item.id == *agent) {
            Some(item) => owns_child(item),
            None => read::item(self, agent)
                .map_err(storage)?
                .as_ref()
                .is_some_and(owns_child),
        };
        if runs_this_thread {
            Ok(())
        } else {
            Err(CreateThreadError::AgentNotInParent {
                thread: thread.clone(),
                parent: parent.clone(),
                agent: agent.clone(),
            })
        }
    }

    pub(crate) fn update_thread(
        &mut self,
        id: &ThreadId,
        update: UpdateThread,
    ) -> Result<Option<Thread>, UpdateThreadFailure> {
        match update.config.as_ref().and_then(config_problem) {
            Some(ConfigProblem::ContextWindow) => return Err(UpdateThreadFailure::InvalidConfig),
            Some(ConfigProblem::TooLarge { bytes }) => {
                return Err(UpdateThreadFailure::ConfigTooLarge { bytes });
            }
            None => {}
        }
        if let Some(bytes) = title_too_long(update.title.as_ref()) {
            return Err(UpdateThreadFailure::TitleTooLong { bytes });
        }
        let Some(original) = read::thread(self, id)? else {
            return Ok(None);
        };
        let mut thread = original.clone();
        if let Some(title) = update.title {
            thread.title = Some(title);
        }
        if let Some(archived) = update.archived {
            thread.archived = archived;
            if archived {
                self.clear_pending(&mut thread)?;
            }
        }
        if let Some(config) = update.config {
            thread.config = config;
        }
        if let Some(read_seq) = update.read_seq {
            let read_seq = read_seq.min(thread.activity_seq);
            thread.read_seq = thread.read_seq.max(read_seq);
            if read_seq >= thread.activity_seq {
                thread.marked_unread = false;
            }
        }
        Ok(Some(self.save_thread_edit(&original, thread)?))
    }

    pub(crate) fn upsert_run(
        &mut self,
        run: Run,
        current: Option<Thread>,
    ) -> Result<Run, WriteFailure> {
        let previous = read::run(self, &run.id)?;
        let changed_status = previous
            .as_ref()
            .is_none_or(|old| old.status() != run.status());
        let saved = self.save_run_over(run, previous, current)?;
        if changed_status {
            self.mark_run_activity(saved)
        } else {
            Ok(saved.run)
        }
    }

    pub(crate) fn stamped(&self) -> crate::content::Stamped<'_> {
        crate::content::Stamped {
            conn: &self.sql,
            now: self.now(),
        }
    }

    pub(crate) fn now(&self) -> Timestamp {
        self.clock.now()
    }

    pub(crate) fn attempt<T>(
        &mut self,
        step: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<Result<T>> {
        self.sql
            .execute_batch(include_str!("sql/writer/attempt.sql"))
            .at("writer/attempt.sql")?;
        let (seq, events, attention) = (self.seq, self.events.len(), self.attention.len());
        match step(self) {
            Ok(done) => {
                self.sql
                    .execute_batch(include_str!("sql/writer/keep_attempt.sql"))
                    .at("writer/keep_attempt.sql")?;
                Ok(Ok(done))
            }
            Err(failed) => {
                self.sql
                    .execute_batch(include_str!("sql/writer/undo_attempt.sql"))
                    .at("writer/undo_attempt.sql")?;
                self.seq = seq;
                self.events.truncate(events);
                self.attention.truncate(attention);
                Ok(Err(failed))
            }
        }
    }

    pub(crate) const fn next_seq(&mut self) -> Seq {
        self.seq += 1;
        self.seq
    }

    pub(crate) fn emit(&mut self, seq: Seq, event: Event) {
        self.events.push(Envelope {
            seq: Some(seq),
            live_revision: 0,
            edits: None,
            event,
        });
    }

    pub(crate) fn write_project(&mut self, mut project: Project) -> Result<Project> {
        project.seq = self.next_seq();
        self.sql
            .prepare_cached(include_str!("sql/state/save_project.sql"))
            .at("state/save_project.sql")?
            .execute(params![
                project.id.as_str(),
                project.seq,
                to_body(&project)?
            ])
            .at("state/save_project.sql")?;
        self.emit(
            project.seq,
            Event::Project {
                project: project.clone(),
            },
        );
        Ok(project)
    }

    pub(crate) fn save_thread_edit(&mut self, original: &Thread, thread: Thread) -> Result<Thread> {
        if thread == *original {
            return Ok(thread);
        }
        self.write_thread(thread, Some(original.activity_seq))
    }

    pub(crate) fn write_thread_metadata(&mut self, thread: Thread) -> Result<Thread> {
        let activity = thread.activity_seq;
        self.write_thread(thread, Some(activity))
    }

    fn write_thread(
        &mut self,
        mut thread: Thread,
        previous_activity: Option<Seq>,
    ) -> Result<Thread> {
        thread.seq = self.next_seq();
        if previous_activity.is_none() && thread.activity_seq == 0 {
            thread.activity_seq = thread.seq;
            thread.read_seq = thread.seq;
        }
        thread.updated_at = self.now();
        if previous_activity.is_none_or(|seq| thread.activity_seq > seq) {
            thread.activity_at = thread.updated_at;
        }
        self.sql
            .prepare_cached(include_str!("sql/state/save_thread.sql"))
            .at("state/save_thread.sql")?
            .execute(params![thread.id.as_str(), thread.seq, to_body(&thread)?])
            .at("state/save_thread.sql")?;
        self.emit(
            thread.seq,
            Event::Thread {
                thread: thread.clone(),
            },
        );
        Ok(thread)
    }

    pub(crate) fn set_native_id(&self, id: &ItemId, native_id: Option<&str>) -> Result<()> {
        if let Some(native_id) = native_id {
            self.sql
                .prepare_cached(include_str!("sql/items/set_native_id.sql"))
                .at("items/set_native_id.sql")?
                .execute(params![id.as_str(), native_id])
                .at("items/set_native_id.sql")?;
        }
        Ok(())
    }

    pub(crate) fn save_item(
        &mut self,
        item: Item,
        old: Option<Item>,
    ) -> Result<Item, WriteFailure> {
        self.record_item(item, old.map(Prior::unplaced), None, saved_item)
    }

    pub(crate) fn save_status(
        &mut self,
        prior: Prior,
        status: Status,
    ) -> Result<Seq, WriteFailure> {
        let item = Item {
            status,
            ..prior.item.clone()
        };
        self.save_revision(item, prior)
    }

    pub(crate) fn save_revision(&mut self, item: Item, prior: Prior) -> Result<Seq, WriteFailure> {
        self.record_item(item, Some(prior), None, |saved| saved.seq)
    }

    pub(crate) fn record_item<T>(
        &mut self,
        mut item: Item,
        target: impl Into<ItemTarget<Prior>>,
        native_id: Option<&str>,
        result: impl FnOnce(Cow<'_, Item>) -> T,
    ) -> Result<T, WriteFailure> {
        let target = target.into();
        let old = match &target {
            ItemTarget::Existing(prior) => Some(&prior.item),
            ItemTarget::LookupThread | ItemTarget::KnownThread { .. } => None,
        };
        crate::content::normalize(&self.stamped(), &mut item, old)?;
        let question = item.status == Status::AwaitingUser
            && old.is_none_or(|item| item.status != Status::AwaitingUser);
        let (previous, thread) = match target {
            ItemTarget::Existing(old) => {
                item.thread_id = old.item.thread_id.clone();
                item.position = old.item.position;
                item.seq = old.item.seq;
                item.updated_at = old.item.updated_at;
                if item == old.item {
                    return Ok(result(Cow::Owned(old.item)));
                }
                let (stored, number) = old.load(self)?;
                (
                    Some(stored),
                    crate::entries::number(self, &item.thread_id, number)?,
                )
            }
            ItemTarget::LookupThread => (
                None,
                crate::entries::number_for_insert(self, &item.thread_id)?,
            ),
            ItemTarget::KnownThread { number } => {
                (None, crate::entries::number(self, &item.thread_id, number)?)
            }
        };
        item.seq = self.next_seq();
        item.updated_at = self.now();
        if previous.is_none() {
            item.position = item.seq;
        }
        let edits = match &item.kind {
            ItemKind::Tool { tool, .. } if item.status == Status::Done => {
                crate::content::edit_totals(self, tool)?
            }
            ItemKind::UserMessage { .. }
            | ItemKind::AssistantMessage { .. }
            | ItemKind::Tool { .. }
            | ItemKind::Agent { .. }
            | ItemKind::Question { .. }
            | ItemKind::Plan { .. }
            | ItemKind::Image { .. }
            | ItemKind::Compaction { .. }
            | ItemKind::Notice { .. }
            | ItemKind::Error { .. } => None,
        };
        let outline = read::outline_entry(self, &item)?;
        let placement = Placement::of(&item, outline, edits);
        let (rowid, origin) = item_row::save(
            self,
            thread,
            &item,
            &placement,
            native_id,
            previous.as_ref(),
        )?;
        crate::content::own(self, &item, origin)?;
        crate::blob_owners::own(
            self,
            &item,
            previous.as_ref().map(|previous| &previous.item),
        )?;
        crate::recall::index(self, &item, rowid, origin)?;
        if question {
            self.attention.push(crate::Attention::Question {
                thread: item.thread_id.clone(),
                item: item.id.clone(),
            });
        }
        let unchanged = self
            .events
            .last()
            .filter(|_| placement.preserves_edits(previous.as_ref()));
        let saved = result(Cow::Borrowed(&item));
        let change = read::item_change(self, item, unchanged)?;
        self.events.push(change);

        Ok(saved)
    }

    pub(crate) fn insert_input(
        &mut self,
        mut new: crate::NewItem,
        blob_dir: &std::path::Path,
    ) -> Result<(Item, bool), InputFailure> {
        let inline = matches!(&new.kind, ItemKind::UserMessage {
                text: text @ artisan_api::TextContent::Inline(_), ..
            } if text.byte_len() <= crate::content::MAX_SOURCE_BYTES);
        if !inline {
            new.kind.try_visit_texts_mut(|text| {
                crate::content::normalize_text(&self.stamped(), text)
            })?;
        }
        let existing = read::item(self, &new.id)?;
        let (item, created) = self.admit_input(new, existing.into(), blob_dir)?;
        if created {
            let thread = self.activity_thread(&item.thread_id)?;
            self.answered_daemon(&thread, &item)?;
            self.advance_activity(thread, item.seq)?;
        }
        Ok((item, created))
    }

    pub(crate) fn admit_input(
        &mut self,
        new: crate::NewItem,
        target: ItemTarget<Item>,
        blob_dir: &std::path::Path,
    ) -> Result<(Item, bool), InputFailure> {
        let insert: ItemTarget<Prior> = match target {
            ItemTarget::LookupThread => ItemTarget::LookupThread,
            ItemTarget::KnownThread { number } => ItemTarget::KnownThread { number },
            ItemTarget::Existing(existing) => {
                if existing.thread_id == new.thread_id
                    && let (
                        ItemKind::UserMessage {
                            text: previous,
                            images: attached,
                            ..
                        },
                        ItemKind::UserMessage { text, images, .. },
                    ) = (&existing.kind, &new.kind)
                    && attached == images
                    && crate::content::replay_input_text(&self.stamped(), previous, text)?
                {
                    return Ok((existing, false));
                }
                return Err(SendRejected::IdConflict(new.id).into());
            }
        };
        if let ItemKind::UserMessage { text, images, .. } = &new.kind {
            check_input(text.byte_len(), images, blob_dir)?;
        }
        let item =
            self.record_item(crate::fresh_item(new, self.now()), insert, None, saved_item)?;
        Ok((item, true))
    }

    pub(crate) fn accept_command(
        &mut self,
        mut thread: Thread,
        seq: Seq,
        remember_config: bool,
        draft: Option<&artisan_api::DraftRevision>,
    ) -> Result<(), WriteFailure> {
        let previous = thread.activity_seq;
        thread.activity_seq = seq;
        if remember_config {
            self.remember_config(&thread.config)?;
        }
        self.write_thread(thread, Some(previous))?;
        self.clear_draft(draft)
    }

    pub(crate) fn remember_config(
        &mut self,
        config: &artisan_api::EngineConfig,
    ) -> Result<(), WriteFailure> {
        let default_key = "default_engine_config";
        let harness_key = artisan_api::HARNESS_CONFIGS_KEY;
        let [default, harnesses, models] = if config.model.is_some() {
            read::setting_values(
                self,
                [default_key, harness_key, artisan_api::MODEL_CONFIGS_KEY],
            )?
        } else {
            let [default, harnesses] = read::setting_values(self, [default_key, harness_key])?;
            [default, harnesses, None]
        };
        self.save_setting_over(default_key.to_owned(), to_value(config)?, default.as_ref())?;
        self.remember_model_config_over(config, ModelSettings { harnesses, models })
    }

    pub(crate) fn clear_draft(
        &self,
        draft: Option<&artisan_api::DraftRevision>,
    ) -> Result<(), WriteFailure> {
        if let Some(draft) = draft {
            self.sql
                .prepare_cached(include_str!("sql/settings/clear_draft.sql"))
                .at("settings/clear_draft.sql")?
                .execute(params![draft.scope, draft.revision])
                .at("settings/clear_draft.sql")?;
        }
        Ok(())
    }

    fn activity_thread(&self, id: &ThreadId) -> Result<Thread, WriteFailure> {
        read::thread(self, id)?.ok_or_else(|| WriteFailure::ThreadNotFound { thread: id.clone() })
    }

    pub(crate) fn mark_activity(&mut self, id: &ThreadId, seq: Seq) -> Result<(), WriteFailure> {
        self.advance_activity(self.activity_thread(id)?, seq)
    }

    pub(crate) fn advance_activity(
        &mut self,
        mut thread: Thread,
        seq: Seq,
    ) -> Result<(), WriteFailure> {
        let previous = thread.activity_seq;
        if seq > previous {
            thread.activity_seq = seq;
            self.write_thread(thread, Some(previous))?;
        }
        Ok(())
    }

    fn mark_run_activity(&mut self, saved: SavedRun) -> Result<Run, WriteFailure> {
        match saved.thread {
            Some(thread) => self.advance_activity(thread, saved.run.seq)?,
            None => self.mark_activity(&saved.run.thread_id, saved.run.seq)?,
        }
        Ok(saved.run)
    }

    pub(crate) fn settle_run(
        &mut self,
        run: Run,
        current: Option<Thread>,
    ) -> Result<Run, WriteFailure> {
        let saved = self.save_run(run, current)?;
        if saved.run.status() == RunStatus::Interrupted && self.restart_enabled()? {
            self.continue_after_restart(&saved)?;
        }
        self.mark_run_activity(saved)
    }

    fn save_run(&mut self, run: Run, current: Option<Thread>) -> Result<SavedRun, WriteFailure> {
        let previous = read::run(self, &run.id)?;
        self.save_run_over(run, previous, current)
    }

    fn save_run_over(
        &mut self,
        mut run: Run,
        previous: Option<Run>,
        mut thread: Option<Thread>,
    ) -> Result<SavedRun, WriteFailure> {
        let stopping = previous.as_ref().is_some_and(Run::is_live) && !run.is_live();
        if let Some(old) = previous {
            if old.thread_id != run.thread_id {
                return Err(RunMoved {
                    run: run.id,
                    stored: old.thread_id,
                    requested: run.thread_id,
                }
                .into());
            }
            if stopping {
                if thread.is_none() {
                    thread = read::thread(self, &run.thread_id)?;
                }
                if let Some(thread) = &thread {
                    self.record_daemon_usage(&run, thread)?;
                }
            }
            run.seq = old.seq;
            if run == old {
                return Ok(SavedRun { run: old, thread });
            }
        }
        run.seq = self.next_seq();
        self.sql
            .prepare_cached(include_str!("sql/runs/save.sql"))
            .at("runs/save.sql")?
            .execute(params![
                run.id.as_str(),
                run.thread_id.as_str(),
                run.seq,
                tag(&run.status()),
                to_body(&run)?,
            ])
            .at("runs/save.sql")?;
        if stopping
            && thread.as_ref().is_some_and(|thread| {
                !thread.background_work
                    && (run.status() != RunStatus::Done || thread.queued.is_empty())
            })
        {
            self.notify_stopped(&run);
        }
        self.emit(run.seq, Event::Run { run: run.clone() });
        Ok(SavedRun { run, thread })
    }

    fn object_setting(
        key: &str,
        stored: Option<serde_json::Value>,
    ) -> serde_json::Map<String, serde_json::Value> {
        match stored {
            None | Some(serde_json::Value::Null) => serde_json::Map::new(),
            Some(serde_json::Value::Object(object)) => object,
            Some(other) => {
                tracing::warn!(
                    key,
                    found = json_kind(&other),
                    "replacing a damaged setting that should hold an object"
                );
                serde_json::Map::new()
            }
        }
    }

    pub(crate) fn edit_object_setting_over(
        &mut self,
        key: &str,
        old: Option<serde_json::Value>,
        edit: impl FnOnce(&mut serde_json::Map<String, serde_json::Value>),
    ) -> Result<(), WriteFailure> {
        let old_bytes = setting_bytes(old.as_ref())?;
        let mut object = Self::object_setting(key, old);
        edit(&mut object);
        self.save_changed_setting(key.to_owned(), serde_json::Value::Object(object), old_bytes)
            .map(drop)
    }

    pub(crate) fn remember_model_config_over(
        &mut self,
        config: &artisan_api::EngineConfig,
        settings: ModelSettings,
    ) -> Result<(), WriteFailure> {
        let replacement = to_value(config)?;
        if settings.harness(config.engine) != Some(&replacement) {
            let key = artisan_api::HARNESS_CONFIGS_KEY;
            let old_bytes = setting_bytes(settings.harnesses.as_ref())?;
            let mut harnesses = Self::object_setting(key, settings.harnesses);
            harnesses.insert(config.engine.to_string(), replacement.clone());
            self.save_changed_setting(
                key.to_owned(),
                serde_json::Value::Object(harnesses),
                old_bytes,
            )?;
        }
        let Some(model) = &config.model else {
            return Ok(());
        };
        let key = artisan_api::model_config_key(config.engine, model);
        let keep = |value: &serde_json::Value| {
            if !model_candidate(value, model) {
                return true;
            }
            match artisan_api::EngineConfig::deserialize(value) {
                Ok(saved) => saved.engine != config.engine || saved.model.as_ref() != Some(model),
                Err(_kept_unread) => true,
            }
        };
        if let Some(configs) = settings
            .models
            .as_ref()
            .and_then(serde_json::Value::as_object)
            && let Some(kept) = configs.get(&key)
        {
            if kept == &replacement
                && configs
                    .iter()
                    .all(|(name, value)| name == &key || keep(value))
            {
                return Ok(());
            }
            if let Err(error) = artisan_api::EngineConfig::deserialize(kept) {
                tracing::warn!(
                    key,
                    %error,
                    "a remembered model config doesn't read here, so it is kept and this choice isn't remembered"
                );
                return Ok(());
            }
        }
        let old_bytes = setting_bytes(settings.models.as_ref())?;
        let mut configs = Self::object_setting(artisan_api::MODEL_CONFIGS_KEY, settings.models);
        configs.retain(|_, value| keep(value));
        configs.insert(key, replacement);
        self.save_changed_setting(
            artisan_api::MODEL_CONFIGS_KEY.to_owned(),
            serde_json::Value::Object(configs),
            old_bytes,
        )
        .map(drop)
    }

    pub(crate) fn save_setting(
        &mut self,
        key: String,
        value: serde_json::Value,
    ) -> Result<Seq, WriteFailure> {
        let bytes = match read::stored_setting::<serde_json::Value>(self, &key)? {
            Some((old, _)) if old == value => return Ok(self.seq),
            Some((_, bytes)) => bytes,
            None => 0,
        };
        self.replace_setting(key, value, bytes)
    }

    pub(crate) fn replace_setting(
        &mut self,
        key: String,
        value: serde_json::Value,
        stored_bytes: usize,
    ) -> Result<Seq, WriteFailure> {
        self.save_changed_setting(key, value, SettingBytes::Stored(stored_bytes))
    }

    pub(crate) fn save_setting_over(
        &mut self,
        key: String,
        value: serde_json::Value,
        old: Option<&serde_json::Value>,
    ) -> Result<Seq, WriteFailure> {
        if old == Some(&value) {
            return Ok(self.seq);
        }
        self.save_changed_setting(key, value, setting_bytes(old)?)
    }

    fn save_changed_setting(
        &mut self,
        key: String,
        value: serde_json::Value,
        previous: SettingBytes,
    ) -> Result<Seq, WriteFailure> {
        let old_bytes = match previous {
            SettingBytes::Stored(bytes) | SettingBytes::Reencoded(bytes) => bytes,
        };
        let body = to_body(&value)?;
        let settings_bytes = if body.len() > old_bytes {
            let stored = match self.settings_bytes {
                Some(bytes) => bytes,
                None => self
                    .prepare_cached(include_str!("sql/settings/bytes.sql"))
                    .at("settings/bytes.sql")?
                    .query_row([], |row| row.get(0))
                    .at("settings/bytes.sql")?,
            };
            let bytes = (stored + body.len() as u64).saturating_sub(old_bytes as u64);
            if bytes > SETTINGS_BYTES {
                return Err(WriteFailure::SettingsFull { key, bytes });
            }
            Some(bytes)
        } else {
            self.settings_bytes
                .map(|total| total.saturating_sub((old_bytes - body.len()) as u64))
        };
        let seq = self.next_seq();
        self.sql
            .prepare_cached(include_str!("sql/settings/save.sql"))
            .at("settings/save.sql")?
            .execute(params![key, seq, body])
            .at("settings/save.sql")?;
        self.settings_bytes = match previous {
            SettingBytes::Stored(_) => settings_bytes,
            SettingBytes::Reencoded(_) => None,
        };
        if value == serde_json::Value::Bool(false) {
            for continuation in [Continuation::Overloaded, Continuation::UsageLimit] {
                if crate::park_setting(continuation) == Some(key.as_str()) {
                    self.unpark_all(continuation)?;
                }
            }
        }
        self.emit(seq, Event::Setting { key, value });
        Ok(seq)
    }

    pub(crate) fn recover_threads(
        &mut self,
        thread: Option<&ThreadId>,
    ) -> Result<(), WriteFailure> {
        let scope = thread.map(ThreadId::as_str);
        let ended_at = self.now();
        let runs = read::recovery_runs(self, scope)?;
        if scope.is_none() {
            self.sql
                .prepare_cached(include_str!("sql/continues/forget_wakes.sql"))
                .at("continues/forget_wakes.sql")?
                .execute([])
                .at("continues/forget_wakes.sql")?;
        }
        let backgrounded: Vec<String> = self
            .sql
            .prepare_cached(include_str!("sql/recovery/background_work.sql"))
            .at("recovery/background_work.sql")?
            .query_map([scope], |row| row.get(0))
            .at("recovery/background_work.sql")?
            .collect::<rusqlite::Result<_>>()
            .at("recovery/background_work.sql")?;
        for thread in backgrounded {
            self.set_background_work(&ThreadId(thread), false)?;
        }
        let interrupted = runs.len();
        let restart = !runs.is_empty() && self.restart_enabled()?;
        let mut continued = 0;
        let keys_match = runs.iter().all(|(id, run)| *id == run.id);
        for (_, mut run) in runs {
            let previous = if keys_match {
                Some(run.clone())
            } else {
                read::run(self, &run.id)?
            };
            run.finish(RunOutcome::Interrupted, None, ended_at)
                .expect("invariant: recovery reads only runs that are still running");
            let saved = self.save_run_over(run, previous, None)?;
            if restart && self.continue_after_restart(&saved)? {
                continued += 1;
            }
        }
        let items = interrupted_items(self, scope)?;
        let cancelled = items.len();
        for prior in items {
            let status = prior.item.status.advance(Status::Cancelled);
            self.save_status(prior, status)?;
        }
        if interrupted + cancelled > 0 {
            tracing::info!(
                interrupted,
                cancelled,
                continued,
                "recovered runs left live by the last Forge"
            );
        }
        Ok(())
    }

    fn restart_enabled(&self) -> Result<bool> {
        let stored = read::setting(self, CONTINUE_AFTER_RESTART_KEY)?;
        let enabled =
            match artisan_api::switch_decl(CONTINUE_AFTER_RESTART_KEY).switch(stored.as_ref()) {
                artisan_api::Switch::Damaged(on) => {
                    tracing::warn!(
                        key = CONTINUE_AFTER_RESTART_KEY,
                        on,
                        "the setting is neither on nor off, so it follows its default"
                    );
                    on
                }
                artisan_api::Switch::Stored(on) | artisan_api::Switch::Unset(on) => on,
            };
        Ok(enabled)
    }

    fn continue_after_restart(&self, saved: &SavedRun) -> Result<bool> {
        if !self.may_carry_on(&saved.run, saved.thread.as_ref())? {
            return Ok(false);
        }
        self.request_continue(&saved.run.thread_id, Continuation::Restart)?;
        Ok(true)
    }

    fn may_carry_on(&self, run: &Run, current: Option<&Thread>) -> Result<bool> {
        if run.session_id.is_none() {
            return Ok(false);
        }
        let active = match current {
            Some(thread) => !thread.archived,
            None => read::thread(self, &run.thread_id)?.is_some_and(|thread| !thread.archived),
        };
        if !active {
            return Ok(false);
        }
        let pending: bool = self
            .prepare_cached(include_str!("sql/items/has_running_input.sql"))
            .at("items/has_running_input.sql")?
            .query_row([run.thread_id.as_str()], |row| row.get(0))
            .at("items/has_running_input.sql")?;
        if pending {
            return Ok(false);
        }
        if run.status() != RunStatus::Interrupted {
            return Ok(true);
        }
        let chain = self.continuation_chain(
            &run.thread_id,
            Continuation::Restart,
            MAX_RESTART_CONTINUATIONS,
        )?;
        Ok(chain < MAX_RESTART_CONTINUATIONS)
    }

    pub(crate) fn request_continue(
        &self,
        thread: &ThreadId,
        continuation: Continuation,
    ) -> Result<()> {
        self.sql
            .prepare_cached(include_str!("sql/continues/request.sql"))
            .at("continues/request.sql")?
            .execute(params![thread.as_str(), self.seq, tag(&continuation)])
            .at("continues/request.sql")?;
        Ok(())
    }

    pub(crate) fn settle_thread(
        &mut self,
        run: &Run,
        background_work: bool,
        park: Option<crate::Park>,
        attempted: &[ItemId],
    ) -> Result<Option<Thread>, WriteFailure> {
        let current = self.set_background_work(&run.thread_id, background_work)?;
        if run.status().is_stopped() {
            return Ok(current);
        }
        let due = if let Some(park) = park.filter(|_| run.status() == RunStatus::Failed)
            && let Some(thread) = &current
            && self.park(run, thread, park, attempted)?
        {
            Some(park.due_at)
        } else {
            self.clear_continue_unless_woken(&run.thread_id)?;
            None
        };
        Ok(self.set_parked(current, due)?)
    }

    fn park(
        &mut self,
        run: &Run,
        thread: &Thread,
        park: crate::Park,
        attempted: &[ItemId],
    ) -> Result<bool, WriteFailure> {
        if !thread.archived && (thread.is_daemon() || thread.is_drone()) {
            for id in attempted {
                if let Some(prior) = Prior::for_revision(self, id, |old| {
                    Ok(old.thread_id == run.thread_id
                        && old.status == Status::Done
                        && matches!(old.kind, ItemKind::UserMessage { .. }))
                })? {
                    let input = Item {
                        run_id: None,
                        status: Status::Running,
                        ..prior.item.clone()
                    };
                    self.save_revision(input, prior)?;
                }
            }
        } else if !self.may_carry_on(run, Some(thread))? {
            return Ok(false);
        }
        self.sql
            .prepare_cached(include_str!("sql/continues/park.sql"))
            .at("continues/park.sql")?
            .execute(params![
                run.thread_id.as_str(),
                self.seq,
                tag(&park.continuation),
                park.due_at
            ])
            .at("continues/park.sql")?;
        Ok(true)
    }

    pub(crate) fn unpark(&mut self, thread: &ThreadId) -> Result<bool> {
        self.unpark_saved(thread, read::thread(self, thread)?)
    }

    pub(crate) fn unpark_saved(
        &mut self,
        thread: &ThreadId,
        saved: Option<Thread>,
    ) -> Result<bool> {
        let dropped = self
            .sql
            .prepare_cached(include_str!("sql/continues/unpark.sql"))
            .at("continues/unpark.sql")?
            .execute([thread.as_str()])
            .at("continues/unpark.sql")?;
        self.set_parked(saved, None)?;
        Ok(dropped > 0)
    }

    fn unpark_all(&mut self, continuation: Continuation) -> Result<()> {
        let threads: Vec<String> = self
            .sql
            .prepare_cached(include_str!("sql/continues/parked_for.sql"))
            .at("continues/parked_for.sql")?
            .query_map([tag(&continuation)], |row| row.get(0))
            .at("continues/parked_for.sql")?
            .collect::<rusqlite::Result<_>>()
            .at("continues/parked_for.sql")?;
        for thread in threads {
            self.unpark(&ThreadId(thread))?;
        }
        Ok(())
    }

    fn notify_stopped(&mut self, run: &Run) {
        if !matches!(run.status(), RunStatus::Running | RunStatus::Cancelled) {
            self.attention.push(crate::Attention::Stopped {
                thread: run.thread_id.clone(),
                run: run.id.clone(),
            });
        }
    }

    fn set_background_work(&mut self, thread: &ThreadId, running: bool) -> Result<Option<Thread>> {
        let Some(mut saved) = read::thread(self, thread)? else {
            return Ok(None);
        };
        if saved.background_work != running {
            saved.background_work = running;
            saved = self.write_thread_metadata(saved)?;
            if !running && let Some(run) = read::latest_run(self, thread)? {
                self.notify_stopped(&run);
            }
        }
        Ok(Some(saved))
    }

    fn set_parked(
        &mut self,
        thread: Option<Thread>,
        until: Option<Timestamp>,
    ) -> Result<Option<Thread>> {
        match thread {
            Some(mut saved) if saved.parked_until != until => {
                saved.parked_until = until;
                self.write_thread_metadata(saved).map(Some)
            }
            current => Ok(current),
        }
    }

    pub(crate) fn continuation_chain(
        &self,
        thread: &ThreadId,
        continuation: Continuation,
        limit: usize,
    ) -> Result<usize> {
        let recent: Vec<Run> = read::many(
            self,
            "runs/chain.sql",
            include_str!("sql/runs/chain.sql"),
            params![thread.as_str(), limit],
        )?;
        Ok(recent
            .iter()
            .take_while(|run| run.continuation == Some(continuation))
            .count())
    }

    pub(crate) fn settle_carried(
        &mut self,
        thread: &ThreadId,
        carried: &[String],
        settled: &[(String, Status)],
    ) -> Result<usize, WriteFailure> {
        let step = "items/parked.sql";
        let carried = serde_json::to_string(carried)
            .expect("invariant: a list of native item ids encodes as JSON");
        let open: Vec<(Box<Prior>, Status)> = self
            .sql
            .prepare_cached(include_str!("sql/items/parked.sql"))
            .at(step)?
            .query_map(params![thread.as_str(), carried], |row| {
                let native = row.get_ref(14)?.as_str()?;
                let status = settled
                    .iter()
                    .find(|(key, _)| key == native)
                    .map_or(Status::Cancelled, |(_, status)| *status);
                Ok((Box::new(Prior::from_row(row)?), status))
            })
            .at(step)?
            .collect::<rusqlite::Result<_>>()
            .at(step)?;
        let changed = open.len();
        for (old, status) in open {
            let next = old.item.next_status(status);
            self.save_status(*old, next)?;
        }
        self.set_background_work(thread, false)?;
        Ok(changed)
    }

    fn clear_continue_unless_woken(&self, thread: &ThreadId) -> Result<()> {
        self.sql
            .prepare_cached(include_str!("sql/continues/clear_unwoken.sql"))
            .at("continues/clear_unwoken.sql")?
            .execute(params![thread.as_str(), tag(&Continuation::Background)])
            .at("continues/clear_unwoken.sql")?;
        Ok(())
    }

    pub(crate) fn clear_pending(&mut self, thread: &mut Thread) -> Result<(), WriteFailure> {
        self.drop_continue(&thread.id)?;
        thread.parked_until = None;
        if let Some(seq) = self.cancel_inputs(&thread.id, self.seq)? {
            thread.activity_seq = seq;
        }
        Ok(())
    }

    pub(crate) fn cancel_inputs(
        &mut self,
        thread: &ThreadId,
        through: Seq,
    ) -> Result<Option<Seq>, WriteFailure> {
        let inputs = Prior::batch(
            self,
            "items/pending_inputs_through.sql",
            include_str!("sql/items/pending_inputs_through.sql"),
            params![thread.as_str(), through],
        )?;
        let mut activity = None;
        for old in inputs {
            activity = Some(self.save_status(old, Status::Cancelled)?);
        }
        Ok(activity)
    }

    pub(crate) fn take_continue(
        &mut self,
        thread: &ThreadId,
    ) -> Result<(Option<Continuation>, Option<Thread>)> {
        let reason = self.drop_continue(thread)?;
        let current = self.set_parked(read::thread(self, thread)?, None)?;
        Ok((reason, current))
    }

    fn drop_continue(&self, thread: &ThreadId) -> Result<Option<Continuation>> {
        let reason: Option<String> = self
            .sql
            .prepare_cached(include_str!("sql/continues/take.sql"))
            .at("continues/take.sql")?
            .query_row([thread.as_str()], |row| row.get(0))
            .optional()
            .at("continues/take.sql")?;
        reason.map(read::untag).transpose()
    }
}

pub(crate) const fn json_kind(value: &serde_json::Value) -> &'static str {
    match value {
        serde_json::Value::Null => "null",
        serde_json::Value::Bool(_) => "a boolean",
        serde_json::Value::Number(_) => "a number",
        serde_json::Value::String(_) => "a string",
        serde_json::Value::Array(_) => "an array",
        serde_json::Value::Object(_) => "an object",
    }
}
