use crate::error::{AtStep as _, StorageError, operation_error};
use crate::feed::{Feed, Origin};
use crate::{Store, read};
use artisan_api::{Envelope, Event, ItemId, ProjectId, RunId, Seq, ThreadId};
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

enum Changed {
    Project(ProjectId),
    Thread(ThreadId),
    ThreadRemoved(ThreadId),
    Item(ItemId),
    Run(RunId),
    Setting(String),
}

impl Changed {
    fn parse(seq: Seq, kind: &str, id: String) -> Self {
        match kind {
            "project" => Self::Project(id.into()),
            "thread" => Self::Thread(id.into()),
            "thread_removed" => Self::ThreadRemoved(id.into()),
            "item" => Self::Item(id.into()),
            "run" => Self::Run(id.into()),
            "setting" => Self::Setting(id),
            other => {
                unreachable!("invariant: changes_page.sql names no {other} change (seq {seq})")
            }
        }
    }

    fn load(
        self,
        seq: Seq,
        snapshot: &Transaction<'_>,
        edits: &mut read::ReplayEdits,
    ) -> Result<Envelope> {
        let event = match self {
            Self::Project(id) => Event::Project {
                project: listed(read::project(snapshot, &id)?, "project", id.as_str()),
            },
            Self::Thread(id) => Event::Thread {
                thread: listed(read::thread(snapshot, &id)?, "thread", id.as_str()),
            },
            Self::ThreadRemoved(thread_id) => Event::ThreadRemoved { thread_id },
            Self::Item(id) => {
                return edits.item_change(
                    snapshot,
                    listed(read::item(snapshot, &id)?, "item", id.as_str()),
                );
            }
            Self::Run(id) => Event::Run {
                run: listed(read::run(snapshot, &id)?, "run", id.as_str()),
            },
            Self::Setting(key) => Event::Setting {
                value: listed(read::setting(snapshot, &key)?, "setting", &key),
                key,
            },
        };
        Ok(Envelope {
            seq: Some(seq),
            live_revision: 0,
            edits: None,
            event,
        })
    }
}

fn listed<T>(found: Option<T>, kind: &'static str, id: &str) -> T {
    found.unwrap_or_else(|| {
        unreachable!("invariant: {kind} {id} was just listed in the same read snapshot")
    })
}

fn page(snapshot: &Transaction<'_>, after: Seq, through: Seq) -> Result<ChangesPage> {
    let step = "state/changes_page.sql";
    let listed_rows = snapshot
        .prepare_cached(include_str!("sql/state/changes_page.sql"))
        .at(step)?
        .query_map(params![after, through, PAGE_ROWS], |row| {
            Ok((
                row.get::<_, Seq>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })
        .at(step)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .at(step)?;
    let reached = match listed_rows.last() {
        Some((last, ..)) if listed_rows.len() == PAGE_ROWS => *last,
        Some(_) | None => through,
    };
    let mut edits = read::ReplayEdits::default();
    let changes = listed_rows
        .into_iter()
        .map(|(seq, kind, id)| Changed::parse(seq, &kind, id).load(seq, snapshot, &mut edits))
        .collect::<Result<_>>()?;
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
            let page = page(snapshot, self.through, stored)?;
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
        self.read(move |conn| {
            let snapshot = Transaction::new_unchecked(conn, TransactionBehavior::Deferred)
                .at("begin a read snapshot")?;
            page(&snapshot, after, through)
        })
        .await
        .map_err(|cause| ChangesPageError {
            after,
            through,
            cause: Box::new(cause),
        })
    }
}
