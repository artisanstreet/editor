use super::{
    Retained, RetainedError, companion, list, read_if_present, remove_if_present, write_durably,
};
use artisan_api::{BlobHash, Timestamp};
use rusqlite::{Connection, ErrorCode, OpenFlags, OptionalExtension as _};
use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};

const LISTED: &str = ".blobs";
const UNREADABLE: &str = ".blobs-unreadable";
const ROWS_PER_STEP: i64 = 1024;
const LASTING_MS: Timestamp = 24 * 60 * 60 * 1000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeptFault {
    Damaged,
    Failing { since: Timestamp, tried: Timestamp },
}

impl KeptFault {
    fn of(error: &rusqlite::Error, earlier: Option<Self>, now: Timestamp) -> Self {
        if is_damaged(error) {
            return Self::Damaged;
        }
        let since = match earlier {
            Some(Self::Failing { since, .. }) => since.min(now),
            Some(Self::Damaged) | None => now,
        };
        Self::Failing { since, tried: now }
    }

    const fn lasts(self) -> bool {
        match self {
            Self::Damaged => true,
            Self::Failing { since, tried } => tried - since >= LASTING_MS,
        }
    }

    const fn is_due(self, now: Timestamp) -> bool {
        match self {
            Self::Damaged => false,
            Self::Failing { tried, .. } => {
                !self.lasts() || now < tried || now - tried >= LASTING_MS
            }
        }
    }
}

#[derive(Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct Unread {
    fault: KeptFault,
    reason: String,
}

#[derive(Debug, PartialEq, Eq)]
enum Manifest {
    Pending,
    Recorded(HashSet<String>),
    Unread(Unread),
}

impl Manifest {
    fn of(kept: &Path) -> Result<Self, RetainedError> {
        match Self::stated(kept) {
            Err(error @ (RetainedError::Manifest { .. } | RetainedError::Unread { .. })) => {
                tracing::warn!(
                    kept = %kept.display(),
                    error = %diagnostics::chain(&error),
                    "what is known about the images of a kept database is damaged; listing them again"
                );
                Ok(Self::Pending)
            }
            stated => stated,
        }
    }

    fn stated(kept: &Path) -> Result<Self, RetainedError> {
        let path = companion(kept, LISTED);
        if let Some(text) = read_if_present(&path)? {
            return recorded(&path, &text).map(Self::Recorded);
        }
        let path = companion(kept, UNREADABLE);
        read_if_present(&path)?.map_or(Ok(Self::Pending), |text| {
            serde_json::from_str(&text)
                .map(Self::Unread)
                .map_err(|source| RetainedError::Unread { path, source })
        })
    }
}

fn recorded(path: &Path, text: &str) -> Result<HashSet<String>, RetainedError> {
    text.lines()
        .map(|line| {
            let hash = BlobHash(line.to_owned());
            if hash.is_valid() {
                Ok(hash.0)
            } else {
                Err(RetainedError::Manifest {
                    path: path.to_owned(),
                    line: line.to_owned(),
                })
            }
        })
        .collect()
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum KeptImages {
    Listed(HashSet<String>),
    Unlisted(Vec<PathBuf>),
}

pub(crate) fn kept_images(database: &Path) -> Result<KeptImages, RetainedError> {
    let mut hashes = HashSet::new();
    let mut unlisted = Vec::new();
    for Retained { path, .. } in list(database)? {
        match Manifest::of(&path)? {
            Manifest::Recorded(images) => hashes.extend(images),
            Manifest::Unread(unread) if unread.fault.lasts() => {}
            Manifest::Unread(_) | Manifest::Pending => unlisted.push(path),
        }
    }
    Ok(if unlisted.is_empty() {
        KeptImages::Listed(hashes)
    } else {
        KeptImages::Unlisted(unlisted)
    })
}

struct Due {
    kept: PathBuf,
    earlier: Option<KeptFault>,
}

fn due(database: &Path, now: Timestamp) -> Result<Vec<Due>, RetainedError> {
    let mut due = Vec::new();
    for Retained { path: kept, .. } in list(database)? {
        let earlier = match Manifest::of(&kept)? {
            Manifest::Pending => None,
            Manifest::Unread(unread) if unread.fault.is_due(now) => Some(unread.fault),
            Manifest::Unread(_) | Manifest::Recorded(_) => continue,
        };
        due.push(Due { kept, earlier });
    }
    Ok(due)
}

#[derive(Debug, PartialEq, Eq)]
pub struct UnreadableKept {
    pub path: PathBuf,
    pub fault: KeptFault,
    pub reason: String,
}

pub(crate) fn unreadable(database: &Path) -> Result<Vec<UnreadableKept>, RetainedError> {
    let mut found = Vec::new();
    for Retained { path, .. } in list(database)? {
        match Manifest::of(&path)? {
            Manifest::Unread(Unread { fault, reason }) => found.push(UnreadableKept {
                path,
                fault,
                reason,
            }),
            Manifest::Pending | Manifest::Recorded(_) => {}
        }
    }
    Ok(found)
}

pub(super) fn forget(kept: &Path) -> Result<(), RetainedError> {
    remove_if_present(&companion(kept, LISTED))?;
    remove_if_present(&companion(kept, UNREADABLE))
}

#[derive(Debug)]
enum Table {
    Ranged { name: String, after: i64 },
    Whole { name: String },
}

#[derive(Debug)]
pub(super) struct Scan {
    kept: PathBuf,
    conn: Connection,
    tables: Vec<Table>,
    hashes: BTreeSet<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Reached {
    More,
    End,
}

fn is_damaged(error: &rusqlite::Error) -> bool {
    matches!(
        error.sqlite_error_code(),
        Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase)
    )
}

fn over(sql: &str, table: &str) -> String {
    sql.replace("__TABLE__", &table.replace('"', "\"\""))
}

fn tables(conn: &Connection) -> rusqlite::Result<Vec<Table>> {
    conn.prepare(include_str!("../sql/retained/tables_with_bodies.sql"))?
        .query_map([], |row| {
            let name = row.get(0)?;
            Ok(if row.get(1)? {
                Table::Whole { name }
            } else {
                Table::Ranged {
                    name,
                    after: i64::MIN,
                }
            })
        })?
        .collect()
}

fn collect(
    conn: &Connection,
    sql: &str,
    range: impl rusqlite::Params,
    hashes: &mut BTreeSet<String>,
) -> rusqlite::Result<()> {
    let mut select = conn.prepare(sql)?;
    let mut rows = select.query(range)?;
    while let Some(row) = rows.next()? {
        if let Ok(text) = std::str::from_utf8(row.get_ref(0)?.as_bytes()?) {
            let hash = BlobHash(text.to_owned());
            if hash.is_valid() {
                hashes.insert(hash.0);
            }
        }
    }
    Ok(())
}

impl Scan {
    pub(super) fn open(kept: &Path) -> rusqlite::Result<Self> {
        let conn = Connection::open_with_flags(
            kept,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        let tables = tables(&conn)?;
        Ok(Self {
            kept: kept.to_owned(),
            conn,
            tables,
            hashes: BTreeSet::new(),
        })
    }

    pub(super) fn step(&mut self) -> rusqlite::Result<Reached> {
        let Some(table) = self.tables.last_mut() else {
            return Ok(Reached::End);
        };
        match table {
            Table::Whole { name } => {
                let sql = over(include_str!("../sql/retained/hashes.sql"), name);
                collect(&self.conn, &sql, [], &mut self.hashes)?;
                self.tables.pop();
            }
            Table::Ranged { name, after } => {
                let through: Option<i64> = self
                    .conn
                    .query_row(
                        &over(include_str!("../sql/retained/range_end.sql"), name),
                        [*after, ROWS_PER_STEP],
                        |row| row.get(0),
                    )
                    .optional()?
                    .flatten();
                match through {
                    Some(through) => {
                        let sql = over(include_str!("../sql/retained/hashes_in_range.sql"), name);
                        collect(&self.conn, &sql, [*after, through], &mut self.hashes)?;
                        *after = through;
                    }
                    None => drop(self.tables.pop()),
                }
            }
        }
        Ok(Reached::More)
    }

    #[cfg(test)]
    pub(super) const fn images(&self) -> &BTreeSet<String> {
        &self.hashes
    }

    fn record(self) -> Result<(), RetainedError> {
        let mut text = String::new();
        for hash in &self.hashes {
            text.push_str(hash);
            text.push('\n');
        }
        write_durably(&companion(&self.kept, LISTED), text.as_bytes())?;
        remove_if_present(&companion(&self.kept, UNREADABLE))
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ListKeptImagesError {
    #[error("find the databases whose images are not listed yet")]
    Find(#[source] RetainedError),
    #[error("record the images {} uses", kept.display())]
    Record {
        kept: PathBuf,
        #[source]
        source: RetainedError,
    },
    #[error("the task listing the images {} uses stopped", kept.display())]
    Task {
        kept: PathBuf,
        #[source]
        source: tokio::task::JoinError,
    },
}

async fn blocking<T: Send + 'static>(
    kept: &Path,
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, ListKeptImagesError> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|source| ListKeptImagesError::Task {
            kept: kept.to_owned(),
            source,
        })
}

async fn scanned(kept: &Path) -> Result<rusqlite::Result<Scan>, ListKeptImagesError> {
    let opening = kept.to_owned();
    let mut scan = match blocking(kept, move || Scan::open(&opening)).await? {
        Ok(scan) => scan,
        Err(error) => return Ok(Err(error)),
    };
    loop {
        let reached;
        (scan, reached) = blocking(kept, move || {
            let reached = scan.step();
            (scan, reached)
        })
        .await?;
        match reached {
            Ok(Reached::End) => return Ok(Ok(scan)),
            Ok(Reached::More) => tokio::task::yield_now().await,
            Err(error) => return Ok(Err(error)),
        }
    }
}

impl Unread {
    fn record(&self, kept: &Path) -> Result<(), RetainedError> {
        let text =
            serde_json::to_vec(self).expect("invariant: why a file is unread encodes as JSON");
        write_durably(&companion(kept, UNREADABLE), &text)?;
        remove_if_present(&companion(kept, LISTED))
    }
}

async fn list_images(
    kept: &Path,
    earlier: Option<KeptFault>,
    now: Timestamp,
) -> Result<(), ListKeptImagesError> {
    let recorded = match scanned(kept).await? {
        Ok(scan) => blocking(kept, move || scan.record()).await?,
        Err(error) => {
            let unread = Unread {
                fault: KeptFault::of(&error, earlier, now),
                reason: diagnostics::chain(&error),
            };
            tracing::warn!(
                kept = %kept.display(),
                error = %unread.reason,
                fault = ?unread.fault,
                its_images_stay = !unread.fault.lasts(),
                "a kept database can't be read, so Forge may be unable to go back to it"
            );
            let unreadable = kept.to_owned();
            blocking(kept, move || unread.record(&unreadable)).await?
        }
    };
    recorded.map_err(|source| ListKeptImagesError::Record {
        kept: kept.to_owned(),
        source,
    })
}

impl crate::Store {
    pub async fn list_kept_images(&self) -> Result<(), ListKeptImagesError> {
        let now = self.inner.clock.now();
        let mut failed = None;
        for Due { kept, earlier } in
            due(&self.inner.database, now).map_err(ListKeptImagesError::Find)?
        {
            match (list_images(&kept, earlier, now).await, &failed) {
                (Ok(()), _) => {}
                (Err(error), None) => failed = Some(error),
                (Err(error), Some(_)) => tracing::warn!(
                    kept = %kept.display(),
                    error = %diagnostics::chain(&error),
                    "list the images another kept database uses"
                ),
            }
        }
        failed.map_or(Ok(()), Err)
    }
}
