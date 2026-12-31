use crate::Store;
use crate::error::AtStep as _;
use crate::error::{StorageError, operation_error};
use crate::read::JsonBody;
use artisan_api::{Project, ProjectId, Run, Thread, ThreadCursor, ThreadId};
use rusqlite::types::Value;
use rusqlite::{Connection, named_params};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::BTreeSet;

type Result<T, E = StorageError> = std::result::Result<T, E>;

operation_error!(FileActivityError(StorageError), "discover file activity");
operation_error!(DiscoverWorkersError(StorageError), "discover workers");

const INDEXED_CHARS: usize = 3;
const INDEXED_WORKER_PAGE: usize = 30;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FileCursor {
    row_id: i64,
    line: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct FileActivity {
    pub thread: ThreadId,
    pub title: Option<String>,
    pub item: artisan_api::ItemId,
    pub operation: String,
    pub path: String,
    pub created_at: artisan_api::Timestamp,
}

#[derive(Clone, Debug, Serialize)]
pub struct FilePage {
    pub activity: Vec<FileActivity>,
    pub next_cursor: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct Query {
    pub project: Option<ProjectId>,
    pub parent: Option<ThreadId>,
    pub include_agents: bool,
    pub active: bool,
    pub live_threads: Vec<ThreadId>,
    pub archived: Option<bool>,
    pub unread: Option<bool>,
    pub title: String,
    pub target: Option<String>,
    pub cursor: Option<ThreadCursor>,
    pub worktree: Option<String>,
    pub limit: u32,
}

#[derive(Clone, Debug, Serialize)]
pub struct Worker {
    pub thread: Thread,
    pub project: Project,
    pub latest_run: Option<Run>,
    pub awaiting_user: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct Page {
    pub workers: Vec<Worker>,
    pub next_cursor: Option<String>,
}

struct Needles {
    paths: Vec<String>,
    contains: bool,
}

impl Needles {
    fn indexed(&self) -> Option<String> {
        let paths = self
            .paths
            .iter()
            .map(|path| {
                let parts: Vec<String> = path
                    .split('/')
                    .filter(|part| part.chars().count() >= INDEXED_CHARS && !part.contains('\0'))
                    .map(|part| format!("\"{}\"", part.replace('"', "\"\"")))
                    .collect();
                (!parts.is_empty()).then(|| format!("({})", parts.join(" AND ")))
            })
            .collect::<Option<Vec<_>>>()?;
        (!paths.is_empty()).then(|| format!("paths : ({})", paths.join(" OR ")))
    }

    fn matches(&self, path: &str) -> bool {
        let ignores_case = path.chars().nth(1) == Some(':') || path.starts_with("//");
        let path = if ignores_case {
            Cow::Owned(path.to_ascii_lowercase())
        } else {
            Cow::Borrowed(path)
        };
        self.paths.iter().any(|needle| {
            if self.contains {
                path.contains(needle.as_str())
            } else {
                path == *needle
            }
        })
    }
}

fn file_activity(
    conn: &Connection,
    project: Option<&ProjectId>,
    needles: &Needles,
    after: Option<&FileCursor>,
    limit: usize,
) -> Result<FilePage> {
    let candidates = needles.indexed();
    let (step, sql) = match &candidates {
        Some(_) => ("files/indexed.sql", include_str!("sql/files/indexed.sql")),
        None => ("files/every.sql", include_str!("sql/files/every.sql")),
    };
    let mut values = vec![
        Value::Integer(after.map_or(i64::MAX, |after| after.row_id)),
        Value::from(project.map(ToString::to_string)),
    ];
    values.extend(candidates.map(Value::Text));
    let mut statement = conn.prepare_cached(sql).at(step)?;
    let mut rows = statement
        .query(rusqlite::params_from_iter(values))
        .at(step)?;
    let mut activity = Vec::new();
    let mut last: Option<FileCursor> = None;
    while let Some(row) = rows.next().at(step)? {
        let row_id: i64 = row.get(0).at(step)?;
        let paths = row
            .get_ref(4)
            .at(step)?
            .as_str()
            .map_err(rusqlite::Error::from)
            .at(step)?;
        let lines: BTreeSet<&str> = paths.split('\n').collect();
        let unread = lines.into_iter().rev().filter(|line| {
            after.is_none_or(|after| after.row_id != row_id || *line < after.line.as_str())
        });
        for (line, (operation, path)) in
            unread.filter_map(|line| line.split_once('\t').map(|touch| (line, touch)))
        {
            let path = path.replace('\\', "/");
            if !needles.matches(&path) {
                continue;
            }
            if activity.len() == limit {
                return Ok(FilePage {
                    activity,
                    next_cursor: last.as_ref().map(crate::read::to_body).transpose()?,
                });
            }
            activity.push(FileActivity {
                thread: ThreadId::from(row.get::<_, String>(1).at(step)?),
                title: row.get(2).at(step)?,
                item: artisan_api::ItemId::from(row.get::<_, String>(3).at(step)?),
                operation: operation.to_owned(),
                path,
                created_at: row.get(5).at(step)?,
            });
            last = Some(FileCursor {
                row_id,
                line: line.to_owned(),
            });
        }
    }
    Ok(FilePage {
        activity,
        next_cursor: None,
    })
}

impl Store {
    pub async fn discover_file_activity(
        &self,
        project: Option<ProjectId>,
        paths: Vec<String>,
        contains: bool,
        cursor: Option<FileCursor>,
        limit: u32,
    ) -> Result<FilePage, FileActivityError> {
        self.scan(move |conn| {
            file_activity(
                conn,
                project.as_ref(),
                &Needles { paths, contains },
                cursor.as_ref(),
                limit.clamp(1, 200) as usize,
            )
        })
        .await
        .map_err(|cause| FileActivityError {
            cause: Box::new(cause),
        })
    }

    pub async fn discover_workers(&self, query: Query) -> Result<Page, DiscoverWorkersError> {
        self.read(move |conn| {
            let limit = query.limit.clamp(1, 200) as usize;
            let window = (limit.min(INDEXED_WORKER_PAGE) + 1) * (INDEXED_WORKER_PAGE + 1);
            let mut statement = conn
                .prepare_cached(include_str!("sql/discovery.sql"))
                .at("discovery.sql")?;
            let rows = statement
                .query_map(
                    named_params! {
                        ":project": query.project.as_ref().map(ProjectId::as_str),
                        ":parent": query.parent.as_ref().map(ThreadId::as_str),
                        ":include_agents": query.include_agents,
                        ":active": query.active,
                        ":live": crate::read::to_body(&query.live_threads)?,
                        ":archived": query.archived,
                        ":title": query.title,
                        ":target": query.target,
                        ":through": query.cursor.as_ref().map_or(i64::MAX as u64, |c| c.activity_seq),
                        ":before_id": query.cursor.as_ref().map(|c| c.id.as_str()),
                        ":worktree": query.worktree,
                        ":unread": query.unread,
                        ":window": window,
                        ":limit": limit + 1,
                    },
                    |row| {
                        Ok((
                            row.get::<_, JsonBody<Thread>>(0)?,
                            row.get::<_, JsonBody<Project>>(1)?,
                            row.get::<_, Option<JsonBody<Run>>>(2)?,
                            row.get::<_, bool>(3)?,
                        ))
                    },
                )
                .at("discovery.sql")?;
            let mut workers = rows
                .map(|row| {
                    let (thread, project, run, awaiting_user) = row.at("discovery.sql")?;
                    Ok(Worker {
                        thread: thread.decode()?,
                        project: project.decode()?,
                        latest_run: run.map(JsonBody::decode).transpose()?,
                        awaiting_user,
                    })
                })
                .collect::<Result<Vec<_>, StorageError>>()?;
            let next_cursor = if workers.len() > limit {
                workers.truncate(limit);
                workers
                    .last()
                    .map(|w| {
                        crate::read::to_body(&ThreadCursor {
                            activity_seq: w.thread.activity_seq,
                            id: w.thread.id.clone(),
                        })
                    })
                    .transpose()?
            } else {
                None
            };
            Ok(Page {
                workers,
                next_cursor,
            })
        })
        .await
        .map_err(|cause| DiscoverWorkersError {
            cause: Box::new(cause),
        })
    }
}

#[cfg(test)]
#[path = "../tests/discovery/unit.rs"]
mod tests;
