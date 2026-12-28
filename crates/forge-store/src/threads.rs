use crate::error::AtStep as _;
use crate::error::{Staged, StorageError, operation_error};
use crate::writer::{UpdateThreadFailure, WriteFailure};
use crate::{CreateThreadError, Snapshot, Store, read};
use artisan_api::{
    CreateProject, CreateThread, Envelope, Item, ItemId, Project, ProjectId, Run, RunId, Seq,
    Thread, ThreadId, UpdateThread,
};

pub const MAX_LIVE_PROJECTS: usize = 1000;
pub const MAX_PROJECT_PATH_BYTES: usize = 4096;
pub const MAX_PROJECT_NAME_BYTES: usize = 256;
pub const STATE_BYTES: usize = 24 * 1024 * 1024;
const STATE_THREADS: u32 = 100;
const PINNED_THREADS: usize = 200;
pub(crate) const LIVE_RUNS: usize = 400;

#[derive(Debug, thiserror::Error)]
pub enum StreamReplayError {
    #[error("seed the event stream at seq {since}")]
    Seed {
        since: Seq,
        #[source]
        source: Box<StorageError>,
    },
    #[error(transparent)]
    Backlog(#[from] ChangesSinceError),
}

#[derive(Debug, thiserror::Error)]
pub enum CreateEditorThreadError {
    #[error(transparent)]
    Create(#[from] CreateThreadError),
    #[error(transparent)]
    Remember(#[from] crate::SetSettingError),
}

#[derive(Debug, thiserror::Error)]
pub enum CreateProjectFailure {
    #[error("Forge already has {limit} projects")]
    TooMany { limit: usize },
    #[error("the project path is {bytes} bytes; the limit is 4096")]
    PathTooLong { bytes: usize },
    #[error("the project name is {bytes} bytes; the limit is 256")]
    NameTooLong { bytes: usize },
    #[error(transparent)]
    Storage(#[from] StorageError),
}

operation_error!(CreateProjectError(CreateProjectFailure), "create project {project}", project: ProjectId);
operation_error!(SetProjectWebUrlError(StorageError), "save the repository address of project {project}", project: ProjectId);
operation_error!(RemoveProjectError(StorageError), "remove project {project}", project: ProjectId);
operation_error!(UpdateThreadError(UpdateThreadFailure), "update thread {thread}", thread: ThreadId);
#[derive(Debug, thiserror::Error)]
pub enum ReplaceTitleFailure {
    #[error(
        "the title is {bytes} bytes; the limit is {}",
        crate::writer::MAX_TITLE_BYTES
    )]
    TooLong { bytes: usize },
    #[error(transparent)]
    Storage(#[from] StorageError),
}

operation_error!(ReplaceTitleError(ReplaceTitleFailure), "replace the title of thread {thread}", thread: ThreadId);
operation_error!(
    ThreadsPageError(read::ThreadsPageFailure),
    "page the threads"
);
operation_error!(MarkUnreadError(WriteFailure), "mark thread {thread} unread", thread: ThreadId);
operation_error!(SettleThreadError(WriteFailure), "settle thread {thread} at seq {seq}", thread: ThreadId, seq: Seq);
operation_error!(UpsertRunError(WriteFailure), "save run {run} of thread {thread}", run: RunId, thread: ThreadId);
operation_error!(
    StateError(StorageError),
    "read the state a client starts from"
);
operation_error!(ChangesSinceError(StorageError), "read the changes since seq {since}", since: Seq);
operation_error!(
    ReadsGetThroughError(StorageError),
    "read the newest seq to prove reads get through"
);
operation_error!(
    ActivityError(StorageError),
    "summarize the activity of visible threads"
);
operation_error!(
    SettledThreadsError(StorageError),
    "count the settled threads"
);
operation_error!(ReadProjectsError(StorageError), "list the projects");
operation_error!(ReadProjectError(StorageError), "read project {project}", project: ProjectId);
operation_error!(ReadThreadError(StorageError), "read thread {thread}", thread: ThreadId);
operation_error!(ReadThreadPairError(StorageError), "read caller {caller} and target thread {target}", caller: ThreadId, target: ThreadId);
operation_error!(ReadThreadWithGoalError(crate::ContentError), "read thread {thread} and its current goal", thread: ThreadId);
operation_error!(ReadThreadWithRunError(StorageError), "read thread {thread} and its latest run", thread: ThreadId);
operation_error!(ReadRunError(StorageError), "read run {run}", run: RunId);
operation_error!(ChildLaunchRunError(StorageError), "read the last run of child {thread} or its parent {parent}", thread: ThreadId, parent: ThreadId);
operation_error!(LatestRunError(StorageError), "read the latest run of thread {thread}", thread: ThreadId);
operation_error!(InspectorError(crate::ContentError), "summarize thread {thread} for the inspector", thread: ThreadId);
operation_error!(ThreadTitlesError(StorageError), "read the thread titles");
operation_error!(ThreadIdsError(StorageError), "read the thread ids");
operation_error!(AgentThreadsError(StorageError), "read the agent threads of thread {thread}", thread: ThreadId);
operation_error!(
    AgentSnapshotError(crate::ContentError),
    "read the agent snapshot"
);
operation_error!(LookupAgentItemError(StorageError), "look up agent by task or thread {id}", id: String);
operation_error!(LookupAgentItemsError(StorageError), "look up agent items");
operation_error!(WorkingAgentsError(StorageError), "read the working agents");
operation_error!(ChildContextError(StorageError), "read configuration and waiting state for child thread {thread}", thread: ThreadId);
operation_error!(ChildActivityError(StorageError), "read input, latest run and retry state for child thread {thread}", thread: ThreadId);
operation_error!(ChildResultError(crate::ContentError), "read the run and final reply of child thread {thread}", thread: ThreadId);
operation_error!(SettlingAgentError(StorageError), "read the task and waiting state for child thread {thread}", thread: ThreadId);
operation_error!(RemoteAgentsError(StorageError), "read the agents thread {thread} runs on other machines", thread: ThreadId);
operation_error!(LastReplyError(crate::ContentError), "read the last reply of thread {thread}", thread: ThreadId);
operation_error!(AwaitsUserError(StorageError), "read whether thread {thread} waits on the user", thread: ThreadId);

operation_error!(TokenHistoryError(StorageError), "read token history through {now}", now: artisan_api::Timestamp);

#[derive(Debug)]
pub struct LaunchInputs {
    pub carried: Vec<crate::Carried>,
    pub history: Option<LaunchRun>,
}

#[derive(Debug, thiserror::Error)]
pub enum LaunchInputsError {
    #[error(transparent)]
    Carried(#[from] crate::CarriedItemsError),
    #[error(transparent)]
    Previous(#[from] LatestRunError),
    #[error(transparent)]
    Child(#[from] ChildLaunchRunError),
}

#[derive(Debug)]
pub enum LaunchRun {
    Previous(Run),
    Parent(Run),
}

#[derive(Clone, Debug)]
pub enum AgentReply {
    Inline(String),
    Stored {
        source: artisan_api::ContentRef,
        text: String,
    },
}

impl AgentReply {
    #[must_use]
    pub fn matches(&self, stored: &artisan_api::TextContent) -> bool {
        match (self, stored) {
            (Self::Stored { source, .. }, artisan_api::TextContent::Stored(reference)) => {
                source == reference
            }
            (Self::Inline(text), artisan_api::TextContent::Inline(value)) => text == value,
            (Self::Inline(_), artisan_api::TextContent::Stored(_))
            | (Self::Stored { .. }, artisan_api::TextContent::Inline(_)) => false,
        }
    }

    #[must_use]
    pub fn into_text(self) -> String {
        match self {
            Self::Inline(text) | Self::Stored { text, .. } => text,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub enum WorkspaceQuery {
    Full,
    Compact,
    Sidebar,
    Resume(Seq),
}

#[derive(Debug)]
pub struct WorkspaceSnapshot {
    pub snapshot: Snapshot,
    pub resumed_from: Option<Seq>,
    pub waiting: Vec<artisan_api::PendingItem>,
    pub turn_holders: Vec<artisan_api::PendingItem>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChildActivity {
    WaitingForUser,
    RunnableInput,
    Working,
    Done,
    Cancelled,
    Failed(Option<String>),
}

#[derive(Debug)]
pub struct ChildContext {
    pub config: Option<artisan_api::EngineConfig>,
    pub awaits_user: bool,
}

#[derive(Clone, Debug)]
pub struct ChildStateSnapshot {
    pub activity: ChildActivity,
    pub last_reply: Option<AgentReply>,
}

#[derive(Debug)]
pub struct SettlingAgent {
    pub item: Item,
    pub config: artisan_api::EngineConfig,
    pub awaits_user: bool,
}

#[derive(Clone, Debug)]
pub struct LocalAgentSnapshot {
    pub thread: Thread,
    pub item: Item,
    pub state: ChildStateSnapshot,
    pub task: Option<String>,
}

#[derive(Clone, Debug)]
pub struct RemoteAgentSnapshot {
    pub item: Item,
    pub task: Option<String>,
    pub result: Option<String>,
}

#[derive(Clone, Debug)]
pub struct ParentAgentsSnapshot {
    pub local: Vec<LocalAgentSnapshot>,
    pub remote: Vec<RemoteAgentSnapshot>,
}

#[derive(Clone, Debug)]
pub enum AgentSnapshotTarget {
    Local { item_id: ItemId, child: ThreadId },
    Remote { item_id: ItemId },
}

#[derive(Clone, Debug)]
pub struct WatchedLocalAgentSnapshot {
    pub item: Option<Item>,
    pub thread: Option<Thread>,
    pub state: ChildStateSnapshot,
    pub task: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WatchedAgent {
    pub agent: ItemId,
    pub machine: artisan_api::SenderMachine,
    pub thread: ThreadId,
    pub state: artisan_api::AgentState,
}

#[derive(Clone, Debug)]
pub struct WatchedRemoteAgentSnapshot {
    pub item: Option<Item>,
    pub task: Option<String>,
    pub result: Option<String>,
}

#[derive(Clone, Debug)]
pub enum AgentSnapshot {
    Local(Box<WatchedLocalAgentSnapshot>),
    Remote(Box<WatchedRemoteAgentSnapshot>),
}

fn requested_items(
    conn: &rusqlite::Connection,
    ids: &[ItemId],
    mut receive: impl FnMut(usize, Item),
) -> Result<(), StorageError> {
    if ids.len() < 3 {
        for (index, id) in ids.iter().enumerate() {
            if let Some(item) = read::item(conn, id)? {
                receive(index, item);
            }
        }
        return Ok(());
    }
    let step = "items/requested.sql";
    let mut statement = conn
        .prepare_cached(include_str!("sql/items/requested.sql"))
        .at(step)?;
    let mut rows = statement.query([read::to_body(ids)?]).at(step)?;
    while let Some(row) = rows.next().at(step)? {
        let index: usize = row.get(4).at(step)?;
        receive(index, read::item_row(row).at(step)?);
    }
    Ok(())
}

fn requested_children(
    conn: &rusqlite::Connection,
    ids: Vec<ItemId>,
    found: &mut [Option<Item>],
) -> Result<(), StorageError> {
    let (slots, children): (Vec<_>, Vec<_>) = ids
        .into_iter()
        .enumerate()
        .filter(|(index, _)| found[*index].is_none())
        .map(|(index, id)| (index, ThreadId(id.0)))
        .unzip();
    if children.len() < 3 {
        for (slot, child) in slots.into_iter().zip(children) {
            if let Some(thread) = read::thread(conn, &child)?
                && let Some(agent) = thread.spawned_by
            {
                found[slot] = read::item(conn, &agent)?;
            }
        }
        return Ok(());
    }
    let step = "items/requested_children.sql";
    let mut statement = conn
        .prepare_cached(include_str!("sql/items/requested_children.sql"))
        .at(step)?;
    let mut rows = statement.query([read::to_body(&children)?]).at(step)?;
    let mut positions = Vec::with_capacity(children.len());
    let mut tasks = Vec::with_capacity(children.len());
    while let Some(row) = rows.next().at(step)? {
        let index: usize = row.get(0).at(step)?;
        let child = read::json_column::<Thread>(row, 1)
            .at(step)?
            .map_err(StorageError::decode::<Thread>)?;
        if let Some(agent) = child.spawned_by {
            positions.push(slots[index]);
            tasks.push(agent);
        }
    }
    requested_items(conn, &tasks, |index, item| {
        found[positions[index]] = Some(item);
    })
}

fn thread_with_depth(
    conn: &rusqlite::Connection,
    id: &ThreadId,
    limit: usize,
) -> Result<Option<(Thread, usize)>, ReadThreadError> {
    let load = |thread: &ThreadId| {
        read::thread(conn, thread).map_err(|cause| ReadThreadError {
            thread: thread.clone(),
            cause: Box::new(cause),
        })
    };
    let Some(thread) = load(id)? else {
        return Ok(None);
    };
    let mut current = &thread;
    let mut ancestor;
    let mut depth = 0;
    while depth < limit && current.spawned_by.is_some() {
        depth += 1;
        if depth == limit {
            break;
        }
        let Some(parent) = &current.parent_thread_id else {
            break;
        };
        let Some(next) = load(parent)? else {
            break;
        };
        ancestor = next;
        current = &ancestor;
    }
    Ok(Some((thread, depth)))
}

impl Store {
    pub async fn token_history(&self) -> Result<Vec<artisan_api::TokenBucket>, TokenHistoryError> {
        let now = self.now();
        self.read(move |conn| {
            read::many(
                conn,
                "runs/usage.sql",
                include_str!("sql/runs/usage.sql"),
                [now],
            )
        })
        .await
        .map_err(|cause| TokenHistoryError {
            now,
            cause: Box::new(cause),
        })
    }

    pub async fn create_project(
        &self,
        request: CreateProject,
    ) -> Result<Project, CreateProjectError> {
        let project = request.id.clone();
        self.write(move |tx| {
            if request.path.len() > MAX_PROJECT_PATH_BYTES {
                return Err(CreateProjectFailure::PathTooLong {
                    bytes: request.path.len(),
                });
            }
            if let Some(name) = request
                .name
                .as_ref()
                .filter(|name| name.len() > MAX_PROJECT_NAME_BYTES)
            {
                return Err(CreateProjectFailure::NameTooLong { bytes: name.len() });
            }
            if let Some(existing) = read::project(tx, &request.id)? {
                return Ok(existing);
            }
            let live: usize = tx
                .query_row(include_str!("sql/state/live_projects.sql"), [], |row| {
                    row.get(0)
                })
                .at("state/live_projects.sql")?;
            if live >= MAX_LIVE_PROJECTS {
                return Err(CreateProjectFailure::TooMany {
                    limit: MAX_LIVE_PROJECTS,
                });
            }
            let name = request
                .name
                .unwrap_or_else(|| crate::project_name(&request.path));
            Ok(tx.write_project(Project {
                id: request.id,
                path: request.path,
                name,
                seq: 0,
                created_at: tx.created_at(),
                removed: false,
                web_url: None,
            })?)
        })
        .await
        .map_err(|cause| CreateProjectError {
            project,
            cause: Box::new(cause),
        })
    }

    pub async fn set_project_web_url(
        &self,
        id: &ProjectId,
        web_url: Option<String>,
    ) -> Result<(), SetProjectWebUrlError> {
        let project = id.clone();
        let id = id.clone();
        self.write(move |tx| {
            if let Some(project) = read::project(tx, &id)?
                && !project.removed
                && project.web_url != web_url
            {
                tx.write_project(Project { web_url, ..project })?;
            }
            Ok(())
        })
        .await
        .map_err(|cause| SetProjectWebUrlError {
            project,
            cause: Box::new(cause),
        })
    }

    pub async fn remove_project(
        &self,
        id: &ProjectId,
    ) -> Result<Option<Project>, RemoveProjectError> {
        let project = id.clone();
        let id = id.clone();
        self.write(move |tx| {
            let Some(mut project) = read::project(tx, &id)? else {
                return Ok(None);
            };
            if project.removed {
                return Ok(Some(project));
            }
            project.removed = true;
            tx.write_project(project).map(Some)
        })
        .await
        .map_err(|cause| RemoveProjectError {
            project,
            cause: Box::new(cause),
        })
    }

    pub async fn create_thread(&self, request: CreateThread) -> Result<Thread, CreateThreadError> {
        self.create_thread_with(request, |_, thread| thread).await
    }

    pub async fn create_editor_thread(
        &self,
        request: CreateThread,
    ) -> Result<Thread, CreateEditorThreadError> {
        if request.parent_thread_id.is_some() || request.spawned_by.is_some() {
            return Ok(self.create_thread(request).await?);
        }
        let key = artisan_api::LAST_PROJECT_KEY;
        let (thread, selected) = self
            .create_thread_with(request, move |tx, thread| {
                let selected = read::setting(tx, key).map(|previous| {
                    previous.as_ref().and_then(serde_json::Value::as_str)
                        == Some(thread.project_id.as_str())
                });
                (thread, selected)
            })
            .await?;
        let current = selected.map_err(|source| crate::SetSettingError {
            key: key.to_owned(),
            cause: Box::new(source.into()),
        })?;
        if !current {
            self.set_setting(
                key.to_owned(),
                serde_json::Value::String(thread.project_id.as_str().to_owned()),
            )
            .await?;
        }
        Ok(thread)
    }

    async fn create_thread_with<T: Send + 'static>(
        &self,
        request: CreateThread,
        finish: impl FnOnce(&rusqlite::Connection, Thread) -> T + Send + 'static,
    ) -> Result<T, CreateThreadError> {
        let thread = request.id.clone();
        self.write(move |tx| {
            let created = tx.create_thread(request, None).map_err(Staged::Failed)?;
            Ok(finish(tx, created))
        })
        .await
        .map_err(|staged| match staged {
            Staged::Failed(error) => error,
            Staged::Storage(source) => CreateThreadError::Storage { thread, source },
        })
    }

    pub async fn update_thread(
        &self,
        id: &ThreadId,
        update: UpdateThread,
    ) -> Result<Option<Thread>, UpdateThreadError> {
        self.update_thread_with_previous_permissions(id, update)
            .await
            .map(|edited| edited.map(|(thread, _)| thread))
    }

    pub async fn update_thread_with_previous_permissions(
        &self,
        id: &ThreadId,
        update: UpdateThread,
    ) -> Result<Option<(Thread, artisan_api::Permissions)>, UpdateThreadError> {
        let thread = id.clone();
        let id = id.clone();
        self.write(move |tx| tx.update_thread(&id, update))
            .await
            .map_err(|cause| UpdateThreadError {
                thread,
                cause: Box::new(cause),
            })
    }

    pub async fn replace_thread_title(
        &self,
        id: &ThreadId,
        expected: Option<String>,
        title: String,
    ) -> Result<Option<Thread>, ReplaceTitleError> {
        let thread = id.clone();
        let id = id.clone();
        self.write(move |tx| {
            if let Some(bytes) = crate::writer::title_too_long(Some(&title)) {
                return Err(ReplaceTitleFailure::TooLong { bytes });
            }
            let Some(mut thread) = read::thread(tx, &id)? else {
                return Ok(None);
            };
            if thread.title != expected {
                return Ok(None);
            }
            if thread.title.as_ref() == Some(&title) {
                return Ok(Some(thread));
            }
            thread.title = Some(title);
            Ok(Some(tx.write_thread_metadata(thread)?))
        })
        .await
        .map_err(|cause| ReplaceTitleError {
            thread,
            cause: Box::new(cause),
        })
    }

    pub async fn threads_page(
        &self,
        query: artisan_api::ThreadsQuery,
    ) -> Result<artisan_api::ThreadsPage, ThreadsPageError> {
        self.threads_page_with(query, read::RunInclusion::All).await
    }

    pub async fn threads_page_compact(
        &self,
        query: artisan_api::ThreadsQuery,
    ) -> Result<artisan_api::ThreadsPage, ThreadsPageError> {
        self.threads_page_with(query, read::RunInclusion::ActiveOnly)
            .await
    }

    async fn threads_page_with(
        &self,
        query: artisan_api::ThreadsQuery,
        runs: read::RunInclusion,
    ) -> Result<artisan_api::ThreadsPage, ThreadsPageError> {
        self.read(move |conn| {
            let tx = conn.unchecked_transaction().at("begin a read snapshot")?;
            let page = read::threads_page(&tx, &query, runs)?;
            tx.commit().at("end the read snapshot")?;
            Ok(page)
        })
        .await
        .map_err(|cause| ThreadsPageError {
            cause: Box::new(cause),
        })
    }

    pub async fn mark_unread(&self, id: &ThreadId) -> Result<Option<Thread>, MarkUnreadError> {
        let thread = id.clone();
        let id = id.clone();
        self.write(move |tx| {
            let Some(mut thread) = read::thread(tx, &id)? else {
                return Ok(None);
            };
            if thread.marked_unread {
                return Ok(Some(thread));
            }
            thread.marked_unread = true;
            Ok(Some(tx.write_thread_metadata(thread)?))
        })
        .await
        .map_err(|cause| MarkUnreadError {
            thread,
            cause: Box::new(cause),
        })
    }

    pub async fn settle_thread(
        &self,
        id: &ThreadId,
        observed_seq: Seq,
    ) -> Result<Option<Thread>, SettleThreadError> {
        let thread = id.clone();
        let id = id.clone();
        self.write(move |tx| {
            let Some(original) = read::thread(tx, &id)? else {
                return Ok(None);
            };
            let mut thread = original.clone();
            if observed_seq >= thread.activity_seq {
                if read::latest_run(tx, &id)?.is_some_and(|run| run.status().is_live())
                    || thread.background_work
                {
                    return Ok(Some(thread));
                }
                tx.clear_pending(&mut thread)?;
                thread.settled_seq = thread.activity_seq;
            } else {
                thread.settled_seq = thread.settled_seq.max(observed_seq);
            }
            Ok(Some(tx.save_thread_edit(&original, thread)?))
        })
        .await
        .map_err(|cause| SettleThreadError {
            thread,
            seq: observed_seq,
            cause: Box::new(cause),
        })
    }

    pub async fn upsert_run(&self, run: Run) -> Result<Run, UpsertRunError> {
        let (id, thread) = (run.id.clone(), run.thread_id.clone());
        self.write(move |tx| tx.upsert_run(run, None))
            .await
            .map_err(|cause| UpsertRunError {
                run: id,
                thread,
                cause: Box::new(cause),
            })
    }

    pub async fn state(&self) -> Result<Snapshot, StateError> {
        self.state_with(WorkspaceQuery::Full, |_, snapshot, _| Ok(snapshot))
            .await
    }

    pub async fn state_compact(&self) -> Result<Snapshot, StateError> {
        self.state_with(WorkspaceQuery::Compact, |_, snapshot, _| Ok(snapshot))
            .await
    }

    pub async fn resume_state(&self, since: Seq) -> Result<(Snapshot, Option<Seq>), StateError> {
        self.state_with(WorkspaceQuery::Resume(since), |_, snapshot, cursor| {
            Ok((snapshot, cursor))
        })
        .await
    }

    pub async fn workspace(&self, query: WorkspaceQuery) -> Result<WorkspaceSnapshot, StateError> {
        self.state_with(query, |conn, snapshot, resumed_from| {
            Ok(WorkspaceSnapshot {
                snapshot,
                resumed_from,
                waiting: read::items_awaiting_user(conn)?,
                turn_holders: read::items_holding_the_turn(conn)?,
            })
        })
        .await
    }

    async fn state_with<T: Send + 'static>(
        &self,
        query: WorkspaceQuery,
        finish: fn(&rusqlite::Connection, Snapshot, Option<Seq>) -> Result<T, StorageError>,
    ) -> Result<T, StateError> {
        self.read(move |conn| {
            let tx = conn.unchecked_transaction().at("begin a read snapshot")?;
            let checkpoint = crate::rollbacks::checkpoint(&tx)?;
            let (snapshot, resumed_from) = match query {
                WorkspaceQuery::Resume(since)
                    if since <= checkpoint.head && checkpoint.rollback.is_none() =>
                {
                    (
                        Snapshot {
                            head: checkpoint.head,
                            projects: Vec::new(),
                            threads: Vec::new(),
                            threads_next: None,
                            runs: Vec::new(),
                            settings: settings(&tx)?,
                            database_rollback: None,
                        },
                        Some(since),
                    )
                }
                WorkspaceQuery::Full
                | WorkspaceQuery::Compact
                | WorkspaceQuery::Sidebar
                | WorkspaceQuery::Resume(_) => (snapshot(&tx, checkpoint, query)?, None),
            };
            let result = finish(&tx, snapshot, resumed_from)?;
            tx.commit().at("end the read snapshot")?;
            Ok(result)
        })
        .await
        .map_err(|cause| StateError {
            cause: Box::new(cause),
        })
    }

    pub async fn reads_get_through(&self) -> Result<(), ReadsGetThroughError> {
        self.read(|conn| read::max_seq(conn).map(drop))
            .await
            .map_err(|cause| ReadsGetThroughError {
                cause: Box::new(cause),
            })
    }

    pub async fn activity(&self) -> Result<artisan_api::Activity, ActivityError> {
        self.read(|conn| {
            conn.query_row(include_str!("sql/state/activity.sql"), [], |row| {
                Ok(artisan_api::Activity {
                    unread: row.get(0)?,
                    running: row.get(1)?,
                    questions: row.get(2)?,
                    stopped: row.get(3)?,
                })
            })
            .at("state/activity.sql")
        })
        .await
        .map_err(|cause| ActivityError {
            cause: Box::new(cause),
        })
    }

    pub async fn settled_threads(&self) -> Result<u32, SettledThreadsError> {
        self.read(read::settled_threads)
            .await
            .map_err(|cause| SettledThreadsError {
                cause: Box::new(cause),
            })
    }

    pub async fn changes_since(
        &self,
        since: Seq,
        limit: usize,
    ) -> Result<Option<Vec<Envelope>>, ChangesSinceError> {
        self.read(move |conn| read::changes_since(conn, since, limit, false, None))
            .await
            .map_err(|cause| ChangesSinceError {
                since,
                cause: Box::new(cause),
            })
    }

    pub async fn stream_replay(
        &self,
        since: Seq,
        limit: usize,
        summary: bool,
        observed: Option<ThreadId>,
    ) -> Result<(read::StreamSeed, Option<Vec<Envelope>>), StreamReplayError> {
        self.read(move |conn| {
            let seed = read::stream_seed(conn, since)?;
            let backlog = read::changes_since(conn, since, limit, summary, observed.as_ref())
                .map_err(Staged::Failed)?;
            Ok((seed, backlog))
        })
        .await
        .map_err(|error| match error {
            Staged::Storage(source) => StreamReplayError::Seed {
                since,
                source: Box::new(source),
            },
            Staged::Failed(cause) => ChangesSinceError {
                since,
                cause: Box::new(cause),
            }
            .into(),
        })
    }

    pub async fn changes_since_scoped(
        &self,
        since: Seq,
        limit: usize,
        summary: bool,
        observed: Option<ThreadId>,
    ) -> Result<Option<Vec<Envelope>>, ChangesSinceError> {
        self.read(move |conn| read::changes_since(conn, since, limit, summary, observed.as_ref()))
            .await
            .map_err(|cause| ChangesSinceError {
                since,
                cause: Box::new(cause),
            })
    }

    pub async fn projects(&self) -> Result<Vec<Project>, ReadProjectsError> {
        self.read(|conn| {
            read::many(
                conn,
                "state/projects.sql",
                include_str!("sql/state/projects.sql"),
                [],
            )
        })
        .await
        .map_err(|cause| ReadProjectsError {
            cause: Box::new(cause),
        })
    }

    pub async fn project(&self, id: &ProjectId) -> Result<Option<Project>, ReadProjectError> {
        let project = id.clone();
        let id = id.clone();
        self.read(move |conn| read::project(conn, &id))
            .await
            .map_err(|cause| ReadProjectError {
                project,
                cause: Box::new(cause),
            })
    }

    pub async fn thread(&self, id: &ThreadId) -> Result<Option<Thread>, ReadThreadError> {
        let thread = id.clone();
        let id = id.clone();
        self.read(move |conn| read::thread(conn, &id))
            .await
            .map_err(|cause| ReadThreadError {
                thread,
                cause: Box::new(cause),
            })
    }

    pub async fn thread_pair(
        &self,
        caller: &ThreadId,
        target: &ThreadId,
    ) -> Result<Option<(Thread, Option<Thread>)>, ReadThreadPairError> {
        let from = caller.clone();
        let to = target.clone();
        self.read(move |conn| read::thread_pair(conn, &from, &to))
            .await
            .map_err(|cause| ReadThreadPairError {
                caller: caller.clone(),
                target: target.clone(),
                cause: Box::new(cause),
            })
    }

    pub async fn thread_with_goal(
        &self,
        id: &ThreadId,
    ) -> Result<Option<(Thread, Option<artisan_api::ThreadGoal>)>, ReadThreadWithGoalError> {
        let requested = id.clone();
        self.read(move |conn| read::thread_with_goal(conn, &requested))
            .await
            .map_err(|cause| ReadThreadWithGoalError {
                thread: id.clone(),
                cause: Box::new(cause),
            })
    }

    pub async fn thread_with_latest_run(
        &self,
        id: &ThreadId,
    ) -> Result<Option<(Thread, Option<Run>)>, ReadThreadWithRunError> {
        let requested = id.clone();
        self.read(move |conn| read::thread_with_latest_run(conn, &requested))
            .await
            .map_err(|cause| ReadThreadWithRunError {
                thread: id.clone(),
                cause: Box::new(cause),
            })
    }

    pub async fn thread_with_agent_depth(
        &self,
        id: &ThreadId,
        limit: usize,
    ) -> Result<Option<(Thread, usize)>, ReadThreadError> {
        let start = id.clone();
        self.read(move |conn| Ok::<_, StorageError>(thread_with_depth(conn, &start, limit)))
            .await
            .map_err(|cause| ReadThreadError {
                thread: id.clone(),
                cause: Box::new(cause),
            })?
    }

    pub async fn run(&self, id: &RunId) -> Result<Option<Run>, ReadRunError> {
        let run = id.clone();
        let id = id.clone();
        self.read(move |conn| read::run(conn, &id))
            .await
            .map_err(|cause| ReadRunError {
                run,
                cause: Box::new(cause),
            })
    }

    pub async fn latest_run(&self, thread_id: &ThreadId) -> Result<Option<Run>, LatestRunError> {
        let thread = thread_id.clone();
        let thread_id = thread_id.clone();
        self.read(move |conn| read::latest_run(conn, &thread_id))
            .await
            .map_err(|cause| LatestRunError {
                thread,
                cause: Box::new(cause),
            })
    }

    pub async fn launch_inputs(
        &self,
        thread: &ThreadId,
        parent: Option<&ThreadId>,
    ) -> Result<LaunchInputs, LaunchInputsError> {
        let id = thread.clone();
        let parent = parent.cloned();
        self.read(move |conn| {
            let carried = read::carried(conn, &id)?;
            let history = match parent {
                Some(parent) => read::child_launch_run(conn, &id, &parent).map_err(|cause| {
                    Staged::Failed(LaunchInputsError::Child(ChildLaunchRunError {
                        thread: id,
                        parent,
                        cause: Box::new(cause),
                    }))
                })?,
                None => read::latest_run(conn, &id)
                    .map_err(|cause| {
                        Staged::Failed(LaunchInputsError::Previous(LatestRunError {
                            thread: id,
                            cause: Box::new(cause),
                        }))
                    })?
                    .map(LaunchRun::Previous),
            };
            Ok(LaunchInputs { carried, history })
        })
        .await
        .map_err(|error| match error {
            Staged::Failed(error) => error,
            Staged::Storage(cause) => LaunchInputsError::Carried(crate::CarriedItemsError {
                thread: thread.clone(),
                cause: Box::new(cause),
            }),
        })
    }

    pub async fn child_launch_run(
        &self,
        thread: &ThreadId,
        parent: &ThreadId,
    ) -> Result<Option<LaunchRun>, ChildLaunchRunError> {
        let child = thread.clone();
        let fallback = parent.clone();
        self.read(move |conn| read::child_launch_run(conn, &child, &fallback))
            .await
            .map_err(|cause| ChildLaunchRunError {
                thread: thread.clone(),
                parent: parent.clone(),
                cause: Box::new(cause),
            })
    }

    pub async fn inspector(
        &self,
        thread: &ThreadId,
    ) -> Result<artisan_api::InspectorSummary, InspectorError> {
        self.inspector_since(thread, None).await
    }

    pub async fn inspector_since(
        &self,
        thread: &ThreadId,
        known_outline: Option<Seq>,
    ) -> Result<artisan_api::InspectorSummary, InspectorError> {
        let id = thread.clone();
        let thread = thread.clone();
        self.read(move |conn| read::inspector(conn, &id, known_outline))
            .await
            .map_err(|cause| InspectorError {
                thread,
                cause: Box::new(cause),
            })
    }

    pub async fn thread_titles(
        &self,
        message: Option<&str>,
    ) -> Result<Vec<(ThreadId, String)>, ThreadTitlesError> {
        const MAX_FILTER_BYTES: usize = 1024;
        let filter = message
            .filter(|text| text.len() <= MAX_FILTER_BYTES)
            .map(str::to_owned);
        self.read(move |conn| {
            let (step, sql) = match filter {
                Some(_) => (
                    "state/mentioned_titles.sql",
                    include_str!("sql/state/mentioned_titles.sql"),
                ),
                None => ("state/titles.sql", include_str!("sql/state/titles.sql")),
            };
            let mut statement = conn.prepare_cached(sql).at(step)?;
            let message = filter.as_deref().map(str::as_bytes);

            let rows = statement
                .query_map(rusqlite::params_from_iter(message), |row| {
                    Ok((ThreadId::from(row.get::<_, String>(0)?), row.get(1)?))
                })
                .at(step)?;
            rows.collect::<rusqlite::Result<Vec<_>>>().at(step)
        })
        .await
        .map_err(|cause| ThreadTitlesError {
            cause: Box::new(cause),
        })
    }

    pub async fn thread_ids(&self) -> Result<Vec<ThreadId>, ThreadIdsError> {
        self.read(move |conn| {
            let mut statement = conn
                .prepare_cached(include_str!("sql/state/thread_ids.sql"))
                .at("state/thread_ids.sql")?;
            let rows = statement
                .query_map([], |row| Ok(ThreadId::from(row.get::<_, String>(0)?)))
                .at("state/thread_ids.sql")?;
            rows.collect::<rusqlite::Result<Vec<_>>>()
                .at("state/thread_ids.sql")
        })
        .await
        .map_err(|cause| ThreadIdsError {
            cause: Box::new(cause),
        })
    }

    pub async fn agent_threads(&self, parent: &ThreadId) -> Result<Vec<Thread>, AgentThreadsError> {
        let thread = parent.clone();
        let parent = parent.clone();
        self.read(move |conn| read::agent_threads(conn, &parent))
            .await
            .map_err(|cause| AgentThreadsError {
                thread,
                cause: Box::new(cause),
            })
    }

    pub async fn agent_tree(&self, root: &ThreadId) -> Result<Vec<ThreadId>, AgentThreadsError> {
        let thread = root.clone();
        let root = root.clone();
        self.read(move |conn| read::agent_tree(conn, &root))
            .await
            .map_err(|cause| AgentThreadsError {
                thread,
                cause: Box::new(cause),
            })
    }

    pub async fn parent_agents_snapshot(
        &self,
        parent: &ThreadId,
    ) -> Result<ParentAgentsSnapshot, AgentSnapshotError> {
        let parent = parent.clone();
        self.read(move |conn| {
            let tx = conn.unchecked_transaction().at("begin a read snapshot")?;
            let mut children = read::ChildStates::new(&tx);
            let mut local = Vec::new();
            let mut add_local =
                |thread: Thread, item: Item, waiting: bool| -> Result<(), crate::ContentError> {
                    let state = children.snapshot(&thread.id, waiting)?;
                    let task = read::resolve_agent_task(&tx, &item)?;
                    local.push(LocalAgentSnapshot {
                        thread,
                        item,
                        state,
                        task,
                    });
                    Ok(())
                };
            for (thread, item, waiting) in read::local_agents(&tx, &parent)? {
                add_local(thread, item, waiting)?;
            }
            for (thread, item) in crate::daemon::delegated(&tx, &parent)? {
                let waiting = read::awaits_user(&tx, &thread.id)?;
                add_local(thread, item, waiting)?;
            }
            drop(children);
            let mut remote = Vec::new();
            for item in read::remote_agents(&tx, &parent)? {
                let task = read::resolve_agent_task(&tx, &item)?;
                let result = read::resolve_remote_result(&tx, &item)?;
                remote.push(RemoteAgentSnapshot { item, task, result });
            }
            tx.commit().at("end the read snapshot")?;
            Ok::<_, crate::ContentError>(ParentAgentsSnapshot { local, remote })
        })
        .await
        .map_err(|cause| AgentSnapshotError {
            cause: Box::new(cause),
        })
    }

    pub async fn lookup_agent_item(&self, id: &str) -> Result<Option<Item>, LookupAgentItemError> {
        let requested = ItemId::from(id);
        self.read(move |conn| {
            if let Some(task) = read::item(conn, &requested)? {
                return Ok(Some(task));
            }
            let step = "items/child_task.sql";
            let mut statement = conn
                .prepare_cached(include_str!("sql/items/child_task.sql"))
                .at(step)?;
            let mut rows = statement.query([requested.as_str()]).at(step)?;
            let Some(row) = rows.next().at(step)? else {
                return Ok(None);
            };
            let child = read::json_column::<Thread>(row, 4)
                .at(step)?
                .map_err(StorageError::decode::<Thread>)?;
            if child.spawned_by.is_none()
                || matches!(row.get_ref(1).at(step)?, rusqlite::types::ValueRef::Null)
            {
                return Ok(None);
            }
            read::item_row(row).at(step).map(Some)
        })
        .await
        .map_err(|cause| LookupAgentItemError {
            id: id.to_owned(),
            cause: Box::new(cause),
        })
    }

    pub async fn lookup_agent_items(
        &self,
        ids: &[String],
    ) -> Result<Vec<Option<Item>>, LookupAgentItemsError> {
        let ids: Vec<_> = ids.iter().cloned().map(ItemId).collect();
        self.read(move |conn| {
            let tx = conn.unchecked_transaction().at("begin a read snapshot")?;
            let mut found = vec![None; ids.len()];
            requested_items(&tx, &ids, |index, item| found[index] = Some(item))?;
            requested_children(&tx, ids, &mut found)?;
            tx.commit().at("end the read snapshot")?;
            Ok::<_, StorageError>(found)
        })
        .await
        .map_err(|cause| LookupAgentItemsError {
            cause: Box::new(cause),
        })
    }

    pub async fn agent_snapshots(
        &self,
        targets: impl Into<std::sync::Arc<[AgentSnapshotTarget]>>,
    ) -> Result<Vec<AgentSnapshot>, AgentSnapshotError> {
        let targets = targets.into();
        self.read(move |conn| {
            let tx = conn.unchecked_transaction().at("begin a read snapshot")?;
            let mut children = read::ChildStates::new(&tx);
            let mut snapshots = Vec::with_capacity(targets.len());
            for target in targets.iter() {
                match target {
                    AgentSnapshotTarget::Local { item_id, child } => {
                        let (item, thread, waiting) = children.watched_agent(item_id, child)?;
                        let state = children.snapshot(child, waiting)?;
                        let task = item
                            .as_ref()
                            .map(|item| read::resolve_agent_task(&tx, item))
                            .transpose()?
                            .flatten();
                        snapshots.push(AgentSnapshot::Local(Box::new(WatchedLocalAgentSnapshot {
                            item,
                            thread,
                            state,
                            task,
                        })));
                    }
                    AgentSnapshotTarget::Remote { item_id } => {
                        let item = read::item(&tx, item_id)?;
                        let task = item
                            .as_ref()
                            .map(|item| read::resolve_agent_task(&tx, item))
                            .transpose()?
                            .flatten();
                        let result = item
                            .as_ref()
                            .map(|item| read::resolve_remote_result(&tx, item))
                            .transpose()?
                            .flatten();
                        snapshots.push(AgentSnapshot::Remote(Box::new(
                            WatchedRemoteAgentSnapshot { item, task, result },
                        )));
                    }
                }
            }
            drop(children);
            tx.commit().at("end the read snapshot")?;
            Ok::<_, crate::ContentError>(snapshots)
        })
        .await
        .map_err(|cause| AgentSnapshotError {
            cause: Box::new(cause),
        })
    }

    pub async fn child_context(
        &self,
        thread: &ThreadId,
    ) -> Result<ChildContext, ChildContextError> {
        let id = thread.clone();
        self.read(move |conn| read::child_context(conn, &id))
            .await
            .map_err(|cause| ChildContextError {
                thread: thread.clone(),
                cause: Box::new(cause),
            })
    }

    pub async fn child_run_activity(
        &self,
        thread: &ThreadId,
    ) -> Result<ChildActivity, ChildActivityError> {
        let id = thread.clone();
        self.read(move |conn| {
            read::ChildStates::new(conn).activity(&id, || read::continue_pending(conn, &id))
        })
        .await
        .map_err(|cause| ChildActivityError {
            thread: thread.clone(),
            cause: Box::new(cause),
        })
    }

    pub async fn child_run_result(
        &self,
        thread: &ThreadId,
    ) -> Result<ChildStateSnapshot, ChildResultError> {
        let id = thread.clone();
        self.read(move |conn| {
            let mut states = read::ChildStates::new(conn);
            let activity = states.activity(&id, || read::continue_pending(conn, &id))?;
            states.with_reply(&id, activity)
        })
        .await
        .map_err(|cause| ChildResultError {
            thread: thread.clone(),
            cause: Box::new(cause),
        })
    }

    pub async fn settling_agent(
        &self,
        thread: &ThreadId,
    ) -> Result<Option<Box<SettlingAgent>>, SettlingAgentError> {
        let id = thread.clone();
        self.read(move |conn| {
            if let Some(child) = read::thread(conn, &id)?
                && let Some(task) = child.spawned_by
                && let Some((item, awaits_user)) = read::settling_task(conn, &task, &id)?
            {
                Ok(Some(Box::new(SettlingAgent {
                    item,
                    config: child.config,
                    awaits_user,
                })))
            } else {
                Ok(None)
            }
        })
        .await
        .map_err(|cause| SettlingAgentError {
            thread: thread.clone(),
            cause: Box::new(cause),
        })
    }

    pub async fn working_local_agents(&self) -> Result<Vec<ThreadId>, WorkingAgentsError> {
        self.read(|conn| {
            read::many(
                conn,
                "state/working_local_agents.sql",
                include_str!("sql/state/working_local_agents.sql"),
                [],
            )
        })
        .await
        .map_err(|cause| WorkingAgentsError {
            cause: Box::new(cause),
        })
    }

    pub async fn watched_remote_agents(&self) -> Result<Vec<WatchedAgent>, WorkingAgentsError> {
        self.read(|conn| {
            let step = "state/watched_remote_agents.sql";
            let mut query = conn
                .prepare_cached(include_str!("sql/state/watched_remote_agents.sql"))
                .at(step)?;
            let mut rows = query.query([]).at(step)?;
            let mut agents = Vec::new();
            while let Some(row) = rows.next().at(step)? {
                let thread = read::json_column(row, 1)
                    .at(step)?
                    .map_err(StorageError::decode::<ThreadId>)?;
                let machine = read::json_column(row, 2)
                    .at(step)?
                    .map_err(StorageError::decode::<artisan_api::SenderMachine>)?;
                let status = read::json_column(row, 3)
                    .at(step)?
                    .map_err(StorageError::decode::<artisan_api::Status>)?;
                agents.push(WatchedAgent {
                    agent: ItemId(row.get(0).at(step)?),
                    machine,
                    thread,
                    state: artisan_api::AgentState::of_status(status),
                });
            }
            Ok(agents)
        })
        .await
        .map_err(|cause| WorkingAgentsError {
            cause: Box::new(cause),
        })
    }

    pub async fn remote_agents(&self, parent: &ThreadId) -> Result<Vec<Item>, RemoteAgentsError> {
        let thread = parent.clone();
        let parent = parent.clone();
        self.read(move |conn| {
            read::items(
                conn,
                "state/remote_agents.sql",
                include_str!("sql/state/remote_agents.sql"),
                [parent.as_str()],
            )
        })
        .await
        .map_err(|cause| RemoteAgentsError {
            thread,
            cause: Box::new(cause),
        })
    }

    pub async fn last_reply(&self, thread: &ThreadId) -> Result<Option<String>, LastReplyError> {
        Ok(self.agent_reply(thread).await?.map(AgentReply::into_text))
    }

    pub async fn agent_reply(
        &self,
        thread: &ThreadId,
    ) -> Result<Option<AgentReply>, LastReplyError> {
        let id = thread.clone();
        self.read(move |conn| read::last_reply(conn, &id))
            .await
            .map_err(|cause| LastReplyError {
                thread: thread.clone(),
                cause: Box::new(cause),
            })
    }

    pub async fn awaits_user(&self, thread: &ThreadId) -> Result<bool, AwaitsUserError> {
        let id = thread.clone();
        let thread = thread.clone();
        self.read(move |conn| read::awaits_user(conn, &id))
            .await
            .map_err(|cause| AwaitsUserError {
                thread,
                cause: Box::new(cause),
            })
    }
}

fn encoded_len<T: serde::Serialize + ?Sized>(value: &T) -> Result<usize, StorageError> {
    crate::encoded::try_len(value).map_err(StorageError::encode::<T>)
}

const FIRST_THREAD_RESERVE: usize = 256 * 1024;

fn within<T: serde::Serialize>(
    used: &mut usize,
    limit: usize,
    values: Vec<T>,
    named: impl Fn(&T) -> String,
) -> Result<Vec<T>, StorageError> {
    let mut kept = Vec::with_capacity(values.len());
    for value in values {
        let bytes = encoded_len(&value)?;
        if used.saturating_add(bytes) > limit {
            tracing::warn!(
                bytes,
                "the state a client starts from has no room for {}",
                named(&value)
            );
            continue;
        }
        *used = used.saturating_add(bytes);
        kept.push(value);
    }
    Ok(kept)
}

struct FittedPage {
    threads: Vec<Thread>,
    runs: Vec<Run>,
    next: Option<artisan_api::ThreadCursor>,
}

fn fit_page(mut used: usize, page: artisan_api::ThreadsPage) -> Result<FittedPage, StorageError> {
    let mut threads = Vec::with_capacity(page.threads.len());
    let mut runs: Vec<Run> = Vec::with_capacity(page.runs.len());
    let mut latest = page.runs;
    for thread in page.threads {
        let run = latest
            .iter()
            .position(|run| run.thread_id == thread.id)
            .map(|index| latest.swap_remove(index));
        let bytes = encoded_len(&thread)?
            .saturating_add(run.as_ref().map(encoded_len).transpose()?.unwrap_or(0));
        if used.saturating_add(bytes) > STATE_BYTES {
            let next = threads
                .last()
                .map(|kept: &Thread| artisan_api::ThreadCursor {
                    activity_seq: kept.activity_seq,
                    id: kept.id.clone(),
                });
            if next.is_none() {
                tracing::warn!(thread = %thread.id, bytes, "the state a client starts from has no room for its first thread");
            }
            return Ok(FittedPage {
                threads,
                runs,
                next,
            });
        }
        used = used.saturating_add(bytes);
        threads.push(thread);
        runs.extend(run);
    }
    Ok(FittedPage {
        threads,
        runs,
        next: page.next,
    })
}

fn settings(
    conn: &rusqlite::Connection,
) -> Result<serde_json::Map<String, serde_json::Value>, StorageError> {
    let mut settings = serde_json::Map::new();
    let step = "state/settings.sql";
    let mut statement = conn
        .prepare_cached(include_str!("sql/state/settings.sql"))
        .at(step)?;
    let rows = statement.query_map([], read::setting_row).at(step)?;
    for row in rows {
        let (key, value) = row.at(step)?;
        settings.insert(
            key,
            value.map_err(StorageError::decode::<serde_json::Value>)?,
        );
    }
    Ok(settings)
}

fn snapshot(
    conn: &rusqlite::Connection,
    checkpoint: crate::rollbacks::Checkpoint,
    query: WorkspaceQuery,
) -> Result<Snapshot, StorageError> {
    let projects: Vec<Project> = read::many(
        conn,
        "state/projects.sql",
        include_str!("sql/state/projects.sql"),
        [],
    )?;
    let (runs, settings) = match query {
        WorkspaceQuery::Sidebar => (read::RunInclusion::ActiveOnly, serde_json::Map::new()),
        WorkspaceQuery::Compact | WorkspaceQuery::Resume(_) => {
            (read::RunInclusion::ActiveOnly, settings(conn)?)
        }
        WorkspaceQuery::Full => (read::RunInclusion::All, settings(conn)?),
    };
    let page = read::threads_page(
        conn,
        &artisan_api::ThreadsQuery {
            limit: Some(STATE_THREADS),
            ..Default::default()
        },
        runs,
    )
    .map_err(|failure| match failure {
        read::ThreadsPageFailure::Storage(error) => error,
        read::ThreadsPageFailure::SearchTooLong { .. } => {
            unreachable!("invariant: the state's thread page has no search")
        }
    })?;
    let ids = read::to_body(
        &page
            .threads
            .iter()
            .map(|thread| &thread.id)
            .collect::<Vec<_>>(),
    )?;
    let pinned: Vec<Thread> = read::many(
        conn,
        "state/pinned_threads.sql",
        include_str!("sql/state/pinned_threads.sql"),
        rusqlite::params![ids, PINNED_THREADS],
    )?;
    let live: Vec<Run> = read::many(
        conn,
        "state/live_runs.sql",
        include_str!("sql/state/live_runs.sql"),
        [LIVE_RUNS],
    )?;
    let mut used = encoded_len(&projects)?.saturating_add(encoded_len(&settings)?);
    let live = within(&mut used, STATE_BYTES - FIRST_THREAD_RESERVE, live, |run| {
        format!("live run {} of thread {}", run.id, run.thread_id)
    })?;
    let pinned = within(
        &mut used,
        STATE_BYTES - FIRST_THREAD_RESERVE,
        pinned,
        |thread| format!("pinned thread {}", thread.id),
    )?;
    let FittedPage {
        mut threads,
        mut runs,
        next: threads_next,
    } = fit_page(used, page)?;
    threads.extend(pinned);
    for run in live {
        if !runs.iter().any(|known| known.id == run.id) {
            runs.push(run);
        }
    }
    Ok(Snapshot {
        head: checkpoint.head,
        projects,
        threads,
        threads_next,
        runs,
        settings,
        database_rollback: checkpoint.rollback,
    })
}

#[cfg(test)]
#[path = "../tests/threads/activity_time.rs"]
mod activity_time_tests;

#[cfg(test)]
#[path = "../tests/threads/budget.rs"]
mod budget_tests;

#[cfg(test)]
#[path = "../tests/threads/token_history.rs"]
mod token_history_tests;
