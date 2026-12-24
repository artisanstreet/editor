use crate::error::AtStep as _;
use crate::{Connections, READERS_KEPT, Result, open_database};
use rusqlite::Connection;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;

const TRANSCRIPT_STATEMENTS: [(&str, &str); 19] = [
    ("entries/number.sql", include_str!("sql/entries/number.sql")),
    (
        "entries/lane_backward.sql",
        include_str!("sql/entries/lane_backward.sql"),
    ),
    (
        "entries/lane_forward.sql",
        include_str!("sql/entries/lane_forward.sql"),
    ),
    (
        "entries/shape_backward.sql",
        include_str!("sql/entries/shape_backward.sql"),
    ),
    (
        "entries/shape_forward.sql",
        include_str!("sql/entries/shape_forward.sql"),
    ),
    (
        "entries/bodies_backward.sql",
        include_str!("sql/entries/bodies_backward.sql"),
    ),
    (
        "entries/bodies_forward.sql",
        include_str!("sql/entries/bodies_forward.sql"),
    ),
    ("entries/body.sql", include_str!("sql/entries/body.sql")),
    (
        "transcript/spans_backward.sql",
        include_str!("sql/transcript/spans_backward.sql"),
    ),
    (
        "transcript/spans_forward.sql",
        include_str!("sql/transcript/spans_forward.sql"),
    ),
    (
        "transcript/answered_continuation.sql",
        include_str!("sql/transcript/answered_continuation.sql"),
    ),
    (
        "work_spans/members.sql",
        include_str!("sql/work_spans/members.sql"),
    ),
    (
        "state/transcript_unchanged.sql",
        include_str!("sql/state/transcript_unchanged.sql"),
    ),
    ("state/thread.sql", include_str!("sql/state/thread.sql")),
    ("runs/latest.sql", include_str!("sql/runs/latest.sql")),
    ("runs/in_thread.sql", include_str!("sql/runs/in_thread.sql")),
    ("runs/by_id.sql", include_str!("sql/runs/by_id.sql")),
    ("runs/by_ids.sql", include_str!("sql/runs/by_ids.sql")),
    ("items/by_id.sql", include_str!("sql/items/by_id.sql")),
];

#[derive(Clone, Default)]
pub(crate) struct Idle(Arc<Mutex<Vec<Connection>>>);

impl Idle {
    fn connections(&self) -> MutexGuard<'_, Vec<Connection>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn take(&self) -> Option<Connection> {
        self.connections().pop()
    }

    pub(crate) fn put(&self, conn: Connection) {
        let mut idle = self.connections();
        if idle.len() < READERS_KEPT {
            idle.push(conn);
        }
    }

    #[cfg(test)]
    pub(crate) fn count(&self) -> usize {
        self.connections().len()
    }

    pub(crate) fn open_ahead(
        &self,
        connections: Connections,
        database: PathBuf,
    ) -> std::io::Result<JoinHandle<()>> {
        let idle = Arc::downgrade(&self.0);
        std::thread::Builder::new()
            .name("forge-store-readers".into())
            .spawn(move || {
                for _ in 0..READERS_KEPT {
                    let Some(idle) = idle.upgrade() else {
                        return;
                    };
                    match open(&connections, &database) {
                        Ok(conn) => Self(idle).put(conn),
                        Err(error) => {
                            tracing::warn!(
                                database = %database.display(),
                                error = %diagnostics::chain(&error),
                                "open a store reader ahead of its first read; reads open their own"
                            );
                            return;
                        }
                    }
                }
            })
    }
}

pub(crate) fn open(connections: &Connections, database: &Path) -> Result<Connection> {
    let conn = open_database(connections, database)?;
    for (step, sql) in TRANSCRIPT_STATEMENTS {
        drop(conn.prepare_cached(sql).at(step)?);
    }
    Ok(conn)
}
