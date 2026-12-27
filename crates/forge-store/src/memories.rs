use crate::error::AtStep as _;
use crate::error::{StorageError, operation_error};
use crate::{Store, read, writer::WriteFailure};
use artisan_api::{ProjectId, ThreadId, Timestamp};
use rusqlite::{OptionalExtension as _, Row, params};
use serde::{Deserialize, Serialize};

pub const MAX_MEMORIES_PER_SCOPE: usize = 200;
const MAX_NAME_BYTES: usize = 80;
const MAX_DESCRIPTION_CHARS: usize = 200;
const MAX_BODY_BYTES: usize = 8 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum MemoryScope {
    Global,
    Project(ProjectId),
}

impl MemoryScope {
    fn project(&self) -> Option<&str> {
        match self {
            Self::Global => None,
            Self::Project(project) => Some(project.as_str()),
        }
    }

    fn from_column(project: Option<String>) -> Self {
        project.map_or(Self::Global, |project| {
            Self::Project(ProjectId::from(project))
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MemoryKind {
    User,
    Feedback,
    Project,
    Reference,
}

impl MemoryKind {
    const ALL: [Self; 4] = [Self::User, Self::Feedback, Self::Project, Self::Reference];

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Feedback => "feedback",
            Self::Project => "project",
            Self::Reference => "reference",
        }
    }

    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.as_str() == text)
    }
}

impl rusqlite::types::FromSql for MemoryKind {
    fn column_result(value: rusqlite::types::ValueRef<'_>) -> rusqlite::types::FromSqlResult<Self> {
        let text = value.as_str()?;
        Ok(Self::parse(text).unwrap_or_else(|| {
            unreachable!("invariant: the memories table only holds known kinds, found {text:?}")
        }))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
pub struct MemoryName(String);

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum InvalidMemory {
    #[error(
        "a memory name is 1 to {MAX_NAME_BYTES} lowercase letters, digits and hyphens, not {name:?}"
    )]
    Name { name: String },
    #[error(
        "a memory description is one line of at most {MAX_DESCRIPTION_CHARS} characters; this one has {chars}"
    )]
    Description { chars: usize },
    #[error("a memory description can't be empty")]
    EmptyDescription,
    #[error("a memory body is at most {MAX_BODY_BYTES} bytes; this one has {bytes}")]
    Body { bytes: usize },
    #[error("a memory body can't be empty")]
    EmptyBody,
}

impl MemoryName {
    pub fn parse(text: &str) -> Result<Self, InvalidMemory> {
        let name = text.trim();
        let valid = (1..=MAX_NAME_BYTES).contains(&name.len())
            && name
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
            && !name.starts_with('-')
            && !name.ends_with('-');
        if valid {
            Ok(Self(name.to_owned()))
        } else {
            Err(InvalidMemory::Name {
                name: text.to_owned(),
            })
        }
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<MemoryName> for String {
    fn from(name: MemoryName) -> Self {
        name.0
    }
}

impl std::fmt::Display for MemoryName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryEntry {
    pub scope: MemoryScope,
    pub name: MemoryName,
    pub kind: MemoryKind,
    pub description: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Memory {
    pub entry: MemoryEntry,
    pub body: String,
    pub updated_at: Timestamp,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewMemory(MemoryEntry, String);

impl NewMemory {
    pub fn new(
        scope: MemoryScope,
        name: &str,
        kind: MemoryKind,
        description: &str,
        body: &str,
    ) -> Result<Self, InvalidMemory> {
        let name = MemoryName::parse(name)?;
        let MemoryRevision { description, body } = MemoryRevision::new(description, body)?;
        Ok(Self(
            MemoryEntry {
                scope,
                name,
                kind,
                description,
            },
            body,
        ))
    }

    #[must_use]
    pub const fn entry(&self) -> &MemoryEntry {
        &self.0
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryRevision {
    description: String,
    body: String,
}

impl MemoryRevision {
    pub fn new(description: &str, body: &str) -> Result<Self, InvalidMemory> {
        let description = description.split_whitespace().collect::<Vec<_>>().join(" ");
        let chars = description.chars().count();
        if chars == 0 {
            return Err(InvalidMemory::EmptyDescription);
        }
        if chars > MAX_DESCRIPTION_CHARS {
            return Err(InvalidMemory::Description { chars });
        }
        let body = body.trim();
        if body.is_empty() {
            return Err(InvalidMemory::EmptyBody);
        }
        if body.len() > MAX_BODY_BYTES {
            return Err(InvalidMemory::Body { bytes: body.len() });
        }
        Ok(Self {
            description,
            body: body.to_owned(),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemorySummary {
    pub entry: MemoryEntry,
    pub updated_at: Timestamp,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Remembered {
    Saved,
    Replaced,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Existing {
    Replace,
    Keep,
}

#[derive(Debug, thiserror::Error)]
pub enum RememberFailure {
    #[error("this scope already holds {limit} memories; forget one first")]
    Full { limit: usize },
    #[error("invalidate the previous summary")]
    Invalidate(#[from] WriteFailure),
    #[error(transparent)]
    Storage(#[from] StorageError),
}

operation_error!(RememberError(RememberFailure), "remember {name}", name: MemoryName);
operation_error!(ForgetError(WriteFailure), "forget {name}", name: MemoryName);
operation_error!(MemoryIndexError(StorageError), "list the memories");
operation_error!(SyncMemoriesError(StorageError), "read memories for sync");
operation_error!(MemorySummariesError(StorageError), "list every memory");
operation_error!(OneMemoryError(StorageError), "read memory {name}", name: MemoryName);
operation_error!(ReviseMemoryError(WriteFailure), "change memory {name}", name: MemoryName);

#[derive(Debug, thiserror::Error)]
pub enum ReadMemoryError {
    #[error("read memory {name}")]
    Single {
        name: MemoryName,
        #[source]
        cause: Box<StorageError>,
    },
    #[error("read memories {names:?} for project {project}")]
    Batch {
        project: ProjectId,
        names: Vec<MemoryName>,
        #[source]
        cause: Box<StorageError>,
    },
}

fn entry_from(row: &Row<'_>) -> rusqlite::Result<MemoryEntry> {
    let name: String = row.get(1)?;
    Ok(MemoryEntry {
        scope: MemoryScope::from_column(row.get(0)?),
        name: MemoryName(name),
        kind: row.get(2)?,
        description: row.get(3)?,
    })
}

#[derive(Debug)]
pub struct SyncMemory {
    pub entry: MemoryEntry,
    pub body: String,
}

#[derive(Clone, Copy, Debug)]
pub enum MemorySelection {
    Global,
    All,
    AllUnordered,
}

impl MemorySelection {
    pub(crate) fn read(self, conn: &rusqlite::Connection) -> Result<Vec<SyncMemory>, StorageError> {
        let (step, sql) = match self {
            Self::Global => (
                "memories/global.sql",
                include_str!("sql/memories/global.sql"),
            ),
            Self::All => ("memories/all.sql", include_str!("sql/memories/all.sql")),
            Self::AllUnordered => (
                "memories/unordered.sql",
                include_str!("sql/memories/unordered.sql"),
            ),
        };
        conn.prepare_cached(sql)
            .at(step)?
            .query_map([], |row| {
                Ok(SyncMemory {
                    entry: entry_from(row)?,
                    body: row.get(4)?,
                })
            })
            .at(step)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .at(step)
    }
}

impl Store {
    pub async fn remember(&self, memory: NewMemory) -> Result<Remembered, RememberError> {
        self.remember_from(memory, MemoryOrigin::Existing).await
    }

    pub async fn remember_from(
        &self,
        memory: NewMemory,
        origin: MemoryOrigin,
    ) -> Result<Remembered, RememberError> {
        Ok(self
            .save_memory(memory, Existing::Replace, origin)
            .await?
            .expect("invariant: saving with Existing::Replace never keeps the old memory"))
    }

    pub async fn remember_unless_known(&self, memory: NewMemory) -> Result<bool, RememberError> {
        Ok(self
            .save_memory(memory, Existing::Keep, MemoryOrigin::Existing)
            .await?
            .is_some())
    }

    async fn save_memory(
        &self,
        memory: NewMemory,
        existing: Existing,
        origin: MemoryOrigin,
    ) -> Result<Option<Remembered>, RememberError> {
        let name = memory.0.name.clone();
        self.write(move |tx| {
            let NewMemory(entry, body) = memory;
            let project = entry.scope.project().map(str::to_owned);
            let replaced = match existing {
                Existing::Keep => {
                    let known: bool = tx
                        .prepare_cached(include_str!("sql/memories/exists.sql"))
                        .at("memories/exists.sql")?
                        .query_row(params![project, entry.name.as_str()], |row| row.get(0))
                        .at("memories/exists.sql")?;
                    if known {
                        return Ok(None);
                    }
                    false
                }
                Existing::Replace => {
                    tx.prepare_cached(include_str!("sql/memories/forget.sql"))
                        .at("memories/forget.sql")?
                        .execute(params![project, entry.name.as_str()])
                        .at("memories/forget.sql")?
                        > 0
                }
            };
            if !replaced {
                let held: usize = tx
                    .prepare_cached(include_str!("sql/memories/count.sql"))
                    .at("memories/count.sql")?
                    .query_row(params![project], |row| row.get(0))
                    .at("memories/count.sql")?;
                if held >= MAX_MEMORIES_PER_SCOPE {
                    return Err(RememberFailure::Full {
                        limit: MAX_MEMORIES_PER_SCOPE,
                    });
                }
            }
            let now = tx.created_at();
            tx.prepare_cached(include_str!("sql/memories/save.sql"))
                .at("memories/save.sql")?
                .execute(params![
                    project,
                    entry.name.as_str(),
                    entry.kind.as_str(),
                    entry.description,
                    body,
                    now,
                ])
                .at("memories/save.sql")?;
            tx.prepare_cached(include_str!("sql/memories/revise.sql"))
                .at("memories/revise.sql")?
                .execute(params![
                    project,
                    entry.name.as_str(),
                    entry.kind.as_str(),
                    entry.description,
                    body,
                    now,
                    read::to_body(&origin)?
                ])
                .at("memories/revise.sql")?;
            if replaced {
                tx.prepare_cached(include_str!("sql/memories/trim.sql"))
                    .at("memories/trim.sql")?
                    .execute(params![project, entry.name.as_str()])
                    .at("memories/trim.sql")?;
                tx.invalidate_context(project.as_deref())?;
            }
            Ok(Some(if replaced {
                Remembered::Replaced
            } else {
                Remembered::Saved
            }))
        })
        .await
        .map_err(|cause| RememberError {
            name,
            cause: Box::new(cause),
        })
    }

    pub async fn forget(
        &self,
        scope: &MemoryScope,
        name: &MemoryName,
    ) -> Result<bool, ForgetError> {
        let project = scope.project().map(str::to_owned);
        let forgotten = name.clone();
        self.write(move |tx| {
            let removed = tx
                .prepare_cached(include_str!("sql/memories/forget.sql"))
                .at("memories/forget.sql")?
                .execute(params![project, forgotten.as_str()])
                .at("memories/forget.sql")?
                > 0;
            if removed {
                tx.prepare_cached(include_str!("sql/memories/erase.sql"))
                    .at("memories/erase.sql")?
                    .execute(params![project, forgotten.as_str()])
                    .at("memories/erase.sql")?;
                tx.invalidate_context(project.as_deref())?;
            }
            Ok(removed)
        })
        .await
        .map_err(|cause| ForgetError {
            name: name.clone(),
            cause: Box::new(cause),
        })
    }

    pub async fn memory_index(
        &self,
        project: &ProjectId,
    ) -> Result<Vec<MemoryEntry>, MemoryIndexError> {
        let project = project.clone();
        self.read(move |conn| {
            conn.prepare_cached(include_str!("sql/memories/index.sql"))
                .at("memories/index.sql")?
                .query_map([project.as_str()], entry_from)
                .at("memories/index.sql")?
                .collect::<rusqlite::Result<Vec<_>>>()
                .at("memories/index.sql")
        })
        .await
        .map_err(|cause| MemoryIndexError {
            cause: Box::new(cause),
        })
    }

    pub async fn sync_memories(
        &self,
        selection: MemorySelection,
    ) -> Result<Vec<SyncMemory>, SyncMemoriesError> {
        self.read(move |conn| selection.read(conn))
            .await
            .map_err(|cause| SyncMemoriesError {
                cause: Box::new(cause),
            })
    }

    pub async fn read_memory(
        &self,
        project: &ProjectId,
        name: &MemoryName,
    ) -> Result<Vec<Memory>, ReadMemoryError> {
        let (project, wanted) = (project.clone(), name.clone());
        self.read(move |conn| {
            conn.prepare_cached(include_str!("sql/memories/read.sql"))
                .at("memories/read.sql")?
                .query_map(params![project.as_str(), wanted.as_str()], |row| {
                    Ok(Memory {
                        entry: MemoryEntry {
                            scope: MemoryScope::from_column(row.get(0)?),
                            name: wanted.clone(),
                            kind: row.get(1)?,
                            description: row.get(2)?,
                        },
                        body: row.get(3)?,
                        updated_at: row.get(4)?,
                    })
                })
                .at("memories/read.sql")?
                .collect::<rusqlite::Result<Vec<_>>>()
                .at("memories/read.sql")
        })
        .await
        .map_err(|cause| ReadMemoryError::Single {
            name: name.clone(),
            cause: Box::new(cause),
        })
    }

    pub async fn read_memories(
        &self,
        project: &ProjectId,
        names: &[MemoryName],
    ) -> Result<Vec<Vec<Memory>>, ReadMemoryError> {
        match names {
            [] => return Ok(Vec::new()),
            [name] => return Ok(vec![self.read_memory(project, name).await?]),
            [_, _, ..] => {}
        }
        let failure = |cause| ReadMemoryError::Batch {
            project: project.clone(),
            names: names.to_vec(),
            cause: Box::new(cause),
        };
        let requested = read::to_body(names).map_err(failure)?;
        let count = names.len();
        let id = project.clone();
        self.read(move |conn| {
            let step = "memories/batch.sql";
            let mut statement = conn
                .prepare_cached(include_str!("sql/memories/batch.sql"))
                .at(step)?;
            let mut rows = statement.query(params![id.as_str(), requested]).at(step)?;
            let mut groups = vec![Vec::new(); count];
            while let Some(row) = rows.next().at(step)? {
                let position: usize = row.get(6).at(step)?;
                groups[position].push(Memory {
                    entry: entry_from(row).at(step)?,
                    body: row.get(4).at(step)?,
                    updated_at: row.get(5).at(step)?,
                });
            }
            for group in &mut groups {
                group.sort_unstable_by_key(|memory| memory.entry.scope != MemoryScope::Global);
            }
            Ok(groups)
        })
        .await
        .map_err(failure)
    }

    pub async fn memory_summaries(&self) -> Result<Vec<MemorySummary>, MemorySummariesError> {
        self.read(move |conn| {
            conn.prepare_cached(include_str!("sql/memories/summaries.sql"))
                .at("memories/summaries.sql")?
                .query_map([], |row| {
                    Ok(MemorySummary {
                        entry: entry_from(row)?,
                        updated_at: row.get(4)?,
                    })
                })
                .at("memories/summaries.sql")?
                .collect::<rusqlite::Result<Vec<_>>>()
                .at("memories/summaries.sql")
        })
        .await
        .map_err(|cause| MemorySummariesError {
            cause: Box::new(cause),
        })
    }

    pub async fn memory(
        &self,
        scope: &MemoryScope,
        name: &MemoryName,
    ) -> Result<Option<Memory>, OneMemoryError> {
        let (owned_scope, wanted) = (scope.clone(), name.clone());
        self.read(move |conn| {
            conn.prepare_cached(include_str!("sql/memories/one.sql"))
                .at("memories/one.sql")?
                .query_row(params![owned_scope.project(), wanted.as_str()], |row| {
                    Ok(Memory {
                        entry: MemoryEntry {
                            scope: owned_scope.clone(),
                            name: wanted.clone(),
                            kind: row.get(0)?,
                            description: row.get(1)?,
                        },
                        body: row.get(2)?,
                        updated_at: row.get(3)?,
                    })
                })
                .optional()
                .at("memories/one.sql")
        })
        .await
        .map_err(|cause| OneMemoryError {
            name: name.clone(),
            cause: Box::new(cause),
        })
    }

    pub async fn revise_memory(
        &self,
        scope: &MemoryScope,
        name: &MemoryName,
        revision: MemoryRevision,
    ) -> Result<Option<Memory>, ReviseMemoryError> {
        let (owned_scope, wanted) = (scope.clone(), name.clone());
        self.write(move |tx| {
            let now = tx.created_at();
            let updated = tx
                .prepare_cached(include_str!("sql/memories/update.sql"))
                .at("memories/update.sql")?
                .query_row(
                    params![
                        owned_scope.project(),
                        wanted.as_str(),
                        revision.description,
                        revision.body,
                        now,
                    ],
                    |row| {
                        Ok(Memory {
                            entry: MemoryEntry {
                                scope: owned_scope.clone(),
                                name: wanted.clone(),
                                kind: row.get(0)?,
                                description: revision.description.clone(),
                            },
                            body: revision.body.clone(),
                            updated_at: now,
                        })
                    },
                )
                .optional()
                .at("memories/update.sql")?;
            if let Some(memory) = &updated {
                let project = owned_scope.project();
                tx.prepare_cached(include_str!("sql/memories/revise.sql"))
                    .at("memories/revise.sql")?
                    .execute(params![
                        project,
                        wanted.as_str(),
                        memory.entry.kind.as_str(),
                        memory.entry.description,
                        memory.body,
                        now,
                        read::to_body(&MemoryOrigin::Existing)?
                    ])
                    .at("memories/revise.sql")?;
                tx.prepare_cached(include_str!("sql/memories/trim.sql"))
                    .at("memories/trim.sql")?
                    .execute(params![project, wanted.as_str()])
                    .at("memories/trim.sql")?;
                tx.invalidate_context(project)?;
            }
            Ok(updated)
        })
        .await
        .map_err(|cause| ReviseMemoryError {
            name: name.clone(),
            cause: Box::new(cause),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MemoryOrigin {
    Existing,
    Stated { thread: ThreadId },
    Inferred { thread: ThreadId },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Revision {
    pub memory: Memory,
    pub origin: MemoryOrigin,
}

operation_error!(HistoryError(StorageError), "read corrections to {name}", name: MemoryName);
operation_error!(SearchError(StorageError), "search memories available to {project}", project: ProjectId);

fn visit_revisions(
    conn: &rusqlite::Connection,
    label: &'static str,
    sql: &str,
    arguments: impl rusqlite::Params,
    mut visit: impl FnMut(Revision),
) -> Result<(), StorageError> {
    let mut statement = conn.prepare_cached(sql).at(label)?;
    let mut rows = statement.query(arguments).at(label)?;
    while let Some(row) = rows.next().at(label)? {
        let memory = Memory {
            entry: entry_from(row).at(label)?,
            body: row.get(4).at(label)?,
            updated_at: row.get(5).at(label)?,
        };
        let origin = read::json_column(row, 6)
            .at(label)?
            .map_err(StorageError::decode::<MemoryOrigin>)?;
        visit(Revision { memory, origin });
    }
    Ok(())
}

fn relevance(memory: &Memory, words: &[String]) -> usize {
    let entry = &memory.entry;
    let description = entry.description.to_lowercase();
    let body = memory.body.to_lowercase();
    words
        .iter()
        .map(|word| {
            usize::from(entry.name.as_str().contains(word)) * 8
                + usize::from(description.contains(word)) * 4
                + usize::from(body.contains(word))
        })
        .sum()
}

impl Store {
    pub async fn memory_history(
        &self,
        scope: &MemoryScope,
        name: &MemoryName,
    ) -> Result<Vec<Revision>, HistoryError> {
        let project = scope.project().map(str::to_owned);
        let requested = name.clone();
        self.read(move |conn| {
            let mut history = Vec::new();
            visit_revisions(
                conn,
                "memories/history.sql",
                include_str!("sql/memories/history.sql"),
                params![project, requested.as_str()],
                |entry| history.push(entry),
            )?;
            Ok(history)
        })
        .await
        .map_err(|cause| HistoryError {
            name: name.clone(),
            cause: Box::new(cause),
        })
    }

    pub async fn search_memories(
        &self,
        id: &ProjectId,
        query: &str,
        limit: usize,
    ) -> Result<Vec<Revision>, SearchError> {
        let project = id.clone();
        let words: Vec<_> = query
            .split(|c: char| !c.is_alphanumeric())
            .filter(|word| !word.is_empty())
            .take(16)
            .map(str::to_lowercase)
            .collect();
        self.read(move |conn| {
            let limit = limit.min(20);
            let mut found = Vec::new();
            visit_revisions(
                conn,
                "memories/search.sql",
                include_str!("sql/memories/search.sql"),
                [project.as_str()],
                |entry| {
                    let score = relevance(&entry.memory, &words);
                    if score > 0 {
                        let rank = (score, entry.memory.updated_at);
                        let position = found.partition_point(|(other, _)| *other >= rank);
                        if position < limit {
                            found.insert(position, (rank, entry));
                            found.truncate(limit);
                        }
                    }
                },
            )?;
            Ok(found.into_iter().map(|(_, entry)| entry).collect())
        })
        .await
        .map_err(|cause| SearchError {
            project: id.clone(),
            cause: Box::new(cause),
        })
    }
}
