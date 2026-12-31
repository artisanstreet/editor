use crate::error::{AtStep as _, StorageError, operation_error};
use crate::read;
use crate::writer::{InputFailure, Tx, WriteFailure};
use crate::{Acceptance, Item, NewItem, SendRejected, Store};
use artisan_api::{
    EngineId, ItemId, ItemKind, QueuedChange, QueuedMessage, SendMessage, Status, Thread, ThreadId,
};
use rusqlite::{OptionalExtension as _, params};

operation_error!(QueueMessageError(InputFailure), "queue message {item} in thread {thread}", item: ItemId, thread: ThreadId);
operation_error!(ChangeQueuedError(InputFailure), "change queued message {item} of thread {thread}", item: ItemId, thread: ThreadId);
operation_error!(RemoveQueuedError(InputFailure), "remove queued message {item} of thread {thread}", item: ItemId, thread: ThreadId);
operation_error!(ReadQueuedError(StorageError), "read queued message {item} of thread {thread}", item: ItemId, thread: ThreadId);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Queueing {
    Waiting(QueuedMessage),
    Sent {
        item: Box<Item>,
        created: bool,
        engine: EngineId,
    },
}

impl Store {
    pub async fn queue_message(
        &self,
        thread: ThreadId,
        message: SendMessage,
    ) -> Result<Queueing, QueueMessageError> {
        let blob_dir = self.inner.blob_dir.clone();
        let (item, target) = (message.id.clone(), thread.clone());
        let bytes = crate::encoded::len(&message);
        self.write_carrying(bytes, move |tx| {
            tx.queue_message(thread, message, &blob_dir)
        })
        .await
        .map_err(|cause| QueueMessageError {
            item,
            thread: target,
            cause: Box::new(cause),
        })
    }

    pub async fn queued_message(
        &self,
        thread: &ThreadId,
        item: &ItemId,
    ) -> Result<Option<SendMessage>, ReadQueuedError> {
        let (id, target) = (item.clone(), thread.clone());
        self.read(move |conn| queued(conn, &target, &id))
            .await
            .map_err(|cause| ReadQueuedError {
                item: item.clone(),
                thread: thread.clone(),
                cause: Box::new(cause),
            })
    }

    pub async fn remove_queued(
        &self,
        thread: ThreadId,
        item: ItemId,
    ) -> Result<(), RemoveQueuedError> {
        let (id, target) = (item.clone(), thread.clone());
        self.write(move |tx| {
            let thread = tx.queueing_thread(&target)?;
            if !tx.drop_queued(&target, &id)? {
                return Err(SendRejected::NotQueued(id).into());
            }
            tx.write_thread_metadata(without(thread, &id))?;
            Ok(())
        })
        .await
        .map_err(|cause| RemoveQueuedError {
            item,
            thread,
            cause: Box::new(cause),
        })
    }

    pub async fn change_queued(
        &self,
        thread: ThreadId,
        item: ItemId,
        change: QueuedChange,
    ) -> Result<(), ChangeQueuedError> {
        let (id, target) = (item.clone(), thread.clone());
        let bytes = crate::encoded::len(&change);
        self.write_carrying(bytes, move |tx| tx.change_queued(&target, id, change))
            .await
            .map_err(|cause| ChangeQueuedError {
                item,
                thread,
                cause: Box::new(cause),
            })
    }
}

fn queued(
    conn: &rusqlite::Connection,
    thread: &ThreadId,
    id: &ItemId,
) -> Result<Option<SendMessage>, StorageError> {
    let step = "queued/one.sql";
    conn.prepare_cached(include_str!("sql/queued/one.sql"))
        .at(step)?
        .query_row([id.as_str(), thread.as_str()], |row| {
            row.get::<_, String>(0)
        })
        .optional()
        .at(step)?
        .map(|body| read::from_body(&body))
        .transpose()
}

fn without(mut thread: Thread, id: &ItemId) -> Thread {
    thread.queued.retain(|message| message.id != *id);
    thread
}

fn placed(
    mut queue: Vec<QueuedMessage>,
    id: &ItemId,
    before: Option<&ItemId>,
) -> Option<Vec<QueuedMessage>> {
    let from = queue.iter().position(|message| message.id == *id)?;
    let message = queue.remove(from);
    let to = before.map_or(queue.len(), |next| {
        queue
            .iter()
            .position(|message| message.id == *next)
            .unwrap_or(0)
    });
    queue.insert(to, message);
    Some(queue)
}

impl Tx<'_> {
    fn queueing_thread(&self, id: &ThreadId) -> Result<Thread, InputFailure> {
        read::thread(self, id)?.ok_or_else(|| SendRejected::ThreadNotFound(id.clone()).into())
    }

    fn occupied(&self, thread: &ThreadId) -> Result<bool, StorageError> {
        Ok(
            read::latest_run(self, thread)?.is_some_and(|run| run.is_live())
                || self.has_waiting_turn(thread)?,
        )
    }

    fn has_waiting_turn(&self, thread: &ThreadId) -> Result<bool, StorageError> {
        Ok(read::continue_request(self, thread)?.is_some()
            || read::ChildStates::new(self).has_runnable_input(thread)?)
    }

    fn queue_message(
        &mut self,
        thread_id: ThreadId,
        message: SendMessage,
        blob_dir: &std::path::Path,
    ) -> Result<Queueing, InputFailure> {
        if let Some(waiting) = self.queued_before(&thread_id, &message)? {
            return Ok(Queueing::Waiting(waiting));
        }
        let sent_before = read::item(self, &message.id)?.is_some();
        if sent_before || !self.occupied(&thread_id)? {
            let (item, created, engine) = self.send_message(
                thread_id,
                message,
                Acceptance {
                    remember_config: true,
                    ..Acceptance::default()
                },
                blob_dir,
            )?;
            return Ok(Queueing::Sent {
                item: Box::new(item),
                created,
                engine,
            });
        }
        let mut thread = self.queueing_thread(&thread_id)?;
        crate::writer::check_input(message.text.len() as u64, &message.images, blob_dir)?;
        if let Some(config) = &message.config {
            crate::writer::check_config(config)?;
            self.remember_config(config)?;
        }
        let waiting = QueuedMessage::of(&message);
        self.clear_draft(message.draft.as_ref())?;
        let message = SendMessage {
            draft: None,
            ..message
        };
        let step = "queued/insert.sql";
        self.prepare_cached(include_str!("sql/queued/insert.sql"))
            .at(step)?
            .execute(params![
                message.id.as_str(),
                thread_id.as_str(),
                read::to_body(&message)?
            ])
            .at(step)?;
        thread.queued.push(waiting.clone());
        self.write_thread_metadata(thread)?;
        Ok(Queueing::Waiting(waiting))
    }

    fn queued_before(
        &self,
        thread: &ThreadId,
        message: &SendMessage,
    ) -> Result<Option<QueuedMessage>, InputFailure> {
        let step = "queued/thread_of.sql";
        let holder: Option<String> = self
            .prepare_cached(include_str!("sql/queued/thread_of.sql"))
            .at(step)?
            .query_row([message.id.as_str()], |row| row.get(0))
            .optional()
            .at(step)?;
        if holder.is_none() {
            return Ok(None);
        }
        match queued(self, thread, &message.id)? {
            Some(saved) if saved.text == message.text && saved.images == message.images => {
                Ok(Some(QueuedMessage::of(&saved)))
            }
            Some(_) | None => Err(SendRejected::IdConflict(message.id.clone()).into()),
        }
    }

    fn change_queued(
        &mut self,
        thread: &ThreadId,
        id: ItemId,
        change: QueuedChange,
    ) -> Result<(), InputFailure> {
        let mut thread = self.queueing_thread(thread)?;
        match change {
            QueuedChange::Text { text } => {
                let Some(message) = queued(self, &thread.id, &id)? else {
                    return Err(SendRejected::NotQueued(id).into());
                };
                crate::writer::check_text(text.len() as u64)?;
                let message = SendMessage { text, ..message };
                let step = "queued/update.sql";
                self.prepare_cached(include_str!("sql/queued/update.sql"))
                    .at(step)?
                    .execute(params![
                        id.as_str(),
                        thread.id.as_str(),
                        read::to_body(&message)?
                    ])
                    .at(step)?;
                *thread
                    .queued
                    .iter_mut()
                    .find(|waiting| waiting.id == id)
                    .unwrap_or_else(|| {
                        unreachable!(
                            "invariant: stored queued message {id} is listed on its thread"
                        )
                    }) = QueuedMessage::of(&message);
            }
            QueuedChange::Place { before } => {
                let Some(order) = placed(thread.queued, &id, before.as_ref()) else {
                    return Err(SendRejected::NotQueued(id).into());
                };
                thread.queued = order;
            }
        }
        self.write_thread_metadata(thread)?;
        Ok(())
    }

    fn drop_queued(&self, thread: &ThreadId, id: &ItemId) -> Result<bool, StorageError> {
        let step = "queued/delete.sql";
        let dropped = self
            .prepare_cached(include_str!("sql/queued/delete.sql"))
            .at(step)?
            .execute([id.as_str(), thread.as_str()])
            .at(step)?;
        Ok(dropped > 0)
    }

    pub(crate) fn deliver_next_queued(&mut self, id: &ThreadId) -> Result<(), WriteFailure> {
        let Some(thread) = read::thread(self, id)?.filter(|thread| !thread.archived) else {
            return Ok(());
        };
        let Some(next) = thread.queued.first().map(|message| message.id.clone()) else {
            return Ok(());
        };
        if self.has_waiting_turn(id)? {
            return Ok(());
        }
        let message = queued(self, id, &next)?.unwrap_or_else(|| {
            unreachable!("invariant: queued message {next} listed on thread {id} is stored")
        });
        self.deliver_queued(thread, message)?;
        Ok(())
    }

    fn deliver_queued(
        &mut self,
        thread: Thread,
        message: SendMessage,
    ) -> Result<Item, WriteFailure> {
        let id = message.id.clone();
        let mut thread = without(thread, &id);
        let new = NewItem {
            id: id.clone(),
            thread_id: thread.id.clone(),
            run_id: None,
            parent_id: None,
            native_id: None,
            status: Status::Running,
            kind: ItemKind::UserMessage {
                text: message.text.into(),
                images: message.images,
                steer: false,
                from_agent: None,
                sender: None,
            },
        };
        let item = self.save_item(crate::fresh_item(new, self.now()), None)?;
        self.drop_queued(&thread.id, &id)?;
        self.answered_daemon(&thread, &item)?;
        if let Some(config) = message.config {
            thread.config = config;
        }
        thread.prompted_at = Some(item.created_at);
        self.accept_command(thread, item.seq, false, None)?;
        Ok(item)
    }
}
