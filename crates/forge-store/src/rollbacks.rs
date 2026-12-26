use crate::Store;
use crate::error::AtStep as _;
use crate::error::StorageError;
use crate::writer::Tx;
use artisan_api::DatabaseRollback;
use rusqlite::{Connection, params};

crate::error::operation_error!(
    DismissRollbackError(StorageError),
    "dismiss the database rollback notice"
);

impl Tx<'_> {
    pub(crate) fn record_rollback(&self, rollback: &DatabaseRollback) -> Result<(), StorageError> {
        self.execute(
            include_str!("sql/rollbacks/record.sql"),
            params![
                rollback.found,
                rollback.restored,
                rollback.set_aside,
                rollback.at
            ],
        )
        .at("rollbacks/record.sql")?;
        Ok(())
    }
}

pub(crate) struct Checkpoint {
    pub head: artisan_api::Seq,
    pub rollback: Option<DatabaseRollback>,
}

pub(crate) fn checkpoint(conn: &Connection) -> Result<Checkpoint, StorageError> {
    let step = "rollbacks/current.sql";
    conn.prepare_cached(concat!(
        include_str!("sql/rollbacks/notice.sql"),
        include_str!("sql/state/max_seq.sql"),
        include_str!("sql/rollbacks/current.sql"),
    ))
    .at(step)?
    .query_row([], |row| {
        let head = row.get(0)?;
        let rollback = if let Some(found) = row.get(1)? {
            Some(DatabaseRollback {
                found,
                restored: row.get(2)?,
                set_aside: row.get(3)?,
                at: row.get(4)?,
            })
        } else {
            None
        };
        Ok(Checkpoint { head, rollback })
    })
    .at(step)
}

impl Store {
    pub async fn dismiss_rollback(&self) -> Result<(), DismissRollbackError> {
        self.write(|tx| {
            tx.execute(include_str!("sql/rollbacks/dismiss.sql"), [])
                .at("rollbacks/dismiss.sql")?;
            Ok::<_, StorageError>(())
        })
        .await
        .map_err(|cause| DismissRollbackError {
            cause: Box::new(cause),
        })
    }
}
