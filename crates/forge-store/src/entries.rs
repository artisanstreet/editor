pub(crate) mod cursor;
mod key;
mod projection;
pub(crate) mod rebuild;

pub(crate) use key::{EntryKey, Lane, NumberedThread, POSITION_MASK};
pub(crate) use projection::{Projection, VERSION, drawn};

use crate::error::{AtStep as _, StorageError};
use crate::read::tag;
use artisan_api::{Item, ItemId, ItemKind, RunId, ThreadId, ToolKind};
use rusqlite::{Connection, OptionalExtension as _, params};

type Result<T, E = StorageError> = std::result::Result<T, E>;

pub(crate) fn numbered<'t>(
    conn: &Connection,
    thread: &'t ThreadId,
) -> Result<Option<NumberedThread<'t>>> {
    Ok(conn
        .prepare_cached(include_str!("sql/entries/number.sql"))
        .at("entries/number.sql")?
        .query_row([thread.as_str()], |row| row.get(0))
        .optional()
        .at("entries/number.sql")?
        .map(|number| NumberedThread::new(thread, number)))
}

pub(crate) fn number<'t>(
    conn: &Connection,
    thread: &'t ThreadId,
    known: Option<i64>,
) -> Result<NumberedThread<'t>> {
    match known {
        Some(number) => Ok(NumberedThread::new(thread, number)),
        None => assign_number(conn, thread),
    }
}

pub(crate) fn number_for_insert<'t>(
    conn: &Connection,
    thread: &'t ThreadId,
) -> Result<NumberedThread<'t>, crate::WriteFailure> {
    let step = "state/thread_exists.sql";
    let known: Option<i64> = conn
        .prepare_cached(include_str!("sql/state/thread_exists.sql"))
        .at(step)?
        .query_row([thread.as_str()], |row| row.get(0))
        .optional()
        .at(step)?
        .ok_or_else(|| crate::WriteFailure::ThreadNotFound {
            thread: thread.clone(),
        })?;
    number(conn, thread, known).map_err(Into::into)
}

fn assign_number<'t>(conn: &Connection, thread: &'t ThreadId) -> Result<NumberedThread<'t>> {
    conn.prepare_cached(include_str!("sql/entries/add_number.sql"))
        .at("entries/add_number.sql")?
        .query_row([thread.as_str()], |row| row.get(0))
        .at("entries/add_number.sql")
        .map(|number| NumberedThread::new(thread, number))
}

pub(crate) struct Previous<'i> {
    pub(crate) item: &'i Item,
    pub(crate) lane: Lane,
    pub(crate) moved: bool,
}

impl Previous<'_> {
    fn can_touch(&self, item: &Item, shown: &Item) -> bool {
        if self.moved || self.item.kind != item.kind {
            return false;
        }
        if let ItemKind::Tool {
            approval: Some(_), ..
        } = &item.kind
        {
            return self.item.transcript_view().kind == shown.kind;
        }
        true
    }
}

pub(crate) fn save(
    conn: &Connection,
    thread: NumberedThread<'_>,
    item: &Item,
    lane: Lane,
    previous: Option<&Previous<'_>>,
) -> Result<()> {
    let key = thread.key(lane, item.position);
    let shown = drawn(conn, item)?;
    if let Some(previous) = previous {
        if previous.lane == lane {
            if previous.can_touch(item, &shown) && touch(conn, key, item)? {
                return Ok(());
            }
            if previous.moved
                && item.parent_id.is_none()
                && matches!(item.kind, ItemKind::UserMessage { .. })
                && item.kind == previous.item.kind
                && assign_run(conn, key, item, previous.item.seq)?
            {
                return Ok(());
            }
            return update(conn, key, item, &Projection::of(item, &shown.kind)?);
        }
        delete(conn, thread.key(previous.lane, item.position), &item.id)?;
    }
    insert(conn, key, item, &Projection::of(item, &shown.kind)?)
}

fn touch(conn: &Connection, key: EntryKey, item: &Item) -> Result<bool> {
    conn.prepare_cached(include_str!("sql/entries/touch.sql"))
        .at("entries/touch.sql")?
        .execute(params![
            key.value(),
            VERSION,
            item.seq,
            tag(&item.status),
            item.updated_at,
        ])
        .at("entries/touch.sql")
        .map(|touched| touched == 1)
}

fn assign_run(
    conn: &Connection,
    key: EntryKey,
    item: &Item,
    previous: artisan_api::Seq,
) -> Result<bool> {
    conn.prepare_cached(include_str!("sql/entries/assign_run.sql"))
        .at("entries/assign_run.sql")?
        .execute(params![
            key.value(),
            VERSION,
            item.id.as_str(),
            previous,
            item.run_id.as_ref().map(RunId::as_str),
            item.seq,
            tag(&item.status),
            item.updated_at,
        ])
        .at("entries/assign_run.sql")
        .map(|updated| updated == 1)
}

fn message_target(kind: &ItemKind) -> Option<&str> {
    let ItemKind::Tool {
        tool: ToolKind::AgentMessage { target, .. },
        ..
    } = kind
    else {
        return None;
    };
    target.as_ref().map(ItemId::as_str)
}

fn insert(conn: &Connection, key: EntryKey, item: &Item, shown: &Projection) -> Result<()> {
    write(
        conn,
        "entries/insert.sql",
        include_str!("sql/entries/insert.sql"),
        key,
        item,
        shown,
    )
    .map(drop)
}

fn update(conn: &Connection, key: EntryKey, item: &Item, shown: &Projection) -> Result<()> {
    let updated = write(
        conn,
        "entries/update.sql",
        include_str!("sql/entries/update.sql"),
        key,
        item,
        shown,
    )?;
    assert_eq!(
        updated, 1,
        "invariant: item {} of thread {} has an entry at {}",
        item.id, item.thread_id, item.position
    );
    Ok(())
}

fn write(
    conn: &Connection,
    step: &'static str,
    sql: &str,
    key: EntryKey,
    item: &Item,
    shown: &Projection,
) -> Result<usize> {
    conn.prepare_cached(sql)
        .at(step)?
        .execute(params![
            key.value(),
            item.id.as_str(),
            item.run_id.as_ref().map(RunId::as_str),
            item.parent_id.as_ref().map(ItemId::as_str),
            item.position,
            message_target(&item.kind),
            item.seq,
            tag(&item.status),
            item.created_at,
            item.updated_at,
            crate::item_row::kind_type(&item.kind),
            VERSION,
            shown.activity,
            shown.bytes,
            shown.lines,
            shown.leaves,
            shown.whole,
            shown.entry,
        ])
        .at(step)
}

pub(crate) fn project(
    conn: &Connection,
    key: EntryKey,
    run: Option<&RunId>,
    item: &Item,
    shown: &Projection,
) -> Result<()> {
    conn.prepare_cached(include_str!("sql/entries/project.sql"))
        .at("entries/project.sql")?
        .execute(params![
            key.value(),
            item.id.as_str(),
            message_target(&item.kind),
            item.seq,
            tag(&item.status),
            item.created_at,
            item.updated_at,
            crate::item_row::kind_type(&item.kind),
            VERSION,
            shown.activity,
            shown.bytes,
            shown.lines,
            shown.leaves,
            shown.whole,
            shown.entry,
            run.map(RunId::as_str),
        ])
        .at("entries/project.sql")?;
    Ok(())
}

fn delete(conn: &Connection, key: EntryKey, item: &ItemId) -> Result<()> {
    let deleted = conn
        .prepare_cached(include_str!("sql/entries/delete.sql"))
        .at("entries/delete.sql")?
        .execute([key.value()])
        .at("entries/delete.sql")?;
    assert_eq!(
        deleted, 1,
        "invariant: item {item} has an entry where it was last saved"
    );
    Ok(())
}

pub(crate) fn remove_thread(conn: &Connection, thread: &ThreadId) -> Result<()> {
    let Some(numbered) = numbered(conn, thread)? else {
        return Ok(());
    };
    let keys = numbered.everything();
    conn.prepare_cached(include_str!("sql/entries/delete_thread.sql"))
        .at("entries/delete_thread.sql")?
        .execute(params![keys.after, keys.before])
        .at("entries/delete_thread.sql")?;
    conn.prepare_cached(include_str!("sql/entries/delete_number.sql"))
        .at("entries/delete_number.sql")?
        .execute([thread.as_str()])
        .at("entries/delete_number.sql")?;
    Ok(())
}

#[cfg(test)]
#[path = "../tests/entries/unit.rs"]
pub(crate) mod tests;
