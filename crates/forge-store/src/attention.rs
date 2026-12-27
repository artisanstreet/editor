use crate::error::{AtStep as _, operation_error};
use crate::{Attention, CONTINUE_AFTER_RESTART_KEY, StorageError, Store, read};
use artisan_api::{Project, RunOutcome};
use rusqlite::Connection;

operation_error!(ReadAttentionError(StorageError), "check pending attention for {attention:?}", attention: Attention);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CurrentAttention {
    Question,
    Stopped(RunOutcome),
}

impl Store {
    pub async fn current_attention(
        &self,
        attention: &Attention,
    ) -> Result<Option<CurrentAttention>, ReadAttentionError> {
        let change = attention.clone();
        self.read(move |conn| {
            let snapshot = conn
                .unchecked_transaction()
                .at("begin the attention snapshot")?;
            let current = current(&snapshot, &change)?;
            snapshot.commit().at("end the attention snapshot")?;
            Ok::<_, StorageError>(current)
        })
        .await
        .map_err(|cause| ReadAttentionError {
            attention: attention.clone(),
            cause: Box::new(cause),
        })
    }
}

fn current(
    conn: &Connection,
    attention: &Attention,
) -> Result<Option<CurrentAttention>, StorageError> {
    let Some(thread) = read::thread(conn, attention.thread())? else {
        return Ok(None);
    };
    if thread.archived || thread.parent_thread_id.is_some() {
        return Ok(None);
    }
    match attention {
        Attention::Question { item, .. } => Ok(read::one::<Project>(
            conn,
            "pending/question_project.sql",
            include_str!("sql/pending/question_project.sql"),
            [
                thread.project_id.as_str(),
                item.as_str(),
                thread.id.as_str(),
            ],
        )?
        .filter(|project| !project.removed)
        .map(|_| CurrentAttention::Question)),
        Attention::Stopped { run, .. } => {
            if read::project(conn, &thread.project_id)?.is_none_or(|project| project.removed)
                || !thread.is_unread()
                || thread.background_work
                || thread.parked_until.is_some()
                || read::awaits_user(conn, &thread.id)?
            {
                return Ok(None);
            }
            let outcome = read::latest_run(conn, &thread.id)?
                .filter(|latest| &latest.id == run)
                .and_then(|latest| RunOutcome::of(latest.status()));
            if outcome == Some(RunOutcome::Interrupted) {
                let key = CONTINUE_AFTER_RESTART_KEY;
                let value = read::setting(conn, key)?;
                if artisan_api::switch_decl(key).switch(value.as_ref()).on() {
                    return Ok(None);
                }
            }
            Ok(outcome.map(CurrentAttention::Stopped))
        }
    }
}
