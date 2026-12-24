use super::{EntryKey, NumberedThread, POSITION_MASK, Projection, VERSION, drawn};
use crate::error::{AtStep as _, StorageError};
use crate::writer::{Attempt, Job, Writer};
use artisan_api::{Item, ItemId, RunId, ThreadId};
use rusqlite::types::ValueRef;
use rusqlite::{Connection, params};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};

const ROWS_PER_WRITE: i64 = 64;
const LOCK_WAIT: Duration = Duration::from_millis(100);
const RETRY: Duration = Duration::from_secs(1);
const ROOM_RETRY: Duration = Duration::from_secs(60);
const ROOM_LEFT: u64 = crate::WAL_BACKSTOP_BYTES;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Standing {
    Current,
    Outdated,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum RebuildError {
    #[error("list the entries after {after} that another version projected")]
    List {
        after: i64,
        #[source]
        source: StorageError,
    },
    #[error("project the entry of item {item} in thread {thread}")]
    Project {
        item: ItemId,
        thread: ThreadId,
        #[source]
        source: StorageError,
    },
    #[error("remove the entry at key {key} that no item belongs to")]
    Remove {
        key: i64,
        #[source]
        source: StorageError,
    },
    #[error("record that the entries are at version {version}")]
    Record {
        version: i64,
        #[source]
        source: StorageError,
    },
    #[error("begin or commit the write of projected entries")]
    Transaction(#[from] StorageError),
}

pub(crate) fn standing(conn: &Connection) -> Result<Standing, StorageError> {
    let (version, complete): (i64, bool) = conn
        .query_row(include_str!("../sql/entries/standing.sql"), [], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .at("entries/standing.sql")?;
    Ok(if complete && version == VERSION {
        Standing::Current
    } else {
        Standing::Outdated
    })
}

fn record(conn: &Connection, complete: bool) -> Result<(), RebuildError> {
    conn.execute(
        include_str!("../sql/entries/set_standing.sql"),
        params![VERSION, complete],
    )
    .at("entries/set_standing.sql")
    .map(drop)
    .map_err(|source| RebuildError::Record {
        version: VERSION,
        source,
    })
}

struct Stale {
    key: EntryKey,
    thread: ThreadId,
    item: ItemId,
    run: Option<RunId>,
    body: Option<String>,
}

struct Orphan {
    key: EntryKey,
    thread: Option<ThreadId>,
    item: Option<ItemId>,
}

enum Outdated {
    Stale(Stale),
    Orphan(Orphan),
}

impl Outdated {
    const fn key(&self) -> EntryKey {
        match self {
            Self::Stale(Stale { key, .. }) | Self::Orphan(Orphan { key, .. }) => *key,
        }
    }
}

fn outdated(conn: &Connection, after: i64, limit: i64) -> Result<Vec<Outdated>, RebuildError> {
    let list = || {
        conn.prepare_cached(include_str!("../sql/entries/stale.sql"))?
            .query_map(
                params![after, VERSION, limit, NumberedThread::SHIFT, POSITION_MASK],
                |row| {
                    let key = EntryKey::stored(row.get(0)?);
                    let (thread, item) = match (row.get(1)?, row.get(2)?) {
                        (Some(thread), Some(item)) => (ThreadId(thread), ItemId(item)),
                        (thread, None | Some(_)) => {
                            return Ok(Outdated::Orphan(Orphan {
                                key,
                                thread: thread.map(ThreadId),
                                item: row.get::<_, Option<String>>(5)?.map(ItemId),
                            }));
                        }
                    };
                    let body = match row.get_ref(4)? {
                        ValueRef::Text(body) | ValueRef::Blob(body) => {
                            std::str::from_utf8(body).ok().map(str::to_owned)
                        }
                        ValueRef::Null | ValueRef::Integer(_) | ValueRef::Real(_) => None,
                    };
                    Ok(Outdated::Stale(Stale {
                        key,
                        thread,
                        item,
                        run: row.get::<_, Option<String>>(3)?.map(RunId),
                        body,
                    }))
                },
            )?
            .collect::<rusqlite::Result<_>>()
    };
    list()
        .at("entries/stale.sql")
        .map_err(|source| RebuildError::List { after, source })
}

fn read(stale: &Stale) -> Option<Item> {
    let Some(body) = &stale.body else {
        tracing::warn!(
            item = %stale.item,
            thread = %stale.thread,
            "the body of an item isn't text, so its transcript row waits for a version that reads it"
        );
        return None;
    };
    match serde_json::from_str::<Item>(body) {
        Ok(item) => Some(Item {
            id: stale.item.clone(),
            ..item
        }),
        Err(error) => {
            tracing::warn!(
                item = %stale.item,
                thread = %stale.thread,
                %error,
                "the body of an item doesn't read, so its transcript row waits for a version that reads it"
            );
            None
        }
    }
}

fn project(conn: &Connection, stale: &Stale) -> Result<(), StorageError> {
    let Some(item) = read(stale) else {
        conn.prepare_cached(include_str!("../sql/entries/set_unread.sql"))
            .at("entries/set_unread.sql")?
            .execute(params![stale.key.value(), VERSION])
            .at("entries/set_unread.sql")?;
        return Ok(());
    };
    let shown = Projection::of(&item, &drawn(conn, &item)?.kind)?;
    super::project(conn, stale.key, stale.run.as_ref(), &item, &shown)?;
    crate::blob_owners::own_images(conn, &item)
}

fn remove(conn: &Connection, orphan: &Orphan) -> Result<(), RebuildError> {
    let key = orphan.key.value();
    tracing::error!(
        key,
        position = orphan.key.position(),
        thread = orphan.thread.as_ref().map(ThreadId::as_str),
        item = orphan.item.as_ref().map(ItemId::as_str),
        "a transcript entry belongs to no stored item, so it was removed; something other than Forge changed the store"
    );
    conn.prepare_cached(include_str!("../sql/entries/delete.sql"))
        .at("entries/delete.sql")
        .and_then(|mut delete| delete.execute([key]).at("entries/delete.sql"))
        .map(drop)
        .map_err(|source| RebuildError::Remove { key, source })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Stage {
    Begin,
    After(i64),
    Finished,
}

pub(super) fn step(
    conn: &Connection,
    stage: Stage,
    others_wait: impl Fn() -> bool,
) -> Result<Stage, RebuildError> {
    let after = match stage {
        Stage::Begin => {
            record(conn, false)?;
            return Ok(Stage::After(i64::MIN));
        }
        Stage::Finished => return Ok(Stage::Finished),
        Stage::After(after) => after,
    };
    let mut reached = None;
    for entry in outdated(conn, after, ROWS_PER_WRITE)? {
        match &entry {
            Outdated::Stale(entry) => {
                project(conn, entry).map_err(|source| RebuildError::Project {
                    item: entry.item.clone(),
                    thread: entry.thread.clone(),
                    source,
                })?;
            }
            Outdated::Orphan(orphan) => remove(conn, orphan)?,
        }
        reached = Some(entry.key().value());
        if others_wait() {
            break;
        }
    }
    if let Some(reached) = reached {
        return Ok(Stage::After(reached));
    }
    if outdated(conn, i64::MIN, 1)?.is_empty() {
        record(conn, true)?;
        return Ok(Stage::Finished);
    }
    Ok(Stage::After(i64::MIN))
}

enum Reply {
    Wrote(Stage),
    LockHeld(StorageError),
    Failed(RebuildError),
    WriterStopped,
}

fn write(
    jobs: &mpsc::Sender<Job>,
    work: impl FnOnce(&Connection) -> Result<Stage, RebuildError> + Send + 'static,
) -> Reply {
    let (reply, outcome) = oneshot::channel();
    let job: Job = Box::new(move |writer: &mut Writer| {
        let answer = match writer.transact_waiting_at_most(LOCK_WAIT, |tx| work(tx)) {
            Ok(next) => Reply::Wrote(next),
            Err(Attempt::LockHeld(held)) => Reply::LockHeld(held),
            Err(Attempt::Failed(failure)) => Reply::Failed(failure),
        };
        if reply.send(answer).is_err() {
            tracing::debug!("the entry rebuild stopped before its write finished");
        }
    });
    match jobs.blocking_send(job) {
        Ok(()) => match outcome.blocking_recv() {
            Ok(reply) => reply,
            Err(_writer_stopped) => Reply::WriterStopped,
        },
        Err(_unsent_job) => Reply::WriterStopped,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Room {
    Enough,
    Short,
}

fn room(folder: &Path, before: Room) -> Room {
    match crate::schema::available(folder) {
        Ok(available) if available >= ROOM_LEFT => Room::Enough,
        Ok(available) => {
            if before == Room::Enough {
                tracing::warn!(
                    available,
                    left = ROOM_LEFT,
                    "the disk is nearly full, so transcripts are read from the items until it has space again"
                );
            }
            Room::Short
        }
        Err(error) => {
            if before == Room::Enough {
                tracing::warn!(
                    error = %diagnostics::chain(&error),
                    "the free space is unknown, so transcripts are read from the items until it can be measured"
                );
            }
            Room::Short
        }
    }
}

fn stopped(stop: &std::sync::mpsc::Receiver<()>, wait: Duration) -> bool {
    match stop.recv_timeout(wait) {
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => false,
        Ok(()) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => true,
    }
}

fn run(jobs: &mpsc::Sender<Job>, stop: &std::sync::mpsc::Receiver<()>, folder: &Path) {
    let mut stage = Stage::Begin;
    let mut disk = Room::Enough;
    loop {
        disk = room(folder, disk);
        if disk == Room::Short {
            if stopped(stop, ROOM_RETRY) {
                return;
            }
            continue;
        }
        let queue = jobs.clone();
        let reply = write(jobs, move |conn| {
            step(conn, stage, || queue.capacity() < queue.max_capacity())
        });
        let wait = match reply {
            Reply::WriterStopped => return,
            Reply::Wrote(Stage::Finished) => {
                tracing::info!(version = VERSION, "every transcript entry is projected");
                return;
            }
            Reply::Wrote(next @ (Stage::Begin | Stage::After(_))) => {
                stage = next;
                Duration::ZERO
            }
            Reply::LockHeld(held) => {
                tracing::debug!(
                    error = %diagnostics::chain(&held),
                    "another connection holds the write lock; the entry rebuild waits for it"
                );
                RETRY
            }
            Reply::Failed(error) => {
                tracing::warn!(
                    error = %diagnostics::chain(&error),
                    "projecting transcript entries failed; reads use the items until the next start"
                );
                return;
            }
        };
        if stopped(stop, wait) {
            return;
        }
    }
}

pub(crate) struct Rebuilder {
    stop: std::sync::mpsc::Sender<()>,
    thread: std::thread::JoinHandle<()>,
}

impl Rebuilder {
    pub(crate) fn spawn(jobs: mpsc::Sender<Job>, folder: PathBuf) -> std::io::Result<Self> {
        let (stop, stopping) = std::sync::mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("forge-store-entries".into())
            .spawn(move || run(&jobs, &stopping, &folder))?;
        Ok(Self { stop, thread })
    }

    pub(crate) fn stop(self) -> std::thread::Result<()> {
        drop(self.stop);
        self.thread.join()
    }

    pub(crate) fn stop_without_waiting(self) {
        drop(self.stop);
        drop(self.thread);
    }
}
