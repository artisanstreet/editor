use crate::error::{AtStep as _, StorageError, operation_error};
use crate::feed::{Feed, Origin};
use crate::{Store, read};
use artisan_api::{Envelope, Event, ItemId, Seq, ThreadId};
use rusqlite::{Transaction, TransactionBehavior, params};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::sync::watch;

type Result<T, E = StorageError> = std::result::Result<T, E>;

const PAGE_ROWS: usize = 256;

operation_error!(
    ChangesPageError(StorageError),
    "read the changes after seq {after} through seq {through}",
    after: Seq,
    through: Seq
);

#[derive(Debug)]
pub struct ChangesPage {
    pub changes: Vec<Envelope>,
    pub reached: Seq,
}

fn page(
    snapshot: &Transaction<'_>,
    after: Seq,
    through: Seq,
    summary: bool,
    observed: Option<&ThreadId>,
) -> Result<ChangesPage> {
    let step = "state/changes_page.sql";
    let mut statement = snapshot
        .prepare_cached(include_str!("sql/state/changes_page.sql"))
        .at(step)?;
    let mut rows = statement
        .query(params![
            after,
            through,
            PAGE_ROWS,
            summary,
            observed.map(ThreadId::as_str)
        ])
        .at(step)?;
    let mut edits = read::ReplayEdits::default();
    let mut changes = Vec::new();
    let mut last = through;
    while let Some(row) = rows.next().at(step)? {
        last = row.get(4).at(step)?;
        let text = |column: usize| {
            row.get_ref(column)
                .at(step)?
                .as_str()
                .map_err(rusqlite::Error::from)
                .at(step)
        };
        let event = match text(5)? {
            "project" => Event::Project {
                project: read::from_body(text(0)?)?,
            },
            "thread" => Event::Thread {
                thread: read::from_body(text(0)?)?,
            },
            "thread_removed" => Event::ThreadRemoved {
                thread_id: ThreadId(row.get(1).at(step)?),
            },
            "item" => {
                changes.push(edits.item_change(snapshot, read::item_row(row).at(step)?)?);
                continue;
            }
            "item_state" => Event::ItemState {
                id: ItemId(row.get(1).at(step)?),
                thread_id: ThreadId(row.get(2).at(step)?),
                status: read::from_body(text(0)?)?,
                holds_the_turn: Some(false),
            },
            "running_item_state" => {
                let item = read::item_row(row).at(step)?;
                Event::ItemState {
                    holds_the_turn: Some(item.holds_the_turn()),
                    id: item.id,
                    thread_id: item.thread_id,
                    status: item.status,
                }
            }
            "run" => Event::Run {
                run: read::from_body(text(0)?)?,
            },
            "setting" => Event::Setting {
                key: row.get(1).at(step)?,
                value: read::from_body(text(0)?)?,
            },
            other => {
                unreachable!("invariant: changes_page.sql names no {other} change (seq {last})")
            }
        };
        changes.push(Envelope {
            seq: Some(last),
            live_revision: 0,
            edits: None,
            event,
        });
    }
    let reached = if changes.len() == PAGE_ROWS {
        last
    } else {
        through
    };
    Ok(ChangesPage { changes, reached })
}

fn data_version(snapshot: &Transaction<'_>) -> Result<i64> {
    let step = "pairing/data_version.sql";
    snapshot
        .prepare_cached(include_str!("sql/pairing/data_version.sql"))
        .at(step)?
        .query_row([], |row| row.get(0))
        .at(step)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PeerCommits {
    Published,
    Unread,
}

#[derive(Clone)]
pub(crate) struct Publishing {
    pub(crate) feed: Feed,
    pub(crate) head: Arc<AtomicU64>,
    pub(crate) own_commits: Arc<watch::Sender<Seq>>,
    pub(crate) peer_commits: Arc<watch::Sender<PeerCommits>>,
}

impl Publishing {
    pub(crate) fn to(feed: Feed) -> Self {
        Self {
            feed,
            head: Arc::default(),
            own_commits: Arc::new(watch::Sender::new(0)),
            peer_commits: Arc::new(watch::Sender::new(PeerCommits::Published)),
        }
    }
}

pub(crate) struct Publisher {
    to: Publishing,
    through: Seq,
    data_version: i64,
}

impl Publisher {
    pub(crate) fn new(snapshot: &Transaction<'_>, to: Publishing) -> Result<Self> {
        let through = read::max_seq(snapshot)?;
        to.head.store(through, Ordering::Release);
        Ok(Self {
            to,
            through,
            data_version: data_version(snapshot)?,
        })
    }

    pub(crate) const fn through(&self) -> Seq {
        self.through
    }

    pub(crate) fn publish_peers(&mut self, snapshot: &Transaction<'_>) -> Result<Seq> {
        let read = self.read_peers(snapshot);
        let now = match read {
            Ok(_) => PeerCommits::Published,
            Err(_) => PeerCommits::Unread,
        };
        self.to.peer_commits.send_if_modified(|commits| {
            let changed = *commits != now;
            *commits = now;
            changed
        });
        read
    }

    fn read_peers(&mut self, snapshot: &Transaction<'_>) -> Result<Seq> {
        let data_version = data_version(snapshot)?;
        if data_version == self.data_version {
            return Ok(self.through);
        }
        let stored = read::max_seq(snapshot)?;
        while self.through < stored {
            let page = page(snapshot, self.through, stored, false, None)?;
            self.through = page.reached;
            self.to.head.fetch_max(page.reached, Ordering::AcqRel);
            self.to.feed.publish(page.changes, Origin::Relayed);
        }
        self.data_version = data_version;
        Ok(self.through)
    }

    pub(crate) fn prepare_commit(&mut self, write: &Transaction<'_>) -> Result<(Seq, PeerCommits)> {
        let peers = *self.to.peer_commits.borrow();
        if peers == PeerCommits::Published {
            match self.publish_peers(write) {
                Ok(through) => return Ok((through, PeerCommits::Published)),
                Err(error) => tracing::warn!(
                    cursor = self.through,
                    error = %diagnostics::chain(&error),
                    "read the changes another Forge committed; writes are published with them once they can be read"
                ),
            }
        }
        let stored = read::max_seq(write)?;
        Ok((stored.max(self.through), PeerCommits::Unread))
    }

    pub(crate) fn committed(&mut self, peers: PeerCommits, seq: Seq, events: Vec<Envelope>) {
        let changed_something = !events.is_empty();
        self.to.head.fetch_max(seq, Ordering::AcqRel);
        match peers {
            PeerCommits::Published => {
                self.through = seq;
                self.to.feed.publish(events, Origin::Local);
            }
            PeerCommits::Unread => {}
        }
        if changed_something {
            self.to.own_commits.send_replace(seq);
        }
    }
}

impl Store {
    pub async fn changes_between(
        &self,
        after: Seq,
        through: Seq,
    ) -> Result<ChangesPage, ChangesPageError> {
        self.changes_between_scoped(after, through, false, None)
            .await
    }

    pub async fn changes_between_scoped(
        &self,
        after: Seq,
        through: Seq,
        summary: bool,
        observed: Option<ThreadId>,
    ) -> Result<ChangesPage, ChangesPageError> {
        self.read(move |conn| {
            let snapshot = Transaction::new_unchecked(conn, TransactionBehavior::Deferred)
                .at("begin a read snapshot")?;
            page(&snapshot, after, through, summary, observed.as_ref())
        })
        .await
        .map_err(|cause| ChangesPageError {
            after,
            through,
            cause: Box::new(cause),
        })
    }
}
