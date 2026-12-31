mod account_settings;
mod activity;
pub mod admin;
mod attention;
mod blob_owners;
mod blobs;
mod changes;
mod collection;
mod content;
pub mod daemon;
mod data_lock;
pub mod discovery;
mod encoded;
mod entries;
mod environment;
mod error;
mod feed;
mod item_row;
mod items;
pub mod memories;
mod pairing;
mod progress;
mod queued;
mod read;
mod readers;
mod recall;
mod resources;
mod retained;
mod retention;
mod rollbacks;
mod schema;
mod secrets;
mod settings;
mod source_index;
mod sources;
mod text_search;
mod threads;
mod uploads;
mod variants;
mod work_spans;
mod writer;

use crate::error::AtStep as _;
use artisan_api::{
    BlobHash, DeviceId, Event, Item, ItemId, ItemKind, Project, ProjectId, Run, RunId, Seq, Status,
    Thread, ThreadId, Timestamp,
};
use pairing::{Authorizer, Devices};
use rusqlite::Connection;
use rusqlite::config::DbConfig;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, broadcast, mpsc, oneshot, watch};
use writer::{Job, Tx, Writer};

pub use account_settings::{
    AccountSettings, AppliedSetting, HeldSetting, HoldAccountSettingsError,
    ReadAccountSettingsError, SetMapEntriesError, SetMapEntryError, Standing,
};
pub use attention::ReadAttentionError;
pub use blobs::{
    BlobCollection, BlobFailure, BlobFileError, BlobRejected, BlobUpload, CollectBlobsError,
    ImageTarget, InputImagesError, MAX_BLOB_BYTES, MAX_IMAGE_PIXELS, MAX_MESSAGE_IMAGE_BYTES,
    MAX_MESSAGE_IMAGES, PutBlobError, PutImageError, PutImageFileError,
};
pub use changes::{ChangesPage, ChangesPageError, PeerCommits};
pub use collection::{AnswerRefused, MAX_COLLECTION_BYTES};
pub use content::{
    ContentError, Damage, MAX_FIELD_BYTES, MAX_FIELD_ENTRIES, MAX_ITEM_BYTES, MAX_SOURCE_BYTES,
};
pub use data_lock::{
    DataLock, LockDataError, Patience, PatienceClock, SystemClock, WaitForDataError,
};
pub use environment::{Connections, Environment};
pub use error::StorageError;
pub use feed::{Change, Follower, Published, Subscription};
pub use items::{
    AcceptInputsError, Acceptance, AgentByAddressError, AgentLabelsError, AgentPageError,
    AgentTargetsError, AnswerFailure, AnswerQuestionError, AskParentError, AwaitingItemsError,
    BeginRunError, CancelInputsError, CancelledItemsError, CarriedItemsError, CloseQuestionsError,
    ContinuationChainError, ContinuePendingError, InsertMessageError, ItemByNativeError,
    ItemContextError, ItemStatus, ItemsPageError, NativeIdError, NeedsRootNoticeError,
    NextParkedError, OpenQuestionsError, PendingInputsError, PendingRequest, PendingRequestsError,
    PendingThreadsError, PendingTurn, PendingTurnError, ReadContinueError, ReadItemError,
    ReadScopedItemError, ReopenAgentError, RequestContinueError, RequestKind,
    ResolveCollectionsError, RestoreInputsError, RunnableInputError, SendMessageError,
    SetItemStatusError, SettleAgentError, SettleCarriedError, SettleRunError, SpawnAgentError,
    SpawnFailure, StreamSeedError, SupersedeReplyError, TakeContinueError, TranscriptPageError,
    TranscriptRefresh, TranscriptRowsError, TurnHoldersError, UnparkError, UpsertItemError,
    ValidateAnswersError, WorkPageError,
};
pub use pairing::{
    AddDeviceError, AddPairCodeError, AuthorizeError, CertificateError, Device, DeviceCertificate,
    PairCodeHash, PairCodeState, PairDeviceError, RevokeDeviceError, TouchDeviceError,
};
pub use progress::Progress;
pub use queued::{
    ChangeQueuedError, QueueMessageError, Queueing, ReadQueuedError, RemoveQueuedError,
};
pub use read::{
    AgentPage, Carried, ItemContext, MAX_SEARCH_BYTES, StreamSeed, ThreadsPageFailure,
    TranscriptItems, WAITING_ITEMS,
};
pub use recall::{
    GrepCursor, GrepCursorError, GrepFailure, GrepField, GrepMatch, GrepPage, GrepQuery, Pacing,
    PrepareIndexError, RecallGrepError, RecallIndex, RecallKind, RecallScope, RecallSearchError,
    RecallTouchingError, RetryPace, SearchCursor, SearchFailure, SearchHit, SearchPage, Touch,
};
pub use resources::{
    CollectSnapshotsError, KeptAtViewError, PendingSnapshot, ResourceFailure,
    keep as keep_resource_snapshot,
};
pub use retained::{KeptFault, ListKeptImagesError, RetainedError, UnreadableKept};
pub use retention::RemoveInactiveError;
pub use rollbacks::DismissRollbackError;
pub use schema::{
    BackupError, CopiedAhead, CopyAheadError, CopyError, Delay, FinishUpgradeError, HeldCopy,
    MigrationFailure, QuestionPart, RollbackError, SchemaError, Shape, SpaceError,
};
pub use settings::{
    ApplyConfigBundleError, BumpRevisionError, BundleCommit, CONFIG_SYNC_KEY, ConfigBundle,
    ForgottenMcpServers, McpChange, McpSecret, MutateMcpError, PromptEdit, PromptSnapshot,
    ReadDraftError, ReadPromptError, ReadPromptSwitchesError, ReadSecretError, ReadSettingError,
    ReadSettingsError, SavePromptError, SecretUpdate, SetDefaultEngineError, SetDefaultModelError,
    SetDraftError, SetMcpSecretError, SetModelConfigError, SetModelGroupError, SetSecretError,
    SetSettingError, SetSettingsError, SetSkillEnabledError, SetSkillsEnabledError, SettingFailure,
    SyncMemories, SyncProjects, SyncSettings,
};
pub use source_index::SourceIndexError;
pub use sources::{
    CollectContentError, CollectionRangeError, ContentRangeError, ResolveTextError,
    SourceIndexPageError,
};
pub use text_search::TextSearchError;
pub use threads::{
    ActivityError, AgentReply, AgentSnapshot, AgentSnapshotError, AgentSnapshotTarget,
    AgentThreadsError, AwaitsUserError, ChangesSinceError, ChildActivity, ChildActivityError,
    ChildContext, ChildContextError, ChildLaunchRunError, ChildRequests, ChildRequestsError,
    ChildResultError, ChildStateSnapshot, CreateProjectError, CreateProjectFailure, InspectorError,
    LastReplyError, LatestRunError, LaunchInputs, LaunchInputsError, LaunchRun, LocalAgentSnapshot,
    LookupAgentItemError, LookupAgentItemsError, MAX_LIVE_PROJECTS, MAX_PROJECT_NAME_BYTES,
    MAX_PROJECT_PATH_BYTES, MarkUnreadError, ParentAgentsSnapshot, ReadProjectError,
    ReadProjectsError, ReadRunError, ReadThreadError, ReadThreadPairError, ReadThreadWithGoalError,
    ReadThreadWithRunError, ReadsGetThroughError, RemoteAgentSnapshot, RemoteAgentsError,
    RemoveProjectError, ReplaceTitleError, ReplaceTitleFailure, STATE_BYTES, SetProjectWebUrlError,
    SettleThreadError, SettledThreadsError, SettlingAgent, SettlingAgentError, StateError,
    StreamReplayError, ThreadIdsError, ThreadTitlesError, ThreadsPageError, TokenHistoryError,
    UpdateThreadError, UpsertRunError, WatchedAgent, WatchedLocalAgentSnapshot,
    WatchedRemoteAgentSnapshot, WorkingAgentsError, WorkspaceQuery, WorkspaceSnapshot,
};
pub use uploads::{StoreUploadError, stored_name};
pub use variants::{
    BlobVariantError, CollectVariantsError, ImageVariant, ImageVariantError, VariantFailure,
};
pub use writer::{
    InputFailure, MAX_CONFIG_BYTES, MAX_MESSAGE_TEXT_BYTES, MAX_TITLE_BYTES, SETTINGS_BYTES,
    UpdateThreadFailure, WriteFailure,
};

type Result<T, E = StorageError> = std::result::Result<T, E>;

const UNREAD_LIVE: feed::LiveLimit = feed::LiveLimit {
    bytes: 32 * 1024 * 1024,
    events: 8192,
};
const READ_SLOTS: usize = 4;
const SCAN_SLOTS: usize = 2;
const READERS_KEPT: usize = READ_SLOTS + SCAN_SLOTS;
const WRITER_CACHE_KIB: i64 = 32 * 1024;
const WAL_BACKSTOP_PAGES: i64 = 16 * 1024;
const WAL_BACKSTOP_BYTES: u64 = WAL_BACKSTOP_PAGES.unsigned_abs() * 4096;
const CHECKPOINT_AFTER_COMMITS: u64 = 512;
const CHECKPOINT_RETRY_COMMITS: u64 = 64;
const CHECKPOINT_AFTER: Duration = Duration::from_secs(15);
const CHECKPOINT_RETRY: Duration = Duration::from_secs(1);
const SLOW_READ: Duration = Duration::from_millis(500);
const WRITE_QUEUE_CAPACITY: usize = 256;
const WRITE_QUEUE_BYTES: usize = 64 * 1024 * 1024;
const SMALL_WRITE_BYTES: usize = 4 * 1024;
const BLOB_UPLOADS: usize = 4;
const VARIANT_SLOTS: usize = 2;
const EVERY_STATEMENT: usize = usize::MAX;
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);
pub const CONTINUE_AFTER_RESTART_KEY: &str = "continue_after_restart";
pub const MAX_RESTART_CONTINUATIONS: usize = 3;
pub const RETRY_WHEN_OVERLOADED_KEY: &str = "retry_when_overloaded";
pub const CONTINUE_AFTER_USAGE_LIMIT_KEY: &str = "continue_after_usage_limit";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Park {
    pub continuation: artisan_api::Continuation,
    pub due_at: Timestamp,
}

#[must_use]
const fn park_setting(continuation: artisan_api::Continuation) -> Option<&'static str> {
    match continuation {
        artisan_api::Continuation::Overloaded => Some(RETRY_WHEN_OVERLOADED_KEY),
        artisan_api::Continuation::UsageLimit => Some(CONTINUE_AFTER_USAGE_LIMIT_KEY),
        artisan_api::Continuation::Requested
        | artisan_api::Continuation::Restart
        | artisan_api::Continuation::Background => None,
    }
}

#[derive(Clone, Debug)]
pub struct AgentReport {
    pub thread: ThreadId,
    pub message: artisan_api::SendMessage,
    pub acceptance: Acceptance,
}

#[derive(Clone, Debug)]
pub enum ParentAsked {
    Now(Box<Item>, artisan_api::EngineId),
    Before,
    Archived,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delivered {
    Initial,
    Steer,
}

#[derive(Clone, Debug)]
pub struct Settlement {
    pub run: Run,
    pub open: Vec<ItemId>,
    pub attempted: Vec<ItemId>,
    pub park: Option<Park>,
    pub note: Option<NewItem>,
    pub background_work: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewItem {
    pub id: ItemId,
    pub thread_id: ThreadId,
    pub run_id: Option<RunId>,
    pub parent_id: Option<ItemId>,
    pub native_id: Option<String>,
    pub status: Status,
    pub kind: ItemKind,
}

#[derive(Debug, thiserror::Error)]
pub enum CreateThreadError {
    #[error("create thread {thread}: project {project} not found")]
    ProjectNotFound {
        thread: ThreadId,
        project: ProjectId,
    },
    #[error("create thread {thread}: project {project} was removed")]
    ProjectRemoved {
        thread: ThreadId,
        project: ProjectId,
    },
    #[error("create thread {thread}: parent thread {parent} not found")]
    ParentNotFound { thread: ThreadId, parent: ThreadId },
    #[error("create thread {thread}: agent {agent} needs a parent thread")]
    AgentWithoutParent { thread: ThreadId, agent: ItemId },
    #[error("create thread {thread}: {agent} is not an agent of parent thread {parent}")]
    AgentNotInParent {
        thread: ThreadId,
        parent: ThreadId,
        agent: ItemId,
    },
    #[error("create thread {thread}: the config sets a context window its engine does not offer")]
    InvalidConfig { thread: ThreadId },
    #[error(
        "create thread {thread}: the config is {bytes} bytes; the limit is {}",
        writer::MAX_CONFIG_BYTES
    )]
    ConfigTooLarge { thread: ThreadId, bytes: usize },
    #[error(
        "create thread {thread}: the title is {bytes} bytes; the limit is {}",
        writer::MAX_TITLE_BYTES
    )]
    TitleTooLong { thread: ThreadId, bytes: usize },
    #[error("remember project {project} while creating thread {thread}")]
    LastProject {
        thread: ThreadId,
        project: ProjectId,
        #[source]
        source: Box<WriteFailure>,
    },
    #[error("create thread {thread}")]
    Storage {
        thread: ThreadId,
        #[source]
        source: StorageError,
    },
}

#[derive(Debug, thiserror::Error)]
#[error("save run {run}: it belongs to thread {stored}, not {requested}")]
pub struct RunMoved {
    run: RunId,
    stored: ThreadId,
    requested: ThreadId,
}

#[derive(Debug, thiserror::Error)]
pub enum SendRejected {
    #[error("thread {0} not found")]
    ThreadNotFound(ThreadId),
    #[error("message {0} is not queued")]
    NotQueued(ItemId),
    #[error("message id {0} was already used with different content or thread")]
    IdConflict(ItemId),
    #[error("the message text is {bytes} bytes; the limit is 32 MiB")]
    TextTooLarge { bytes: u64 },
    #[error("the message has {count} image references; the limit is 128")]
    TooManyImages { count: usize },
    #[error("image blob {blob} is {bytes} bytes; the limit is 32 MiB")]
    ImageTooLarge { blob: BlobHash, bytes: u64 },
    #[error("the message's images total {bytes} bytes; the limit is 128 MiB")]
    ImagesTooLarge { bytes: u64 },
    #[error("image blob {0} is missing or invalid")]
    MissingBlob(BlobHash),
    #[error("the message config sets a context window its engine does not offer")]
    InvalidConfig,
    #[error(
        "the message config is {bytes} bytes; the limit is {}",
        writer::MAX_CONFIG_BYTES
    )]
    ConfigTooLarge { bytes: usize },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot {
    pub head: Seq,
    pub projects: Vec<Project>,
    pub threads: Vec<Thread>,
    pub threads_next: Option<artisan_api::ThreadCursor>,
    pub runs: Vec<Run>,
    pub settings: serde_json::Map<String, serde_json::Value>,
    pub database_rollback: Option<artisan_api::DatabaseRollback>,
}

#[derive(Clone)]
pub struct Store {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for Store {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Store")
            .field("database", &self.inner.database)
            .field("head", &self.head())
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Attention {
    Question { thread: ThreadId, item: ItemId },
    Stopped { thread: ThreadId, run: RunId },
}

impl Attention {
    #[must_use]
    pub const fn thread(&self) -> &ThreadId {
        match self {
            Self::Question { thread, .. } | Self::Stopped { thread, .. } => thread,
        }
    }
}

struct Inner {
    jobs: mpsc::Sender<Job>,
    queued_write_bytes: Arc<Semaphore>,
    published: changes::Publishing,
    attention: broadcast::Sender<Attention>,
    revocations: broadcast::Sender<DeviceId>,
    commits: Arc<CommitCounts>,
    lock_waits: Arc<watch::Sender<u64>>,
    readers: readers::Idle,
    activity: Arc<tokio::sync::Mutex<Option<activity::Tally>>>,
    reads: AtomicU64,
    read_slots: Arc<Semaphore>,
    scan_slots: Arc<Semaphore>,
    index_build: Arc<Semaphore>,
    recall_index: watch::Receiver<RecallIndex>,
    authorizer: Authorizer,
    device_watch: pairing::DeviceWatch,
    database: PathBuf,
    connections: Connections,
    clock: artisan_api::WallClock,
    blob_dir: PathBuf,
    resource_dir: PathBuf,
    variant_dir: PathBuf,
    variant_slots: Arc<Semaphore>,
    blob_lock: Arc<tokio::sync::Mutex<()>>,
    blob_uploads: Arc<Semaphore>,
    _threads: Threads,
}

#[derive(Default)]
struct Threads {
    recall: Option<recall::Builder>,
    entries: Option<entries::rebuild::Rebuilder>,
    writer: Option<std::thread::JoinHandle<()>>,
    checkpointer: Option<std::thread::JoinHandle<()>>,
    readers: Option<std::thread::JoinHandle<()>>,
}

impl Threads {
    fn join(&mut self) -> Result<(), ShutdownError> {
        let here = std::thread::current().id();
        if self
            .writer
            .as_ref()
            .is_some_and(|writer| writer.thread().id() == here)
        {
            if let Some(recall) = self.recall.take() {
                recall.stop_without_waiting();
            }
            if let Some(entries) = self.entries.take() {
                entries.stop_without_waiting();
            }
            drop(self.writer.take());
            drop(self.checkpointer.take());
            drop(self.readers.take());
            return Ok(());
        }
        if let Some(recall) = self.recall.take() {
            recall
                .stop()
                .map_err(|_panic| ShutdownError::RecallBuilderPanicked)?;
        }
        if let Some(entries) = self.entries.take() {
            entries
                .stop()
                .map_err(|_panic| ShutdownError::EntryRebuilderPanicked)?;
        }
        for (thread, panicked) in [
            (self.writer.take(), ShutdownError::WriterPanicked),
            (
                self.checkpointer.take(),
                ShutdownError::CheckpointerPanicked,
            ),
            (self.readers.take(), ShutdownError::ReadersPanicked),
        ] {
            if let Some(thread) = thread {
                thread.join().map_err(|_panic| panicked)?;
            }
        }
        Ok(())
    }
}

impl Drop for Threads {
    fn drop(&mut self) {
        if let Err(error) = self.join() {
            tracing::error!(error = %error, "close the Forge store");
        }
    }
}

fn stopped(stop: &std::sync::mpsc::Receiver<()>, wait: Duration) -> bool {
    match stop.recv_timeout(wait) {
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => false,
        Ok(()) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => true,
    }
}

fn open_database(connections: &Connections, path: &Path) -> Result<Connection> {
    let opened = connections.open(path).and_then(|conn| {
        conn.busy_timeout(BUSY_TIMEOUT)?;
        conn.set_prepared_statement_cache_capacity(EVERY_STATEMENT);
        conn.set_db_config(DbConfig::SQLITE_DBCONFIG_ENABLE_QPSG, true)?;
        Ok(conn)
    });
    opened.map_err(|source| StorageError::Open {
        database: path.to_path_buf(),
        source: Box::new(source),
    })
}

fn start_devices(
    connections: &Connections,
    database: &Path,
    revocations: broadcast::Sender<DeviceId>,
) -> Result<(Authorizer, pairing::DeviceWatch), OpenStoreError> {
    let prepare = |source| OpenStoreError::Database {
        database: database.to_path_buf(),
        source,
    };
    let devices =
        Devices::open(open_database(connections, database).map_err(prepare)?).map_err(prepare)?;
    let watch = pairing::DeviceWatch::start(database).map_err(OpenStoreError::WatchDevices)?;
    Ok((Authorizer::new(devices, revocations), watch))
}

fn variant_dir(resource_dir: &Path) -> Result<PathBuf, OpenStoreError> {
    let dir = resource_dir
        .parent()
        .expect("invariant: Forge resources are inside its data directory");
    artisan_paths::App::Forge
        .paths_for(dir)
        .map(|paths| paths.cache().join("variants"))
        .map_err(|source| OpenStoreError::CachePath {
            dir: dir.to_owned(),
            source,
        })
}

#[derive(Debug, thiserror::Error)]
pub enum OpenStoreError {
    #[error("resolve the image cache for {}", dir.display())]
    CachePath {
        dir: PathBuf,
        #[source]
        source: artisan_paths::RootError,
    },
    #[error("secure the database in {}", dir.display())]
    Secure {
        dir: PathBuf,
        #[source]
        source: SecureDatabaseError,
    },
    #[error("create the blob folder {}", path.display())]
    BlobFolder {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("name the blob files in {}", path.display())]
    NameBlobs {
        path: PathBuf,
        #[source]
        source: BlobFileError,
    },
    #[error("roll {} back to a schema this Forge supports", database.display())]
    RollBack {
        database: PathBuf,
        #[source]
        source: Box<RollbackError>,
    },
    #[error("upgrade {}", database.display())]
    Migrate {
        database: PathBuf,
        #[source]
        source: Box<SchemaError>,
    },
    #[error("hold the data folder while upgrading {}", database.display())]
    HoldUpgrade {
        database: PathBuf,
        #[source]
        source: LockDataError,
    },
    #[error("there is no running Forge store to join at {}", database.display())]
    NotRunning { database: PathBuf },
    #[error(
        "{} is at schema {found} but this build works with schema {supported}; start Forge so it upgrades the database first",
        database.display()
    )]
    Mismatch {
        database: PathBuf,
        found: usize,
        supported: usize,
    },
    #[error("record that {} was rolled back", database.display())]
    RecordRollback {
        database: PathBuf,
        #[source]
        source: StorageError,
    },
    #[error("read whether a rollback of {} is still to be reported", database.display())]
    PendingRollback {
        database: PathBuf,
        #[source]
        source: Box<RetainedError>,
    },
    #[error(
        "online upgrade requires database schema {expected}, the running store uses {found}; the current Forge was left running"
    )]
    Schema { expected: usize, found: usize },
    #[error("{} refused WAL journaling (mode {mode})", database.display())]
    Wal { database: PathBuf, mode: String },
    #[error("watch for device changes from other processes")]
    WatchDevices(#[source] pairing::WatchDevicesError),
    #[error("start the store's {thread} thread")]
    Spawn {
        thread: &'static str,
        #[source]
        source: std::io::Error,
    },
    #[error("recover the runs the last Forge left live")]
    Recover(#[source] WriteFailure),
    #[error("prepare the recall index of {}", database.display())]
    PrepareRecall {
        database: PathBuf,
        #[source]
        source: Box<PrepareIndexError>,
    },
    #[error("read the recall index state of {}", database.display())]
    RecallState {
        database: PathBuf,
        #[source]
        source: StorageError,
    },
    #[error(
        "the recall index of {} is at version {built:?}, not {expected}; start the Forge that owns it so it rebuilds the index",
        database.display()
    )]
    RecallStale {
        database: PathBuf,
        built: Option<i64>,
        expected: i64,
    },
    #[error("prepare the database {}", database.display())]
    Database {
        database: PathBuf,
        #[source]
        source: StorageError,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum ShutdownError {
    #[error("the Forge store still has live handles")]
    Shared,
    #[error("the Forge store writer panicked")]
    WriterPanicked,
    #[error("the Forge store checkpointer panicked")]
    CheckpointerPanicked,
    #[error("the Forge store's reader opener panicked")]
    ReadersPanicked,
    #[error("the Forge store's recall index builder panicked")]
    RecallBuilderPanicked,
    #[error("the transcript entry rebuilder panicked")]
    EntryRebuilderPanicked,
}

error::operation_error!(SynchronizeError(StorageError), "catch up from seq {cursor}", cursor: Seq);
error::operation_error!(RecoverThreadError(WriteFailure), "recover thread {thread}", thread: ThreadId);
error::operation_error!(
    RunningThreadsError(StorageError),
    "list the threads with live runs"
);

#[derive(Debug, thiserror::Error)]
pub enum SecureDatabaseError {
    #[error("making Forge's data folder private")]
    Folder(#[source] artisan_paths::private::PrivateFileError),
    #[error("creating the private database {database}")]
    Create {
        database: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("listing the database files in {folder}")]
    List {
        folder: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("making the database file private")]
    Restrict(#[source] artisan_paths::private::PrivateFileError),
}

fn secure_database(dir: &Path, database: &Path) -> Result<(), SecureDatabaseError> {
    artisan_paths::private::create_folder(dir).map_err(SecureDatabaseError::Folder)?;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(false);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options
        .open(database)
        .map_err(|source| SecureDatabaseError::Create {
            database: database.to_path_buf(),
            source,
        })?;
    let family = database
        .file_name()
        .expect("invariant: the database path ends in its file name")
        .to_os_string();
    let listed = |source| SecureDatabaseError::List {
        folder: dir.to_path_buf(),
        source,
    };
    for entry in std::fs::read_dir(dir).map_err(listed)? {
        let entry = entry.map_err(listed)?;
        let is_file = entry.file_type().map_err(listed)?.is_file();
        if is_file
            && entry
                .file_name()
                .as_encoded_bytes()
                .starts_with(family.as_encoded_bytes())
        {
            artisan_paths::private::restrict_file(&entry.path())
                .map_err(SecureDatabaseError::Restrict)?;
        }
    }
    Ok(())
}

enum Opening<'lock> {
    Upgrade(schema::Upgrading<'lock>),
    Join,
}

#[derive(Clone, Copy)]
enum Opened {
    Upgraded { from: usize },
    Joined,
}

fn recover_after_opening(
    writer: &mut Writer,
    opened: Opened,
    database: &Path,
) -> Result<(), OpenStoreError> {
    let from = match opened {
        Opened::Joined => return Ok(()),
        Opened::Upgraded { from } => from,
    };
    writer
        .transact(|tx| tx.recover_threads(None))
        .map_err(OpenStoreError::Recover)?;
    let pending = |source| OpenStoreError::PendingRollback {
        database: database.to_owned(),
        source: Box::new(source),
    };
    let Some(rolled_back) = retained::pending_notice(database).map_err(pending)? else {
        return Ok(());
    };
    if u32::try_from(from).is_ok_and(|from| from < rolled_back.found) {
        writer
            .transact(|tx| tx.record_rollback(&rolled_back))
            .map_err(|source| OpenStoreError::RecordRollback {
                database: database.to_owned(),
                source,
            })?;
    } else {
        tracing::warn!(
            database = %database.display(),
            found = rolled_back.found,
            restored = rolled_back.restored,
            opened_at = from,
            "a rollback was started but the database was never swapped; nothing was rolled back"
        );
    }
    retained::release_notice(database).map_err(pending)
}

fn stored_version(connections: &Connections, database: &Path) -> Result<usize, OpenStoreError> {
    let prepare = |source| OpenStoreError::Database {
        database: database.to_owned(),
        source,
    };
    open_database(connections, database)
        .map_err(prepare)?
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .at("read the schema version")
        .map_err(prepare)
}

fn writer_connection(
    connections: &Connections,
    database: &Path,
    opening: Opening<'_>,
    upgrading: &schema::Upgrade,
) -> Result<(Connection, Opened), OpenStoreError> {
    let prepare = |source| OpenStoreError::Database {
        database: database.to_owned(),
        source,
    };
    let mut conn = open_database(connections, database).map_err(prepare)?;
    let mode: String = conn
        .pragma_update_and_check(None, "journal_mode", "WAL", |row| row.get(0))
        .at("switch to write-ahead logging")
        .map_err(prepare)?;
    if !mode.eq_ignore_ascii_case("wal") {
        return Err(OpenStoreError::Wal {
            database: database.to_owned(),
            mode,
        });
    }
    conn.pragma_update(None, "cache_size", -WRITER_CACHE_KIB)
        .at("size the writer's page cache")
        .map_err(prepare)?;
    conn.pragma_update(None, "wal_autocheckpoint", WAL_BACKSTOP_PAGES)
        .at("set the checkpoint backstop")
        .map_err(prepare)?;
    let opened = match opening {
        Opening::Upgrade(allowed) => {
            let from = conn
                .pragma_query_value(None, "user_version", |row| row.get(0))
                .at("read the schema version before upgrading")
                .map_err(prepare)?;
            upgrade(&mut conn, database, &allowed, upgrading)?;
            Opened::Upgraded { from }
        }
        Opening::Join => Opened::Joined,
    };
    conn.execute_batch(include_str!("sql/state/index_unread.sql"))
        .at("state/index_unread.sql")
        .map_err(prepare)?;
    Ok((conn, opened))
}

fn upgrade(
    conn: &mut Connection,
    database: &Path,
    upgrading: &schema::Upgrading<'_>,
    upgrade: &schema::Upgrade,
) -> Result<(), OpenStoreError> {
    schema::upgrade(conn, upgrading, upgrade).map_err(|source| OpenStoreError::Migrate {
        database: database.to_owned(),
        source: Box::new(source),
    })?;
    let progress = |source| OpenStoreError::Database {
        database: database.to_owned(),
        source,
    };
    progress::watch(conn, progress::Step::RecallIndex, &upgrade.pace)
        .at("watch the recall index preparation")
        .map_err(progress)?;
    let prepared = recall::prepare_index(conn);
    progress::unwatch(conn)
        .at("stop watching the recall index preparation")
        .map_err(progress)?;
    prepared
        .map(drop)
        .map_err(|source| OpenStoreError::PrepareRecall {
            database: database.to_owned(),
            source: Box::new(source),
        })
}

fn recall_builder(
    conn: &Connection,
    jobs: &mpsc::Sender<Job>,
    database: &Path,
    pacing: Pacing,
) -> Result<(Option<recall::Builder>, watch::Receiver<RecallIndex>), OpenStoreError> {
    let state = recall::index_state(conn).map_err(|source| OpenStoreError::RecallState {
        database: database.to_owned(),
        source,
    })?;
    match state {
        recall::IndexState::Building { .. } => {
            let (status, watching) = watch::channel(RecallIndex::Building);
            recall::Builder::spawn(jobs.clone(), status, pacing)
                .map(|builder| (Some(builder), watching))
                .map_err(|source| OpenStoreError::Spawn {
                    thread: "recall index builder",
                    source,
                })
        }
        recall::IndexState::Built => Ok((None, watch::channel(RecallIndex::Built).1)),
        recall::IndexState::Stale { built } => Err(OpenStoreError::RecallStale {
            database: database.to_owned(),
            built,
            expected: recall::INDEX_VERSION,
        }),
    }
}

fn entry_rebuilder(
    conn: &Connection,
    jobs: &mpsc::Sender<Job>,
    database: &Path,
) -> Result<Option<entries::rebuild::Rebuilder>, OpenStoreError> {
    let standing = entries::rebuild::standing(conn).map_err(|source| OpenStoreError::Database {
        database: database.to_owned(),
        source,
    })?;
    match standing {
        entries::rebuild::Standing::Current => Ok(None),
        entries::rebuild::Standing::Outdated => {
            entries::rebuild::Rebuilder::spawn(jobs.clone(), retained::folder(database).to_owned())
                .map(Some)
                .map_err(|source| OpenStoreError::Spawn {
                    thread: "entry rebuilder",
                    source,
                })
        }
    }
}

#[derive(Debug)]
pub struct PendingInputs {
    pub items: Vec<Item>,
    pub cutoff: Seq,
}

impl Store {
    fn prepare(dir: &Path) -> Result<(PathBuf, PathBuf), OpenStoreError> {
        let database = dir.join("forge.sqlite3");
        secure_database(dir, &database).map_err(|source| OpenStoreError::Secure {
            dir: dir.to_path_buf(),
            source,
        })?;
        let blob_dir = dir.join("blobs");
        std::fs::create_dir_all(&blob_dir).map_err(|source| OpenStoreError::BlobFolder {
            path: blob_dir.clone(),
            source,
        })?;
        blobs::name_files(&blob_dir).map_err(|source| OpenStoreError::NameBlobs {
            path: blob_dir.clone(),
            source,
        })?;
        Ok((database, blob_dir))
    }

    pub fn open(dir: &Path) -> Result<Self, OpenStoreError> {
        Self::open_in(dir, Environment::system())
    }

    pub fn open_in(dir: &Path, environment: Environment) -> Result<Self, OpenStoreError> {
        let (database, blob_dir) = Self::prepare(dir)?;
        let migrate = |source| OpenStoreError::Migrate {
            database: database.clone(),
            source: Box::new(source),
        };
        let held;
        let upgrading = match schema::preparation(&database, schema::version()).map_err(migrate)? {
            schema::Preparation::Ready(upgrading) => upgrading,
            schema::Preparation::Backup { .. } => {
                held = DataLock::acquire(dir).map_err(|source| OpenStoreError::HoldUpgrade {
                    database: database.clone(),
                    source,
                })?;
                schema::safeguard(&held, &database, &environment.progress).map_err(migrate)?
            }
        };
        Self::start(
            database.clone(),
            blob_dir,
            dir.join("resources"),
            Opening::Upgrade(upgrading),
            environment,
        )
    }

    pub fn open_restoring(data_lock: &DataLock) -> Result<Self, OpenStoreError> {
        Self::open_restoring_in(data_lock, Environment::system())
    }

    pub fn open_restoring_in(
        data_lock: &DataLock,
        environment: Environment,
    ) -> Result<Self, OpenStoreError> {
        let dir = data_lock.dir();
        let (database, blob_dir) = Self::prepare(dir)?;
        match schema::roll_back(&database, environment.clock.now(), &environment.progress).map_err(
            |source| OpenStoreError::RollBack {
                database: database.clone(),
                source: Box::new(source),
            },
        )? {
            schema::Rollback::Current => {}
            schema::Rollback::Restored {
                found,
                restored,
                aside,
            } => tracing::warn!(
                database = %database.display(),
                found,
                restored,
                aside = %aside.display(),
                "rolled the database back to a schema this Forge supports; newer data was set aside"
            ),
        }
        let upgrading =
            schema::safeguard(data_lock, &database, &environment.progress).map_err(|source| {
                OpenStoreError::Migrate {
                    database: database.clone(),
                    source: Box::new(source),
                }
            })?;
        Self::start(
            database,
            blob_dir,
            dir.join("resources"),
            Opening::Upgrade(upgrading),
            environment,
        )
    }

    pub fn open_current(dir: &Path) -> Result<Self, OpenStoreError> {
        let database = dir.join("forge.sqlite3");
        if database.is_file() {
            match stored_version(&Connections::system(), &database)? {
                0 => {}
                found if found == schema::version() => {}
                found => {
                    return Err(OpenStoreError::Mismatch {
                        database,
                        found,
                        supported: schema::version(),
                    });
                }
            }
        }
        Self::open(dir)
    }

    pub fn join(dir: &Path) -> Result<Self, OpenStoreError> {
        Self::join_in(dir, Environment::system())
    }

    pub fn join_in(dir: &Path, environment: Environment) -> Result<Self, OpenStoreError> {
        let database = dir.join("forge.sqlite3");
        if !database.is_file() {
            return Err(OpenStoreError::NotRunning { database });
        }
        let found = stored_version(&environment.connections, &database)?;
        if found != schema::version() {
            return Err(OpenStoreError::Schema {
                expected: schema::version(),
                found,
            });
        }
        Self::start(
            database,
            dir.join("blobs"),
            dir.join("resources"),
            Opening::Join,
            environment,
        )
    }

    #[must_use]
    pub fn now(&self) -> Timestamp {
        self.inner.clock.now()
    }

    pub const fn schema_version() -> usize {
        schema::version()
    }

    fn start(
        database: PathBuf,
        blob_dir: PathBuf,
        resource_dir: PathBuf,
        opening: Opening<'_>,
        environment: Environment,
    ) -> Result<Self, OpenStoreError> {
        let variant_dir = variant_dir(&resource_dir)?;
        let upgrading = schema::Upgrade::of(&environment);
        let recall_pacing = environment.recall.clone();
        let Environment {
            connections, clock, ..
        } = environment;
        let prepare = |source| OpenStoreError::Database {
            database: database.clone(),
            source,
        };
        let (conn, opened) = writer_connection(&connections, &database, opening, &upgrading)?;

        let published = changes::Publishing::to(feed::Feed::new(UNREAD_LIVE));
        let (attention, _) = broadcast::channel(256);
        let commits = Arc::new(CommitCounts::default());
        let lock_waits = Arc::new(watch::Sender::new(0));
        let (committed, wakes) = std::sync::mpsc::sync_channel(1);
        let mut writer = Writer::new(
            conn,
            published.clone(),
            writer::Commits {
                attention: attention.clone(),
                count: Arc::clone(&commits),
                committed,
            },
            Arc::clone(&lock_waits),
            clock.clone(),
        )
        .map_err(prepare)?;
        recover_after_opening(&mut writer, opened, &database)?;
        commits.pending.store(0, Ordering::Release);

        let mut threads = Threads::default();
        let (jobs, queue) = mpsc::channel::<Job>(WRITE_QUEUE_CAPACITY);
        let (builder, recall_index) =
            recall_builder(writer.connection(), &jobs, &database, recall_pacing)?;
        threads.entries = entry_rebuilder(writer.connection(), &jobs, &database)?;
        threads.writer = Some(
            std::thread::Builder::new()
                .name("forge-store-writer".into())
                .spawn(move || writer.run(queue))
                .map_err(|source| OpenStoreError::Spawn {
                    thread: "writer",
                    source,
                })?,
        );
        threads.recall = builder;

        let checkpoint_conn = open_database(&connections, &database).map_err(prepare)?;
        threads.checkpointer = Some(spawn_checkpointer(checkpoint_conn, &commits, wakes)?);

        let readers = readers::Idle::default();
        threads.readers = Some(
            readers
                .open_ahead(connections.clone(), database.clone())
                .map_err(|source| OpenStoreError::Spawn {
                    thread: "readers",
                    source,
                })?,
        );
        let revocations = broadcast::channel(64).0;
        let (authorizer, device_watch) =
            start_devices(&connections, &database, revocations.clone())?;
        Ok(Self {
            inner: Arc::new(Inner {
                jobs,
                queued_write_bytes: Arc::new(Semaphore::new(WRITE_QUEUE_BYTES)),
                published,
                attention,
                revocations,
                commits,
                lock_waits,
                readers,
                activity: Arc::default(),
                reads: AtomicU64::new(0),
                read_slots: Arc::new(Semaphore::new(READ_SLOTS)),
                scan_slots: Arc::new(Semaphore::new(SCAN_SLOTS)),
                index_build: Arc::new(Semaphore::new(1)),
                recall_index,
                authorizer,
                device_watch,
                database,
                connections,
                clock,
                blob_dir,
                resource_dir,
                variant_dir,
                variant_slots: Arc::new(Semaphore::new(VARIANT_SLOTS)),
                blob_lock: Arc::new(tokio::sync::Mutex::new(())),
                blob_uploads: Arc::new(Semaphore::new(BLOB_UPLOADS)),
                _threads: threads,
            }),
        })
    }

    #[cfg(feature = "qualification")]
    pub fn qualification_is_unique(&self) -> bool {
        Arc::strong_count(&self.inner) == 1
    }

    #[cfg(feature = "qualification")]
    pub fn shutdown_unique(self) -> Result<(), ShutdownError> {
        let inner = Arc::try_unwrap(self.inner).map_err(|_shared| ShutdownError::Shared)?;
        let Inner {
            jobs,
            readers,
            authorizer,
            _threads: mut threads,
            ..
        } = inner;
        drop(readers);
        drop(authorizer);
        drop(jobs);
        threads.join()
    }

    #[must_use]
    pub fn recall_index(&self) -> watch::Receiver<RecallIndex> {
        self.inner.recall_index.clone()
    }

    #[must_use]
    pub const fn recall_index_version() -> i64 {
        recall::INDEX_VERSION
    }

    #[must_use]
    pub fn subscribe_attention(&self) -> broadcast::Receiver<Attention> {
        self.inner.attention.subscribe()
    }

    #[must_use]
    pub fn subscribe(&self) -> Subscription {
        self.inner
            .published
            .feed
            .subscribe(feed::Interest::Everything)
    }

    #[must_use]
    pub fn subscribe_only(
        &self,
        wanted: impl Fn(&Event) -> bool + Send + Sync + 'static,
    ) -> Subscription {
        self.inner
            .published
            .feed
            .subscribe(feed::Interest::Only(Box::new(wanted)))
    }

    #[must_use]
    pub fn subscribe_peer_commits(&self) -> Subscription {
        self.inner
            .published
            .feed
            .subscribe(feed::Interest::PeerCommits)
    }

    #[must_use]
    pub fn subscribe_local_live(&self) -> Subscription {
        self.inner
            .published
            .feed
            .subscribe(feed::Interest::LocalLive)
    }

    #[must_use]
    pub fn follow(&self, wanted: impl Fn(&Event) -> bool + Send + Sync + 'static) -> Follower {
        self.inner
            .published
            .feed
            .follow(feed::Interest::Only(Box::new(wanted)))
    }

    #[must_use]
    pub fn unread_events(&self) -> usize {
        self.inner.published.feed.unread_events()
    }

    #[must_use]
    pub fn unread_live_bytes(&self) -> usize {
        self.inner.published.feed.unread_live_bytes()
    }

    pub fn publish_live(&self, event: Event) {
        self.inner
            .published
            .feed
            .publish_live(event, feed::Origin::Local);
    }

    pub fn relay_live(&self, event: Event) {
        self.inner
            .published
            .feed
            .publish_live(event, feed::Origin::Relayed);
    }

    #[must_use]
    pub fn commits(&self) -> u64 {
        self.inner.commits.total.load(Ordering::Acquire)
    }

    #[must_use]
    pub fn watch_own_commits(&self) -> watch::Receiver<Seq> {
        self.inner.published.own_commits.subscribe()
    }

    #[must_use]
    pub fn watch_peer_commits(&self) -> watch::Receiver<PeerCommits> {
        self.inner.published.peer_commits.subscribe()
    }

    #[must_use]
    pub fn watch_write_lock_waits(&self) -> watch::Receiver<u64> {
        self.inner.lock_waits.subscribe()
    }

    #[must_use]
    pub fn queued_write_bytes(&self) -> usize {
        WRITE_QUEUE_BYTES - self.inner.queued_write_bytes.available_permits()
    }

    #[must_use]
    pub fn live_revision(&self) -> u64 {
        self.inner.published.feed.live_revision()
    }

    #[must_use]
    pub fn head(&self) -> Seq {
        self.inner.published.head.load(Ordering::Acquire)
    }

    pub async fn synchronize(&self) -> Result<Seq, SynchronizeError> {
        let failed = |cause| SynchronizeError {
            cursor: self.head(),
            cause: Box::new(cause),
        };
        let permit = self.queue_write(SMALL_WRITE_BYTES).await.map_err(failed)?;
        self.on_writer(permit, Writer::publish_peers)
            .await
            .map_err(failed)?
    }

    pub async fn recover_thread(&self, thread: ThreadId) -> Result<(), RecoverThreadError> {
        let recovered = thread.clone();
        self.write(move |tx| tx.recover_threads(Some(&recovered)))
            .await
            .map_err(|cause| RecoverThreadError {
                thread,
                cause: Box::new(cause),
            })
    }

    pub async fn running_threads(&self) -> Result<Vec<ThreadId>, RunningThreadsError> {
        self.read(|conn| {
            let mut statement = conn
                .prepare_cached(include_str!("sql/recovery/threads.sql"))
                .at("recovery/threads.sql")?;
            statement
                .query_map([], |row| Ok(ThreadId::from(row.get::<_, String>(0)?)))
                .at("recovery/threads.sql")?
                .collect::<rusqlite::Result<Vec<_>>>()
                .at("recovery/threads.sql")
        })
        .await
        .map_err(|cause| RunningThreadsError {
            cause: Box::new(cause),
        })
    }

    async fn write<R, E, F>(&self, job: F) -> Result<R, E>
    where
        R: Send + 'static,
        E: From<StorageError> + Send + 'static,
        F: FnOnce(&mut Tx<'_>) -> Result<R, E> + Send + 'static,
    {
        self.write_carrying(SMALL_WRITE_BYTES, job).await
    }

    async fn write_carrying<R, E, F>(&self, bytes: usize, job: F) -> Result<R, E>
    where
        R: Send + 'static,
        E: From<StorageError> + Send + 'static,
        F: FnOnce(&mut Tx<'_>) -> Result<R, E> + Send + 'static,
    {
        let permit = self.queue_write(bytes).await?;
        self.on_writer(permit, move |writer| writer.transact(job))
            .await?
    }

    async fn queue_write(&self, bytes: usize) -> Result<OwnedSemaphorePermit> {
        let charged = u32::try_from(bytes.clamp(SMALL_WRITE_BYTES, WRITE_QUEUE_BYTES))
            .expect("invariant: the write queue's byte budget fits a semaphore");
        Arc::clone(&self.inner.queued_write_bytes)
            .acquire_many_owned(charged)
            .await
            .map_err(|_closed| StorageError::WriterStopped)
    }

    async fn on_writer<R: Send + 'static>(
        &self,
        permit: OwnedSemaphorePermit,
        job: impl FnOnce(&mut Writer) -> R + Send + 'static,
    ) -> Result<R> {
        let (reply, result) = oneshot::channel();
        self.inner
            .jobs
            .send(Box::new(move |writer: &mut Writer| {
                let outcome = job(writer);
                drop(permit);
                let _requester_gone = reply.send(outcome);
            }))
            .await
            .map_err(|_unsent_job| StorageError::WriterStopped)?;
        result.await.map_err(StorageError::WriteDropped)
    }

    #[must_use]
    pub fn read_count(&self) -> u64 {
        self.inner.reads.load(Ordering::Relaxed)
    }

    async fn read<R, E, F>(&self, query: F) -> Result<R, E>
    where
        R: Send + 'static,
        E: From<StorageError> + Send + 'static,
        F: FnOnce(&Connection) -> Result<R, E> + Send + 'static,
    {
        self.inner.reads.fetch_add(1, Ordering::Relaxed);
        self.read_in(&self.inner.read_slots, query).await
    }

    async fn scan<R, E, F>(&self, query: F) -> Result<R, E>
    where
        R: Send + 'static,
        E: From<StorageError> + Send + 'static,
        F: FnOnce(&Connection) -> Result<R, E> + Send + 'static,
    {
        self.read_in(&self.inner.scan_slots, query).await
    }

    async fn read_in<R, E, F>(&self, slots: &Arc<Semaphore>, query: F) -> Result<R, E>
    where
        R: Send + 'static,
        E: From<StorageError> + Send + 'static,
        F: FnOnce(&Connection) -> Result<R, E> + Send + 'static,
    {
        let inner = Arc::clone(&self.inner);
        let asked = std::time::Instant::now();
        let slot = Arc::clone(slots)
            .acquire_owned()
            .await
            .map_err(StorageError::ReadSlot)?;
        let queued = asked.elapsed();
        tokio::task::spawn_blocking(move || {
            let _slot = slot;
            let started = asked.elapsed();
            let result = inner.with_reader(query);
            let total = asked.elapsed();
            if total >= SLOW_READ {
                tracing::warn!(
                    read = std::any::type_name::<F>(),
                    waited_for_slot_ms = queued.as_millis(),
                    waited_for_thread_ms = started.saturating_sub(queued).as_millis(),
                    ran_ms = total.saturating_sub(started).as_millis(),
                    "store read was slow"
                );
            }
            result
        })
        .await
        .map_err(StorageError::Task)?
    }
}

impl Inner {
    fn with_reader<R, E: From<StorageError>>(
        &self,
        query: impl FnOnce(&Connection) -> Result<R, E>,
    ) -> Result<R, E> {
        let conn = match self.readers.take() {
            Some(conn) => conn,
            None => readers::open(&self.connections, &self.database)?,
        };
        let result = query(&conn);
        self.readers.put(conn);
        result
    }
}

#[derive(Default)]
struct CommitCounts {
    total: AtomicU64,
    pending: AtomicU64,
}

impl CommitCounts {
    fn record(&self) -> bool {
        self.total.fetch_add(1, Ordering::AcqRel);
        let pending = self.pending.fetch_add(1, Ordering::AcqRel) + 1;
        pending == 1
            || pending >= CHECKPOINT_AFTER_COMMITS
                && (pending - CHECKPOINT_AFTER_COMMITS).is_multiple_of(CHECKPOINT_RETRY_COMMITS)
    }

    fn pending(&self) -> u64 {
        self.pending.load(Ordering::Acquire)
    }

    fn checkpointed(&self, count: u64) {
        let before = self.pending.fetch_sub(count, Ordering::AcqRel);
        assert!(
            before >= count,
            "invariant: checkpoint covered {count} commits with only {before} pending"
        );
    }
}

fn spawn_checkpointer(
    conn: Connection,
    commits: &Arc<CommitCounts>,
    wakes: std::sync::mpsc::Receiver<()>,
) -> Result<std::thread::JoinHandle<()>, OpenStoreError> {
    let commits = Arc::clone(commits);
    std::thread::Builder::new()
        .name("forge-store-checkpoint".into())
        .spawn(move || checkpoint_when_due(&conn, &commits, &wakes))
        .map_err(|source| OpenStoreError::Spawn {
            thread: "checkpointer",
            source,
        })
}

fn checkpoint_when_due(
    conn: &Connection,
    commits: &CommitCounts,
    wakes: &std::sync::mpsc::Receiver<()>,
) {
    use std::sync::mpsc::RecvTimeoutError;
    let mut waiting_since = None;
    loop {
        let pending = commits.pending();
        if pending == 0 {
            waiting_since = None;
            if wakes.recv().is_err() {
                return;
            }
            continue;
        }
        let since = *waiting_since.get_or_insert_with(std::time::Instant::now);
        let due_in = CHECKPOINT_AFTER.saturating_sub(since.elapsed());
        if pending < CHECKPOINT_AFTER_COMMITS && !due_in.is_zero() {
            match wakes.recv_timeout(due_in) {
                Ok(()) | Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
        let progress = conn.query_row(include_str!("sql/wal/checkpoint.sql"), [], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, i64>(2)?,
            ))
        });
        match progress {
            Ok((0, log_frames, checkpointed_frames)) if checkpointed_frames >= log_frames => {
                commits.checkpointed(pending);
                waiting_since = None;
                continue;
            }
            Ok((busy, log_frames, checkpointed_frames)) => tracing::debug!(
                busy,
                log_frames,
                checkpointed_frames,
                pending,
                "store checkpoint was partial; it stays pending"
            ),
            Err(error) => tracing::warn!(pending, "checkpoint the store: {error}"),
        }
        if matches!(
            wakes.recv_timeout(CHECKPOINT_RETRY),
            Err(RecvTimeoutError::Disconnected)
        ) {
            return;
        }
    }
}

fn fresh_item(new: NewItem, created_at: Timestamp) -> Item {
    Item {
        id: new.id,
        thread_id: new.thread_id,
        position: 0,
        seq: 0,
        run_id: new.run_id,
        parent_id: new.parent_id,
        status: new.status,
        created_at,
        updated_at: created_at,
        kind: new.kind,
    }
}

fn project_name(path: &str) -> String {
    Path::new(path).file_name().map_or_else(
        || path.to_owned(),
        |name| name.to_string_lossy().into_owned(),
    )
}

#[cfg(test)]
#[path = "../tests/lib/unit.rs"]
mod tests;
