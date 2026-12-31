use crate::error::{AtStep as _, operation_error};
use crate::{Attention, CONTINUE_AFTER_RESTART_KEY, StorageError, Store, read};
use artisan_api::daemon::{ENABLED, PROFILE, Profile};
use artisan_api::{AttentionPolicy, AttentionReason, Project, RunOutcome};
use rusqlite::Connection;

operation_error!(ReadAttentionError(StorageError), "check pending attention for {attention:?}", attention: Attention);

impl Store {
    pub async fn current_attention(
        &self,
        attention: &Attention,
    ) -> Result<Option<AttentionReason>, ReadAttentionError> {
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
) -> Result<Option<AttentionReason>, StorageError> {
    let Some(thread) = read::thread(conn, attention.thread())? else {
        return Ok(None);
    };
    let reason = match attention {
        Attention::Question { item, .. } => read::one::<Project>(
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
        .map(|_| AttentionReason::Question),
        Attention::Stopped { .. } if !thread.is_unread() => None,
        Attention::Stopped { run, .. } => read::unattended_run(conn, &thread)?
            .filter(|latest| &latest.id == run)
            .and_then(|latest| RunOutcome::of(latest.status()))
            .map(AttentionReason::Stopped),
    };
    let Some(reason) = reason else {
        return Ok(None);
    };
    let assistant = if thread.is_daemon() {
        assistant(conn)?
    } else {
        None
    };
    let policy = AttentionPolicy {
        assistant: assistant.as_ref(),
        continues_after_restart: switched_on(conn, CONTINUE_AFTER_RESTART_KEY)?,
    };
    Ok(policy.notifies(&thread, reason).then_some(reason))
}

fn switched_on(conn: &Connection, key: &str) -> Result<bool, StorageError> {
    let value = read::setting(conn, key)?;
    Ok(artisan_api::switch_decl(key).switch(value.as_ref()).on())
}

fn assistant(conn: &Connection) -> Result<Option<Profile>, StorageError> {
    if !switched_on(conn, ENABLED)? {
        return Ok(None);
    }
    Ok(Some(read::setting(conn, PROFILE)?.map_or_else(
        || Ok(Profile::default()),
        read::from_value,
    )?))
}
