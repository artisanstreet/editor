use crate::error::{AtStep as _, StorageError, operation_error};
use crate::writer::{Tx, WriteFailure};
use crate::{NewItem, Store, read};
use artisan_api::daemon::{BOARD, board::Board};
use artisan_api::{Item, ItemId, ItemKind, Phase, ProjectId, RunId, Seq, Status, Thread, ThreadId};

operation_error!(ReadBoardError(StorageError), "read Daemon activity");
operation_error!(UpdateBoardError(WriteFailure), "save Daemon activity");
operation_error!(ChangesError(StorageError), "read Daemon events from {after} through {through}", after: Seq, through: Seq);
operation_error!(RecentError(StorageError), "read recent messages of {thread}", thread: ThreadId);
operation_error!(ActiveError(StorageError), "read active threads of {project}", project: ProjectId);
operation_error!(PostError(WriteFailure), "deliver response {id} to {thread}", id: ItemId, thread: ThreadId);

fn read_board(conn: &rusqlite::Connection) -> Result<Board, StorageError> {
    read::setting(conn, BOARD)?.map_or_else(|| Ok(Board::default()), read::from_value)
}

impl Store {
    pub async fn daemon_start(&self) -> Result<Seq, ReadBoardError> {
        self.read(|conn| {
            conn.query_row(
                include_str!("sql/daemon/start.sql"),
                [artisan_api::daemon::ENABLED],
                |row| row.get(0),
            )
            .at("daemon/start.sql")
        })
        .await
        .map_err(|cause| ReadBoardError {
            cause: Box::new(cause),
        })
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
            let mut board = read_board(tx)?;
            let previous = board.clone();
            let result = change(&mut board);
            if board != previous {
                tx.save_setting(BOARD.to_owned(), read::to_value(&board)?)?;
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
    ) -> Result<Vec<Item>, ChangesError> {
        self.read(move |conn| {
            read::many(
                conn,
                "daemon/changes.sql",
                include_str!("sql/daemon/changes.sql"),
                [after, through],
            )
        })
        .await
        .map_err(|cause| ChangesError {
            after,
            through,
            cause: Box::new(cause),
        })
    }

    pub async fn daemon_recent(
        &self,
        id: &ThreadId,
        before: Seq,
        limit: u32,
    ) -> Result<Vec<Item>, RecentError> {
        let thread = id.clone();
        self.read(move |conn| {
            read::many(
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

    pub async fn active_in_project(&self, id: &ProjectId) -> Result<Vec<Thread>, ActiveError> {
        let project = id.clone();
        self.read(move |conn| {
            read::many(
                conn,
                "daemon/active.sql",
                include_str!("sql/daemon/active.sql"),
                [project.as_str()],
            )
        })
        .await
        .map_err(|cause| ActiveError {
            project: id.clone(),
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

impl Tx<'_> {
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
        let item = self.upsert_item(NewItem {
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
        })?;
        self.mark_activity(&item.thread_id, item.seq)?;
        Ok(item)
    }
}
