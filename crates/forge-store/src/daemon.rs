use crate::error::{AtStep as _, Staged, StorageError, operation_error};
use crate::writer::{Tx, WriteFailure};
use crate::{NewItem, Store, read};
use artisan_api::daemon::{
    BOARD, ENABLED, PROFILE, Profile,
    board::{Activity, Board, Condition, Detail, Tokens, Watch},
};
use artisan_api::{
    EngineConfig, EngineId, Item, ItemId, ItemKind, MEMORIES_KEY, Phase, ProjectId, RunId, Seq,
    Status, Thread, ThreadId,
};

mod summary;

pub use summary::compact;

operation_error!(
    PreferencesError(StorageError),
    "read Daemon model preferences"
);
operation_error!(RepairChecksError(StorageError), "read test commands from repair {thread}",thread:ThreadId);
operation_error!(ReadBoardError(StorageError), "read Daemon activity");
operation_error!(
    ConversationsError(StorageError),
    "load Daemon conversations"
);
operation_error!(UpdateBoardError(WriteFailure), "save Daemon activity");
operation_error!(ClearCheckpointError(WriteFailure), "clear checkpoint for {project}", project: ProjectId);
operation_error!(ChangesError(StorageError), "read Daemon events from {after} through {through}", after: Seq, through: Seq);
operation_error!(ObservationThreadsError(StorageError), "read threads {threads:?} for Daemon observations", threads: Vec<ThreadId>);
operation_error!(WorkersError(StorageError), "read active workers in {thread}", thread: ThreadId);
operation_error!(UpdatesError(StorageError), "read updates in {thread} after input {after} and before {before}", thread: ThreadId, after: Seq, before: Seq);
operation_error!(RecentError(StorageError), "read recent messages of {thread}", thread: ThreadId);
operation_error!(IncidentTargetError(StorageError), "check incident {item} for project {project}", item: ItemId, project: ProjectId);
operation_error!(ActiveError(StorageError), "check for live threads in {project}", project: ProjectId);
operation_error!(ReminderError(WriteFailure), "deliver reminder {id} to project {project}", id: ItemId, project: ProjectId);
operation_error!(RepairReportError(WriteFailure),"record the repair result for {agent} in {thread}",agent:ItemId,thread:ThreadId);
operation_error!(PostError(WriteFailure), "deliver response {id} to {thread}", id: ItemId, thread: ThreadId);

#[derive(Debug, thiserror::Error)]
pub enum ActivationError {
    #[error("read Daemon activation")]
    Read(#[from] StorageError),
    #[error("validate the profile for Daemon activation {since}")]
    Profile {
        since: Seq,
        #[source]
        source: artisan_api::daemon::InvalidProfile,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub struct Activation {
    pub since: Seq,
    pub profile: Profile,
}

#[derive(Debug)]
pub enum IncidentTarget {
    Handled,
    Removed,
    Ready(artisan_api::Project),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Conversation {
    Missing {
        name: String,
    },
    Existing {
        last_message: Option<artisan_api::Timestamp>,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum ResumeError {
    #[error(transparent)]
    Updates(#[from] UpdatesError),
    #[error("read update {item} in thread {thread}")]
    Text {
        thread: ThreadId,
        item: ItemId,
        #[source]
        source: Box<crate::ContentError>,
    },
    #[error(transparent)]
    Workers(#[from] WorkersError),
}

#[derive(Debug, PartialEq, Eq)]
pub struct Resume {
    pub updates: Vec<(ItemId, String)>,
    pub workers: Vec<Item>,
}

#[derive(Debug, thiserror::Error)]
pub enum HistoryError {
    #[error(transparent)]
    Recent(#[from] RecentError),
    #[error("read history text of item {item} in thread {thread}")]
    Text {
        thread: ThreadId,
        item: ItemId,
        #[source]
        source: Box<crate::ContentError>,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub enum Speaker {
    User,
    Assistant,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Excerpt {
    pub id: ItemId,
    pub speaker: Speaker,
    pub truncated: bool,
    pub text: String,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Observation {
    pub item: Item,
    pub input_cutoff: Seq,
}

#[derive(Debug)]
pub struct ObservationPage {
    pub items: Vec<Observation>,
    pub reached: Seq,
}

const SUMMARY_BYTES: usize = 700;

fn observations(
    conn: &rusqlite::Connection,
    step: &'static str,
    sql: &str,
    params: impl rusqlite::Params,
) -> Result<Vec<Observation>, StorageError> {
    let mut statement = conn.prepare_cached(sql).at(step)?;
    let rows = statement
        .query_map(params, |row| {
            Ok(Observation {
                item: read::item_row(row)?,
                input_cutoff: row.get(4)?,
            })
        })
        .at(step)?;
    rows.collect::<rusqlite::Result<_>>().at(step)
}

pub(crate) fn delegated(
    conn: &rusqlite::Connection,
    chat: &ThreadId,
) -> Result<Vec<(Thread, Item)>, StorageError> {
    if !chat.is_daemon() || *chat == ProjectId::scratch().conversation() {
        return Ok(Vec::new());
    }
    let step = "daemon/delegated.sql";
    let mut statement = conn
        .prepare_cached(include_str!("sql/daemon/delegated.sql"))
        .at(step)?;
    let mut rows = statement
        .query([ProjectId::scratch().conversation().as_str(), chat.as_str()])
        .at(step)?;
    let mut workers = Vec::new();
    while let Some(row) = rows.next().at(step)? {
        let body = row
            .get_ref(4)
            .at(step)?
            .as_str()
            .map_err(rusqlite::Error::from)
            .at(step)?;
        let thread: Thread = read::from_body(body)?;
        if thread.delegated_to(chat) {
            workers.push((thread, read::item_row(row).at(step)?));
        }
    }
    Ok(workers)
}

fn workers(conn: &rusqlite::Connection, id: &ThreadId) -> Result<Vec<Item>, StorageError> {
    let tx = conn.unchecked_transaction().at("begin a worker snapshot")?;
    let mut workers: Vec<Item> = read::items(
        &tx,
        "daemon/working.sql",
        include_str!("sql/daemon/working.sql"),
        [id.as_str()],
    )?;
    workers.extend(delegated(&tx, id)?.into_iter().map(|(_, item)| item));
    workers.sort_by_key(|item| {
        (
            item.status != Status::AwaitingUser,
            std::cmp::Reverse(item.position),
        )
    });
    workers.truncate(8);
    Ok(workers)
}

fn read_board(conn: &rusqlite::Connection) -> Result<Board, StorageError> {
    Ok(stored_board(conn)?.0)
}

fn stored_board(conn: &rusqlite::Connection) -> Result<(Board, usize), StorageError> {
    Ok(read::stored_setting(conn, BOARD)?.unwrap_or_else(|| (Board::default(), 0)))
}

#[derive(Debug)]
pub struct Preferences {
    pub profile: Profile,
    pub revision: Seq,
    pub default_model: Option<EngineConfig>,
    pub engines: Vec<EngineId>,
}

fn preferences(conn: &rusqlite::Connection) -> Result<Preferences, StorageError> {
    let keys = EngineId::ALL.map(EngineId::enabled_setting);
    let requested = [
        keys.as_slice(),
        &[ENABLED, PROFILE, MEMORIES_KEY, "default_engine_config"],
    ]
    .concat();
    let mut statement = conn
        .prepare_cached(include_str!("sql/daemon/preferences.sql"))
        .at("daemon/preferences.sql")?;
    let mut rows = statement
        .query([read::to_body(&requested)?])
        .at("daemon/preferences.sql")?;
    let mut settings = std::collections::BTreeMap::new();
    while let Some(row) = rows.next().at("daemon/preferences.sql")? {
        let key: String = row.get(0).at("daemon/preferences.sql")?;
        let body: String = row.get(1).at("daemon/preferences.sql")?;
        let seq: Seq = row.get(2).at("daemon/preferences.sql")?;
        settings.insert(key, (seq, body));
    }
    let revision = [ENABLED, PROFILE, MEMORIES_KEY]
        .iter()
        .filter_map(|&key| settings.get(key).map(|(seq, _)| *seq))
        .max()
        .unwrap_or(0);
    let profile = settings
        .get(PROFILE)
        .map_or_else(|| Ok(Profile::default()), |(_, body)| read::from_body(body))?;
    let default_model = settings
        .get("default_engine_config")
        .map(|(_, body)| read::from_body(body))
        .transpose()?;
    let mut engines = Vec::new();
    for engine in EngineId::ALL {
        let key = engine.enabled_setting();
        let value = settings
            .get(key)
            .map(|(_, body)| read::from_body(body))
            .transpose()?;
        if artisan_api::switch_decl(key).switch(value.as_ref()).on() {
            engines.push(engine);
        }
    }
    Ok(Preferences {
        profile,
        revision,
        default_model,
        engines,
    })
}

impl Store {
    pub async fn daemon_preferences(&self) -> Result<Preferences, PreferencesError> {
        self.read(preferences)
            .await
            .map_err(|cause| PreferencesError {
                cause: Box::new(cause),
            })
    }

    pub async fn daemon_conversations(
        &self,
    ) -> Result<Vec<(ProjectId, Conversation)>, ConversationsError> {
        self.read(|conn| {
            let step = "daemon/conversations.sql";
            let mut stmt = conn
                .prepare_cached(include_str!("sql/daemon/conversations.sql"))
                .at(step)?;
            let rows = stmt
                .query_map([], |row| {
                    let conversation = if row.get::<_, bool>(1)? {
                        Conversation::Missing { name: row.get(2)? }
                    } else {
                        Conversation::Existing {
                            last_message: row.get(3)?,
                        }
                    };
                    Ok((ProjectId(row.get(0)?), conversation))
                })
                .at(step)?;
            rows.collect::<rusqlite::Result<_>>().at(step)
        })
        .await
        .map_err(|cause| ConversationsError {
            cause: Box::new(cause),
        })
    }

    pub async fn daemon_activation(
        &self,
        expected: Option<Seq>,
    ) -> Result<Option<Activation>, ActivationError> {
        self.read(move |conn| {
            let step = "daemon/start.sql";
            let mut stmt = conn
                .prepare_cached(include_str!("sql/daemon/start.sql"))
                .at(step)?;
            let mut rows = stmt
                .query(rusqlite::params![ENABLED, PROFILE, expected])
                .at(step)?;
            let Some(row) = rows.next().at(step)? else {
                return Ok(None);
            };
            let since = row.get(0).at(step)?;
            let profile = match row.get::<_, Option<String>>(1).at(step)? {
                Some(value) => {
                    let profile: Profile = read::from_body(&value)?;
                    profile
                        .validate()
                        .map_err(|source| ActivationError::Profile { since, source })?;
                    profile
                }
                None => Profile::default(),
            };
            Ok(Some(Activation { since, profile }))
        })
        .await
    }

    pub async fn daemon_board(&self) -> Result<Board, ReadBoardError> {
        self.read(read_board).await.map_err(|cause| ReadBoardError {
            cause: Box::new(cause),
        })
    }

    pub async fn update_daemon<R: Send + 'static>(
        &self,
        change: impl FnOnce(&mut Board) -> R + Send + 'static,
    ) -> Result<R, UpdateBoardError> {
        self.write(move |tx| {
            let (mut board, stored_bytes) = stored_board(tx)?;
            let previous = board.clone();
            let result = change(&mut board);
            if board != previous {
                tx.replace_setting(BOARD.to_owned(), read::to_value(&board)?, stored_bytes)?;
            }
            Ok(result)
        })
        .await
        .map_err(|cause| UpdateBoardError {
            cause: Box::new(cause),
        })
    }

    pub async fn daemon_changes(
        &self,
        after: Seq,
        through: Seq,
    ) -> Result<ObservationPage, ChangesError> {
        const PAGE_ROWS: usize = 64;
        self.read(move |conn| {
            let items = observations(
                conn,
                "daemon/changes.sql",
                include_str!("sql/daemon/changes.sql"),
                rusqlite::params![after, through, PAGE_ROWS],
            )?;
            let reached = items
                .last()
                .filter(|_| items.len() == PAGE_ROWS)
                .map_or(through, |last| last.item.seq);
            Ok(ObservationPage { items, reached })
        })
        .await
        .map_err(|cause| ChangesError {
            after,
            through,
            cause: Box::new(cause),
        })
    }

    pub async fn observation_threads(
        &self,
        observations: &[Observation],
    ) -> Result<std::collections::BTreeMap<ThreadId, Thread>, ObservationThreadsError> {
        let mut threads = std::collections::BTreeMap::new();
        let Some((first, rest)) = observations.split_first() else {
            return Ok(threads);
        };
        let id = &first.item.thread_id;
        if rest.iter().all(|event| event.item.thread_id == *id) {
            let found = self
                .thread(id)
                .await
                .map_err(|error| ObservationThreadsError {
                    threads: vec![error.thread],
                    cause: error.cause,
                })?;
            if let Some(thread) = found {
                threads.insert(id.clone(), thread);
            }
            return Ok(threads);
        }
        let ids: std::collections::BTreeSet<_> = observations
            .iter()
            .map(|observation| &observation.item.thread_id)
            .collect();
        let failure = |cause| ObservationThreadsError {
            threads: ids.iter().copied().cloned().collect(),
            cause: Box::new(cause),
        };
        let requested = read::to_body(&ids).map_err(failure)?;
        self.read(move |conn| {
            let step = "daemon/observation_threads.sql";
            let mut statement = conn
                .prepare_cached(include_str!("sql/daemon/observation_threads.sql"))
                .at(step)?;
            let mut rows = statement.query([requested]).at(step)?;
            while let Some(row) = rows.next().at(step)? {
                let id = ThreadId(row.get(0).at(step)?);
                let body = row
                    .get_ref(1)
                    .at(step)?
                    .as_str()
                    .map_err(rusqlite::Error::from)
                    .at(step)?;
                threads.insert(id, read::from_body(body)?);
            }
            Ok(threads)
        })
        .await
        .map_err(failure)
    }

    pub async fn daemon_workers(&self, thread: &ThreadId) -> Result<Vec<Item>, WorkersError> {
        let id = thread.clone();
        self.read(move |conn| workers(conn, &id))
            .await
            .map_err(|cause| WorkersError {
                thread: thread.clone(),
                cause: Box::new(cause),
            })
    }

    pub async fn repair_checks(&self, id: &ThreadId) -> Result<Vec<Item>, RepairChecksError> {
        let thread = id.clone();
        self.read(move |conn| {
            read::items(
                conn,
                "daemon/repair_checks.sql",
                include_str!("sql/daemon/repair_checks.sql"),
                [thread.as_str()],
            )
        })
        .await
        .map_err(|cause| RepairChecksError {
            thread: id.clone(),
            cause: Box::new(cause),
        })
    }

    pub async fn daemon_summary(
        &self,
        text: &artisan_api::TextContent,
    ) -> Result<String, crate::ResolveTextError> {
        match text {
            artisan_api::TextContent::Inline(text) => Ok(compact(text, SUMMARY_BYTES)),
            artisan_api::TextContent::Stored(source) => {
                let source = source.clone();
                self.read(move |conn| summary::stored(conn, &source))
                    .await
                    .map_err(|cause| crate::ResolveTextError {
                        cause: Box::new(cause),
                    })
            }
        }
    }

    pub async fn daemon_resume(
        &self,
        id: &ThreadId,
        after: Seq,
        before: Seq,
    ) -> Result<Resume, ResumeError> {
        let thread = id.clone();
        self.read(move |conn| {
            let messages = read::items(
                conn,
                "daemon/updates.sql",
                include_str!("sql/daemon/updates.sql"),
                rusqlite::params![thread.as_str(), after, before],
            )?;
            let mut updates = Vec::with_capacity(messages.len());
            for message in messages.into_iter().rev() {
                let ItemKind::AssistantMessage { text, .. } = message.kind else {
                    unreachable!(
                        "invariant: Daemon update {} is an assistant message",
                        message.id
                    );
                };
                let summary = match text {
                    artisan_api::TextContent::Inline(text) => compact(&text, SUMMARY_BYTES),
                    artisan_api::TextContent::Stored(source) => summary::stored(conn, &source)
                        .map_err(|source| {
                            Staged::Failed(ResumeError::Text {
                                thread: thread.clone(),
                                item: message.id.clone(),
                                source: Box::new(source),
                            })
                        })?,
                };
                updates.push((message.id, summary));
            }
            let workers = workers(conn, &thread).map_err(|cause| {
                Staged::Failed(ResumeError::Workers(WorkersError {
                    thread: thread.clone(),
                    cause: Box::new(cause),
                }))
            })?;
            Ok(Resume { updates, workers })
        })
        .await
        .map_err(|error| match error {
            Staged::Failed(error) => error,
            Staged::Storage(cause) => ResumeError::Updates(UpdatesError {
                thread: id.clone(),
                after,
                before,
                cause: Box::new(cause),
            }),
        })
    }

    pub async fn daemon_history(
        &self,
        id: &ThreadId,
        before: Seq,
        reset: Seq,
        count: u32,
        covered: Option<Seq>,
    ) -> Result<Vec<Excerpt>, HistoryError> {
        let thread = id.clone();
        self.read(move |conn| {
            let step = "daemon/recent.sql";
            let mut query = conn
                .prepare_cached(include_str!("sql/daemon/recent.sql"))
                .at(step)?;
            let before = before.min(i64::MAX.unsigned_abs());
            let mut rows = query
                .query(rusqlite::params![thread.as_str(), before, count])
                .at(step)?;
            let mut entries = Vec::new();
            let mut remaining = 24_000;
            let mut overlap = 4;
            while remaining > 0
                && let Some(row) = rows.next().at(step)?
            {
                let message = read::item_row(row).at(step)?;
                if message.seq <= reset {
                    break;
                }
                if row.get::<_, Seq>(4).at(step)? <= reset {
                    continue;
                }
                if covered.is_some_and(|through| message.seq <= through) {
                    if overlap == 0 {
                        break;
                    }
                    overlap -= 1;
                    remaining = remaining.min(4000);
                }
                let (speaker, content) = match message.kind {
                    ItemKind::UserMessage { text, .. } => (Speaker::User, text),
                    ItemKind::AssistantMessage { text, .. } => (Speaker::Assistant, text),
                    ItemKind::Tool { .. }
                    | ItemKind::Agent { .. }
                    | ItemKind::Question { .. }
                    | ItemKind::Plan { .. }
                    | ItemKind::Image { .. }
                    | ItemKind::Compaction { .. }
                    | ItemKind::Notice { .. }
                    | ItemKind::Error { .. } => unreachable!(
                        "invariant: history selects messages, found item {}",
                        message.id
                    ),
                };
                let limit = remaining.min(4000);
                let total = content.byte_len();
                let text = match content {
                    artisan_api::TextContent::Inline(mut text) => {
                        text.truncate(text.floor_char_boundary(limit));
                        text
                    }
                    artisan_api::TextContent::Stored(source) => {
                        crate::content::stored_prefix(conn, &source, limit).map_err(|cause| {
                            Staged::Failed(HistoryError::Text {
                                thread: thread.clone(),
                                item: message.id.clone(),
                                source: Box::new(cause),
                            })
                        })?
                    }
                };
                remaining -= text.len();
                entries.push(Excerpt {
                    id: message.id,
                    speaker,
                    truncated: text.len() as u64 != total,
                    text,
                });
            }
            entries.reverse();
            Ok(entries)
        })
        .await
        .map_err(|error| match error {
            Staged::Failed(error) => error,
            Staged::Storage(cause) => HistoryError::Recent(RecentError {
                thread: id.clone(),
                cause: Box::new(cause),
            }),
        })
    }

    pub async fn daemon_recent(
        &self,
        id: &ThreadId,
        before: Seq,
        limit: u32,
    ) -> Result<Vec<Observation>, RecentError> {
        let thread = id.clone();
        self.read(move |conn| {
            observations(
                conn,
                "daemon/recent.sql",
                include_str!("sql/daemon/recent.sql"),
                rusqlite::params![thread.as_str(), before, limit],
            )
        })
        .await
        .map_err(|cause| RecentError {
            thread: id.clone(),
            cause: Box::new(cause),
        })
    }

    pub async fn incident_target(
        &self,
        project: &ProjectId,
        item: &ItemId,
    ) -> Result<IncidentTarget, IncidentTargetError> {
        let ids = (project.clone(), item.clone());
        self.read(move |conn| {
            let step = "daemon/incident_target.sql";
            let (project, item) = ids;
            let mut statement = conn
                .prepare_cached(include_str!("sql/daemon/incident_target.sql"))
                .at(step)?;
            let mut rows = statement
                .query([project.as_str(), item.as_str()])
                .at(step)?;
            let Some(row) = rows.next().at(step)? else {
                return Ok(IncidentTarget::Handled);
            };
            let body = row
                .get::<_, Option<read::JsonBody<artisan_api::Project>>>(0)
                .at(step)?;
            Ok(match body.map(read::JsonBody::decode).transpose()? {
                Some(project) if !project.removed => IncidentTarget::Ready(project),
                Some(_) | None => IncidentTarget::Removed,
            })
        })
        .await
        .map_err(|cause| IncidentTargetError {
            item: item.clone(),
            project: project.clone(),
            cause: Box::new(cause),
        })
    }

    pub async fn has_active_threads(&self, id: &ProjectId) -> Result<bool, ActiveError> {
        let project = id.clone();
        self.read(move |conn| {
            let step = "daemon/active.sql";
            conn.prepare_cached(include_str!("sql/daemon/active.sql"))
                .at(step)?
                .query_row([project.as_str()], |row| row.get(0))
                .at(step)
        })
        .await
        .map_err(|cause| ActiveError {
            project: id.clone(),
            cause: Box::new(cause),
        })
    }

    pub async fn deliver_daemon_reminder(
        &self,
        id: &ItemId,
        expected: &Watch,
    ) -> Result<(), ReminderError> {
        let key = id.clone();
        let watch = expected.clone();
        self.write_carrying(watch.purpose.len(), move |tx| {
            let now = tx.now();
            if !matches!(watch.condition,Condition::Reminder{at} if at<=now)
                || !artisan_api::switch_decl(ENABLED)
                    .switch(read::setting(tx, ENABLED)?.as_ref())
                    .on()
            {
                return Ok(());
            }
            let (mut board, stored_bytes) = stored_board(tx)?;
            if board.watches.get(&key) != Some(&watch)
                || read::project(tx, &watch.project)?.is_none_or(|project| project.removed)
            {
                return Ok(());
            }
            let profile = read::setting(tx, PROFILE)?
                .map_or_else(|| Ok(Profile::default()), read::from_value)?;
            if profile.quiet(&watch.project, now) {
                return Ok(());
            }
            tx.post_daemon(
                watch.project.conversation(),
                key.reminder(),
                None,
                watch.purpose,
            )?;
            board.remove_watch(&key);
            tx.replace_setting(BOARD.to_owned(), read::to_value(&board)?, stored_bytes)?;
            Ok(())
        })
        .await
        .map_err(|cause| ReminderError {
            id: id.clone(),
            project: expected.project.clone(),
            cause: Box::new(cause),
        })
    }

    pub async fn settle_repair(
        &self,
        update: NewItem,
        report: String,
    ) -> Result<(), RepairReportError> {
        let agent = update.id.clone();
        let thread = update.thread_id.clone();
        let bytes = crate::encoded::len(&update.kind).saturating_add(report.len());
        self.write_carrying(bytes, move |tx| {
            let Some(prior) = read::item(tx, &update.id)? else {
                return Ok(());
            };
            if prior.status.is_terminal() {
                return Ok(());
            }
            let id = ItemId(format!("{}-report-{}", prior.id, prior.seq));
            let saved = tx.update_agent(update, Some(prior))?;
            tx.post_daemon(saved.thread_id, id, None, report)?;
            Ok(())
        })
        .await
        .map_err(|cause| RepairReportError {
            agent,
            thread,
            cause: Box::new(cause),
        })
    }

    pub async fn daemon_post(
        &self,
        thread: ThreadId,
        id: ItemId,
        text: String,
    ) -> Result<Item, PostError> {
        let destination = thread.clone();
        let message = id.clone();
        self.write_carrying(text.len(), move |tx| {
            tx.post_daemon(destination, message, None, text)
        })
        .await
        .map_err(|cause| PostError {
            id,
            thread,
            cause: Box::new(cause),
        })
    }
}

pub(crate) fn acknowledgement(run: &RunId) -> ItemId {
    ItemId(format!("ack-{run}"))
}

impl Tx<'_> {
    fn save_board(
        &mut self,
        board: &Board,
        replaced_bytes: Option<usize>,
    ) -> Result<(), WriteFailure> {
        let value = read::to_value(board)?;
        match replaced_bytes {
            Some(bytes) => self.replace_setting(BOARD.to_owned(), value, bytes),
            None => self.save_setting(BOARD.to_owned(), value),
        }
        .map(drop)
    }

    pub(crate) fn record_daemon_usage(
        &mut self,
        run: &artisan_api::Run,
        thread: &Thread,
    ) -> Result<(), WriteFailure> {
        let usage = Tokens {
            input: run.usage.input,
            cached: run.usage.cache_read,
            output: run.usage.output,
        };
        if let Some(role) = thread.daemon_role() {
            let artisan_api::RunState::Finished {
                outcome, ended_at, ..
            } = run.state
            else {
                unreachable!(
                    "invariant: only a settled run {} records Daemon activity",
                    run.id
                );
            };
            let (mut board, stored_bytes) = stored_board(self)?;
            board.ledger.settle_charge(
                &run.id,
                run.usage
                    .cost_usd
                    .and_then(artisan_api::daemon::board::Usd::reported),
            );
            board
                .ledger
                .record_usage(&thread.project_id, role, run.started_at, usage);
            let event = Activity {
                at: ended_at,
                project: thread.project_id.clone(),
                role,
                detail: Detail::Run {
                    engine: run.engine,
                    model: run.model.clone(),
                    outcome,
                    usage,
                },
                thread: Some(thread.id.clone()),
            };
            let different = board.activity.front() != Some(&event);
            board.record(event);
            self.save_board(&board, different.then_some(stored_bytes))?;
        }
        Ok(())
    }

    pub(crate) fn answered_daemon(
        &mut self,
        thread: &Thread,
        input: &Item,
    ) -> Result<(), WriteFailure> {
        if input.thread_id.is_daemon()
            && thread.is_daemon()
            && matches!(
                input.kind,
                ItemKind::UserMessage {
                    from_agent: None,
                    sender: None,
                    ..
                }
            )
        {
            let (mut board, stored_bytes) = stored_board(self)?;
            let last_answer = |board: &Board| {
                (
                    board.last_message.get(&thread.project_id).copied(),
                    board.answered_through.get(&thread.project_id).copied(),
                )
            };
            let before = last_answer(&board);
            board.observe_message(&thread.project_id, input.updated_at);
            board.answered(thread.project_id.clone(), input.seq);
            self.save_board(
                &board,
                (last_answer(&board) != before).then_some(stored_bytes),
            )?;
        }
        Ok(())
    }

    pub(crate) fn normalize_acknowledgement(
        &mut self,
        item: &mut NewItem,
        initial: bool,
    ) -> Result<(), WriteFailure> {
        if initial
            && matches!(
                item.kind,
                ItemKind::Agent {
                    thread: Some(_),
                    ..
                }
            )
            && let Some(run) = &item.run_id
        {
            self.post_daemon(
                item.thread_id.clone(),
                acknowledgement(run),
                Some(run.clone()),
                "On it.".to_owned(),
            )?;
        }
        if item.status == Status::Done
            && let Some(run) = &item.run_id
            && let ItemKind::AssistantMessage {
                text: artisan_api::TextContent::Inline(text),
                phase,
            } = &mut item.kind
            && *phase == Phase::Final
            && text
                .trim()
                .trim_end_matches(['.', '!', '…'])
                .eq_ignore_ascii_case("On it")
        {
            let id = acknowledgement(run);
            if item.id != id
                && read::item(self, &id)?.is_some_and(|prior| {
                    prior.thread_id == item.thread_id && prior.run_id.as_ref() == Some(run)
                })
            {
                *phase = Phase::Commentary;
            }
        }
        Ok(())
    }

    pub(crate) fn post_daemon(
        &mut self,
        thread: ThreadId,
        id: ItemId,
        run_id: Option<RunId>,
        text: String,
    ) -> Result<Item, WriteFailure> {
        if let Some(prior) = read::item(self, &id)? {
            if prior.thread_id != thread {
                return Err(WriteFailure::ItemMoved {
                    item: id,
                    stored: prior.thread_id,
                    requested: thread,
                });
            }
            return Ok(prior);
        }
        let post = NewItem {
            id,
            thread_id: thread,
            run_id,
            parent_id: None,
            native_id: None,
            status: Status::Done,
            kind: ItemKind::AssistantMessage {
                text: text.into(),
                phase: Phase::Final,
            },
        };
        let item = self.apply_item(post, None, None)?;
        self.mark_activity(&item.thread_id, item.seq)?;
        Ok(item)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Checkpoint {
    pub source: artisan_api::daemon::board::Source,
    pub text: String,
    pub written: artisan_api::Timestamp,
}

operation_error!(ReadCheckpointError(StorageError), "read checkpoint for {project}", project: ProjectId);
operation_error!(SaveCheckpointError(StorageError), "replace checkpoint for {project}", project: ProjectId);

impl Store {
    pub async fn clear_checkpoint(&self, id: &ProjectId) -> Result<(), ClearCheckpointError> {
        let project = id.clone();
        self.write(move |tx| tx.invalidate_context(Some(project.as_str())))
            .await
            .map_err(|cause| ClearCheckpointError {
                project: id.clone(),
                cause: Box::new(cause),
            })
    }

    pub async fn checkpoint(
        &self,
        id: &ProjectId,
    ) -> Result<Option<Checkpoint>, ReadCheckpointError> {
        let project = id.clone();
        self.read(move |conn| {
            read::one(
                conn,
                "daemon/checkpoint.sql",
                include_str!("sql/daemon/checkpoint.sql"),
                [project.as_str()],
            )
        })
        .await
        .map_err(|cause| ReadCheckpointError {
            project: id.clone(),
            cause: Box::new(cause),
        })
    }

    pub async fn save_checkpoint(
        &self,
        id: &ProjectId,
        checkpoint: Checkpoint,
    ) -> Result<bool, SaveCheckpointError> {
        let project = id.clone();
        self.write(move |tx| {
            let board = read_board(tx)?;
            if board
                .recent
                .get(&project)
                .is_none_or(|item| item.source != checkpoint.source)
                || board.reset_after(&project) >= checkpoint.source.seq
            {
                return Ok(false);
            }
            let rows = tx
                .prepare_cached(include_str!("sql/daemon/replace.sql"))
                .at("daemon/replace.sql")?
                .execute(rusqlite::params![
                    project.as_str(),
                    checkpoint.source.seq,
                    read::to_body(&checkpoint)?
                ])
                .at("daemon/replace.sql")?;
            Ok(rows > 0)
        })
        .await
        .map_err(|cause| SaveCheckpointError {
            project: id.clone(),
            cause: Box::new(cause),
        })
    }
}

impl Tx<'_> {
    pub(crate) fn invalidate_context(&mut self, project: Option<&str>) -> Result<(), WriteFailure> {
        match project {
            Some(id) => self
                .prepare_cached(include_str!("sql/daemon/invalidate.sql"))
                .at("daemon/invalidate.sql")?
                .execute([id])
                .at("daemon/invalidate.sql")?,
            None => self
                .prepare_cached(include_str!("sql/daemon/invalidate_all.sql"))
                .at("daemon/invalidate_all.sql")?
                .execute([])
                .at("daemon/invalidate_all.sql")?,
        };
        if let Some((mut board, stored_bytes)) = read::stored_setting::<Board>(self, BOARD)? {
            let project = project.map(ProjectId::from);
            let reset = |board: &Board| {
                project
                    .as_ref()
                    .map_or(board.reset, |id| board.reset_after(id))
            };
            let before = reset(&board);
            board.invalidate(project.as_ref(), read::max_seq(self)?);
            self.save_board(&board, (reset(&board) != before).then_some(stored_bytes))?;
        }
        Ok(())
    }
}
