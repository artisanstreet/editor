use crate::content::ContentError;
use crate::entries::cursor::{self, AgentSources, Direction, Entry, Merged, TopLevelSources};
use crate::entries::{NumberedThread, POSITION_MASK, VERSION};
use crate::error::AtStep as _;
use crate::error::StorageError;
use crate::item_row::Prior;
use artisan_api::{
    EditTotals, Envelope, Event, Item, ItemId, ItemsPage, ItemsQuery, Project, ProjectId, Run,
    RunId, Seq, Thread, ThreadEdits, ThreadId,
};
use rusqlite::{Connection, OptionalExtension, Params, params};
use serde::{Serialize, de::DeserializeOwned};
use std::borrow::Cow;
use std::collections::HashMap;

type Result<T, E = StorageError> = std::result::Result<T, E>;

const DEFAULT_PAGE: usize = 100;
const MAX_PAGE: usize = 500;
pub const WAITING_ITEMS: usize = 1000;
pub const MAX_SEARCH_BYTES: usize = 256;
const MAX_REPLAY_BYTES: usize = 16 * 1024 * 1024;

pub(crate) fn to_body<T: Serialize + ?Sized>(value: &T) -> Result<String> {
    serde_json::to_string(value).map_err(StorageError::encode::<T>)
}

pub(crate) fn from_body<T: DeserializeOwned>(body: &str) -> Result<T> {
    serde_json::from_str(body).map_err(StorageError::decode::<T>)
}

pub(crate) fn from_value<T: DeserializeOwned>(value: serde_json::Value) -> Result<T> {
    serde_json::from_value(value).map_err(StorageError::decode::<T>)
}

pub(crate) fn to_value<T: Serialize + ?Sized>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(StorageError::encode::<T>)
}

pub(crate) fn tag<T: Serialize>(value: &T) -> String {
    match serde_json::to_value(value) {
        Ok(serde_json::Value::String(tag)) => tag,
        Ok(other) => unreachable!("invariant: stored statuses are unit variants, not {other}"),
        Err(error) => unreachable!("invariant: stored statuses always encode: {error}"),
    }
}

pub(crate) fn untag<T: DeserializeOwned>(tag: String) -> Result<T> {
    from_value(serde_json::Value::String(tag))
}

pub(crate) struct JsonBody<T>(serde_json::Result<T>);

impl<T> JsonBody<T> {
    pub(crate) fn decode(self) -> Result<T> {
        self.0.map_err(StorageError::decode::<T>)
    }
}

impl<T: DeserializeOwned> rusqlite::types::FromSql for JsonBody<T> {
    fn column_result(value: rusqlite::types::ValueRef<'_>) -> rusqlite::types::FromSqlResult<Self> {
        Ok(Self(serde_json::from_str(value.as_str()?)))
    }
}

pub(crate) fn json_column<T: DeserializeOwned>(
    row: &rusqlite::Row<'_>,
    index: usize,
) -> rusqlite::Result<serde_json::Result<T>> {
    Ok(row.get::<_, JsonBody<T>>(index)?.0)
}

pub(crate) fn setting_row(
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<(String, serde_json::Result<serde_json::Value>)> {
    Ok((row.get(0)?, json_column(row, 1)?))
}

pub(crate) fn one<T: DeserializeOwned>(
    conn: &Connection,
    step: &'static str,
    sql: &str,
    params: impl Params,
) -> Result<Option<T>> {
    conn.prepare_cached(sql)
        .at(step)?
        .query_row(params, |row| row.get::<_, JsonBody<T>>(0))
        .optional()
        .at(step)?
        .map(JsonBody::decode)
        .transpose()
}

pub(crate) fn many<T: DeserializeOwned>(
    conn: &Connection,
    step: &'static str,
    sql: &str,
    params: impl Params,
) -> Result<Vec<T>> {
    let mut statement = conn.prepare_cached(sql).at(step)?;
    let rows = statement
        .query_map(params, |row| row.get::<_, JsonBody<T>>(0))
        .at(step)?;
    rows.map(|body| body.at(step)?.decode()).collect()
}

pub(crate) fn max_seq(conn: &Connection) -> Result<Seq> {
    let step = "state/max_seq.sql";
    conn.prepare_cached(include_str!("sql/state/max_seq.sql"))
        .at(step)?
        .query_row([], |row| row.get(0))
        .at(step)
}

fn scalar<T: rusqlite::types::FromSql>(
    conn: &Connection,
    step: &'static str,
    sql: &str,
    params: impl Params,
) -> Result<T> {
    conn.prepare_cached(sql)
        .at(step)?
        .query_row(params, |row| row.get(0))
        .at(step)
}

pub(crate) fn settled_threads(conn: &Connection) -> Result<u32> {
    scalar(
        conn,
        "state/settled_threads.sql",
        include_str!("sql/state/settled_threads.sql"),
        [],
    )
}

pub(crate) fn project(conn: &Connection, id: &ProjectId) -> Result<Option<Project>> {
    one(
        conn,
        "state/project.sql",
        include_str!("sql/state/project.sql"),
        [id.as_str()],
    )
}

pub(crate) fn thread(conn: &Connection, id: &ThreadId) -> Result<Option<Thread>> {
    one(
        conn,
        "state/thread.sql",
        include_str!("sql/state/thread.sql"),
        [id.as_str()],
    )
}

pub(crate) fn thread_with_latest_run(
    conn: &Connection,
    id: &ThreadId,
) -> Result<Option<(Thread, Option<Run>)>> {
    thread_with(
        conn,
        "state/thread_with_latest_run.sql",
        include_str!("sql/state/thread_with_latest_run.sql"),
        [id.as_str()],
    )
}

pub(crate) fn thread_pair(
    conn: &Connection,
    caller: &ThreadId,
    target: &ThreadId,
) -> Result<Option<(Thread, Option<Thread>)>> {
    if caller == target {
        return Ok(thread(conn, caller)?.map(|sender| (sender.clone(), Some(sender))));
    }
    thread_with(
        conn,
        "state/thread_pair.sql",
        include_str!("sql/state/thread_pair.sql"),
        [caller.as_str(), target.as_str()],
    )
}

fn thread_with<T: DeserializeOwned>(
    conn: &Connection,
    step: &'static str,
    sql: &str,
    values: impl Params,
) -> Result<Option<(Thread, Option<T>)>> {
    conn.prepare_cached(sql)
        .at(step)?
        .query_row(values, |row| {
            Ok((
                row.get::<_, JsonBody<Thread>>(0)?,
                row.get::<_, Option<JsonBody<T>>>(1)?,
            ))
        })
        .optional()
        .at(step)?
        .map(|(thread, related)| Ok((thread.decode()?, related.map(JsonBody::decode).transpose()?)))
        .transpose()
}

fn item_body(row: &rusqlite::Row<'_>) -> rusqlite::Result<Item> {
    let body = row.get_ref(0)?.as_str()?;
    serde_json::from_str(body).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(error))
    })
}

pub(crate) fn item_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Item> {
    let item = item_body(row)?;
    Ok(Item {
        id: ItemId(row.get(1)?),
        thread_id: ThreadId(row.get(2)?),
        position: row.get(3)?,
        ..item
    })
}
pub(crate) fn items(
    conn: &Connection,
    step: &'static str,
    sql: &str,
    params: impl Params,
) -> Result<Vec<Item>> {
    conn.prepare_cached(sql)
        .at(step)?
        .query_map(params, item_row)
        .at(step)?
        .collect::<rusqlite::Result<_>>()
        .at(step)
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Carried {
    pub id: ItemId,
    pub native: String,
    pub run: RunId,
    pub parent: Option<ItemId>,
    pub status: artisan_api::Status,
}

pub(crate) fn carried(conn: &Connection, thread: &ThreadId) -> Result<Vec<Carried>> {
    let step = "items/carried.sql";
    let rows: Vec<(String, String, String, Option<String>, String)> = conn
        .prepare_cached(include_str!("sql/items/carried.sql"))
        .at(step)?
        .query_map([thread.as_str()], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
            ))
        })
        .at(step)?
        .collect::<rusqlite::Result<_>>()
        .at(step)?;
    rows.into_iter()
        .map(|(id, native, run, parent, status)| {
            Ok(Carried {
                id: ItemId::from(id),
                native,
                run: RunId::from(run),
                parent: parent.map(ItemId::from),
                status: untag(status)?,
            })
        })
        .collect()
}

pub(crate) fn item(conn: &Connection, id: &ItemId) -> Result<Option<Item>> {
    conn.prepare_cached(include_str!("sql/items/by_id.sql"))
        .at("items/by_id.sql")?
        .query_row([id.as_str()], item_row)
        .optional()
        .at("items/by_id.sql")
}

pub(crate) fn item_in_project(
    conn: &Connection,
    id: &ItemId,
    project: &ProjectId,
) -> Result<Option<Item>> {
    let step = "items/in_project.sql";
    let row = conn
        .prepare_cached(include_str!("sql/items/in_project.sql"))
        .at(step)?
        .query_row([id.as_str()], |row| {
            Ok((item_row(row)?, row.get::<_, Option<JsonBody<Thread>>>(4)?))
        })
        .optional()
        .at(step)?;
    match row {
        Some((item, Some(thread))) => Ok((thread.decode()?.project_id == *project).then_some(item)),
        Some((_, None)) | None => Ok(None),
    }
}

pub(crate) fn settling_task(
    conn: &Connection,
    task: &ItemId,
    child: &ThreadId,
) -> Result<Option<(Item, bool, bool)>> {
    let step = "items/settling_agent.sql";
    conn.prepare_cached(concat!(
        include_str!("sql/items/waiting.sql"),
        include_str!("sql/items/settling_agent.sql")
    ))
    .at(step)?
    .query_row([task.as_str(), child.as_str()], |row| {
        Ok((item_row(row)?, row.get(4)?, row.get(5)?))
    })
    .optional()
    .at(step)
}

pub(crate) fn item_for_update<'a>(
    conn: &Connection,
    id: &ItemId,
    native_id: Option<&'a str>,
) -> Result<(Option<Prior>, Option<&'a str>)> {
    let Some(native_id) = native_id else {
        return Ok((item(conn, id)?.map(Prior::unplaced), None));
    };
    let step = "items/by_id_for_update.sql";
    let existing = conn
        .prepare_cached(include_str!("sql/items/by_id_for_update.sql"))
        .at(step)?
        .query_row(params![id.as_str(), native_id], |row| {
            Ok((Prior::from_row(row)?, row.get::<_, bool>(14)?))
        })
        .optional()
        .at(step)?;
    Ok(match existing {
        Some((item, changed)) => (Some(item), changed.then_some(native_id)),
        None => (None, Some(native_id)),
    })
}

pub(crate) fn item_by_native(
    conn: &Connection,
    thread_id: &ThreadId,
    run_id: Option<&RunId>,
    native_id: &str,
) -> Result<Option<Item>> {
    conn.prepare_cached(include_str!("sql/items/by_native.sql"))
        .at("items/by_native.sql")?
        .query_row(
            params![thread_id.as_str(), native_id, run_id.map(RunId::as_str)],
            item_row,
        )
        .optional()
        .at("items/by_native.sql")
}

pub(crate) fn agent_by_address(
    conn: &Connection,
    thread_id: &ThreadId,
    address: &str,
) -> Result<Option<ItemId>> {
    conn.prepare_cached(include_str!("sql/items/agent_by_address.sql"))
        .at("items/agent_by_address.sql")?
        .query_row(params![thread_id.as_str(), address], |row| {
            row.get::<_, String>(0)
        })
        .optional()
        .map(|id| id.map(ItemId))
        .at("items/agent_by_address.sql")
}

pub(crate) fn held_agent_labels(
    conn: &Connection,
    thread_id: &ThreadId,
    except: &ItemId,
) -> Result<Vec<String>> {
    let mut statement = conn
        .prepare_cached(include_str!("sql/items/held_agent_labels.sql"))
        .at("items/held_agent_labels.sql")?;
    let labels = statement
        .query_map([thread_id.as_str(), except.as_str()], |row| {
            row.get::<_, String>(0)
        })
        .at("items/held_agent_labels.sql")?
        .collect::<rusqlite::Result<Vec<_>>>()
        .at("items/held_agent_labels.sql")?;
    Ok(labels)
}

#[derive(Debug)]
pub struct StreamSeed {
    pub active_runs: Vec<Run>,
    pub waiting: Vec<artisan_api::PendingItem>,
    pub turn_holders: Vec<artisan_api::PendingItem>,
}

pub(crate) fn stream_seed(conn: &Connection, since: Seq) -> Result<StreamSeed> {
    stream_seed_scoped(conn, since, None)
}

pub(crate) fn stream_seed_scoped(
    conn: &Connection,
    since: Seq,
    observed: Option<&ThreadId>,
) -> Result<StreamSeed> {
    let mut active_runs = Vec::new();
    if since != 0 {
        let step = "state/seed_runs.sql";
        let mut statement = conn
            .prepare_cached(include_str!("sql/state/seed_runs.sql"))
            .at(step)?;
        let mut rows = statement
            .query(params![
                crate::threads::LIVE_RUNS,
                since.min(i64::MAX as u64)
            ])
            .at(step)?;
        while let Some(row) = rows.next().at(step)? {
            if let Some(run) = row.get::<_, Option<JsonBody<Run>>>(0).at(step)? {
                active_runs.push(Run {
                    config: None,
                    session_id: None,
                    ..run.decode()?
                });
            }
        }
    }
    let waiting = items_awaiting_user(conn)?;
    let turn_holders = turn_holders_except(conn, observed)?;
    Ok(StreamSeed {
        active_runs,
        waiting,
        turn_holders,
    })
}

pub(crate) fn items_awaiting_user(conn: &Connection) -> Result<Vec<artisan_api::PendingItem>> {
    let mut statement = conn
        .prepare_cached(include_str!("sql/pending/awaiting_user.sql"))
        .at("pending/awaiting_user.sql")?;
    statement
        .query_map([WAITING_ITEMS], |row| {
            Ok(artisan_api::PendingItem {
                id: ItemId(row.get(0)?),
                thread_id: ThreadId(row.get(1)?),
            })
        })
        .at("pending/awaiting_user.sql")?
        .collect::<rusqlite::Result<Vec<_>>>()
        .at("pending/awaiting_user.sql")
}

pub(crate) fn items_holding_the_turn(conn: &Connection) -> Result<Vec<artisan_api::PendingItem>> {
    turn_holders_except(conn, None)
}

fn turn_holders_except(
    conn: &Connection,
    observed: Option<&ThreadId>,
) -> Result<Vec<artisan_api::PendingItem>> {
    let step = "items/running.sql";
    let mut statement = conn
        .prepare_cached(include_str!("sql/items/running.sql"))
        .at(step)?;
    let mut rows = statement.query([observed.map(ThreadId::as_str)]).at(step)?;
    let mut holders = Vec::new();
    while let Some(row) = rows.next().at(step)? {
        if item_body(row).at(step)?.holds_the_turn() {
            holders.push(artisan_api::PendingItem {
                id: ItemId(row.get(1).at(step)?),
                thread_id: ThreadId(row.get(2).at(step)?),
            });
        }
    }
    Ok(holders)
}

pub(crate) fn pending_threads(
    conn: &Connection,
    limit: usize,
    excluded: &[ThreadId],
    now: artisan_api::Timestamp,
) -> Result<Vec<ThreadId>> {
    let mut query = conn
        .prepare_cached(concat!(
            include_str!("sql/pending/by_sequence.sql"),
            include_str!("sql/pending/ready_inputs.sql"),
            include_str!("sql/pending/runnable_inputs.sql"),
            include_str!("sql/pending/threads.sql")
        ))
        .at("pending/threads.sql")?;
    let excluded = if excluded.is_empty() {
        None
    } else {
        Some(to_body(excluded)?)
    };
    query
        .query_map(params![excluded, limit, now], |row| row.get::<_, String>(0))
        .at("pending/threads.sql")?
        .map(|row| row.map(ThreadId))
        .collect::<rusqlite::Result<_>>()
        .at("pending/threads.sql")
}

pub(crate) fn continue_pending(conn: &Connection, thread: &ThreadId) -> Result<bool> {
    scalar(
        conn,
        "continues/pending.sql",
        include_str!("sql/continues/pending.sql"),
        [thread.as_str()],
    )
}

pub(crate) fn continue_request(
    conn: &Connection,
    thread: &ThreadId,
) -> Result<Option<artisan_api::Continuation>> {
    let reason: Option<String> = conn
        .prepare_cached(include_str!("sql/pending/continue_request.sql"))
        .at("pending/continue_request.sql")?
        .query_row([thread.as_str()], |row| row.get(0))
        .optional()
        .at("pending/continue_request.sql")?;
    reason.map(untag).transpose()
}

pub(crate) fn pending_inputs(
    conn: &Connection,
    thread_id: &ThreadId,
    blob_dir: &std::path::Path,
) -> Result<crate::PendingInputs> {
    const BATCH_ROWS: usize = 32;
    const BATCH_BYTES: usize = 4 * 1024 * 1024;
    let tx = conn.unchecked_transaction().at("begin a read snapshot")?;
    let mut query = tx
        .prepare_cached(concat!(
            include_str!("sql/pending/by_position.sql"),
            include_str!("sql/pending/ready_inputs.sql"),
            include_str!("sql/pending/running_inputs.sql")
        ))
        .at("pending/running_inputs.sql")?;
    let mut rows = query
        .query([thread_id.as_str()])
        .at("pending/running_inputs.sql")?;
    let mut items = Vec::with_capacity(BATCH_ROWS);
    let mut bytes = 0usize;
    let mut image_bytes = 0u64;
    while let Some(row) = rows.next().at("pending/running_inputs.sql")? {
        let body = row
            .get_ref(0)
            .at("pending/running_inputs.sql")?
            .as_str()
            .map_err(rusqlite::Error::from)
            .at("pending/running_inputs.sql")?;
        let item = item_row(row).at("pending/running_inputs.sql")?;
        let payload_bytes = if let artisan_api::ItemKind::UserMessage {
            text: artisan_api::TextContent::Stored(source),
            ..
        } = &item.kind
        {
            usize::try_from(source.bytes).unwrap_or(usize::MAX)
        } else {
            0
        };
        let next_bytes = body.len().saturating_add(payload_bytes);
        if !items.is_empty() && bytes.saturating_add(next_bytes) > BATCH_BYTES {
            break;
        }
        let next_images = if let artisan_api::ItemKind::UserMessage { images, .. } = &item.kind {
            crate::blobs::input_images(blob_dir, images)
                .map_or(128 * 1024 * 1024 + 1, |(_, bytes)| bytes)
        } else {
            0
        };
        if !items.is_empty() && image_bytes.saturating_add(next_images) > 128 * 1024 * 1024 {
            break;
        }
        bytes = bytes.saturating_add(next_bytes);
        image_bytes = image_bytes.saturating_add(next_images);
        items.push(item);
        if bytes >= BATCH_BYTES {
            break;
        }
    }
    let cutoff = items.iter().map(|item| item.seq).max().unwrap_or(0);
    Ok(crate::PendingInputs { items, cutoff })
}

pub(crate) fn run(conn: &Connection, id: &RunId) -> Result<Option<Run>> {
    one(
        conn,
        "runs/by_id.sql",
        include_str!("sql/runs/by_id.sql"),
        [id.as_str()],
    )
}

pub(crate) fn recovery_runs(conn: &Connection, scope: Option<&str>) -> Result<Vec<(RunId, Run)>> {
    let step = "recovery/runs.sql";
    let mut statement = conn
        .prepare_cached(include_str!("sql/recovery/runs.sql"))
        .at(step)?;
    let mut rows = statement.query([scope]).at(step)?;
    let mut runs = Vec::new();
    while let Some(row) = rows.next().at(step)? {
        let run = row.get::<_, JsonBody<Run>>(1).at(step)?.decode()?;
        let id = RunId::from(row.get::<_, String>(0).at(step)?);
        runs.push((id, run));
    }
    Ok(runs)
}

pub(crate) fn latest_run(conn: &Connection, thread_id: &ThreadId) -> Result<Option<Run>> {
    ChildStates::new(conn).latest_run(thread_id)
}

pub(crate) fn child_launch_run(
    conn: &Connection,
    thread: &ThreadId,
    parent: &ThreadId,
) -> Result<Option<crate::LaunchRun>> {
    let step = "runs/child_launch.sql";
    conn.prepare_cached(include_str!("sql/runs/child_launch.sql"))
        .at(step)?
        .query_row(params![thread.as_str(), parent.as_str()], |row| {
            Ok((row.get::<_, bool>(0)?, row.get::<_, JsonBody<Run>>(1)?))
        })
        .optional()
        .at(step)?
        .map(|(own, body)| {
            let run = body.decode()?;
            Ok(if own {
                crate::LaunchRun::Previous(run)
            } else {
                crate::LaunchRun::Parent(run)
            })
        })
        .transpose()
}

pub(crate) fn unattended_run(conn: &Connection, thread: &Thread) -> Result<Option<Run>> {
    let step = "pending/result.sql";
    let mut query = conn
        .prepare_cached(include_str!("sql/pending/result.sql"))
        .at(step)?;
    let mut rows = query
        .query([thread.id.as_str(), thread.project_id.as_str()])
        .at(step)?;
    let Some(row) = rows.next().at(step)? else {
        return Ok(None);
    };
    if row
        .get::<_, JsonBody<Project>>(0)
        .at(step)?
        .decode()?
        .removed
    {
        return Ok(None);
    }
    row.get::<_, Option<JsonBody<Run>>>(1)
        .at(step)?
        .map(JsonBody::decode)
        .transpose()
}

pub(crate) fn awaits_user(conn: &Connection, thread: &ThreadId) -> Result<bool> {
    scalar(
        conn,
        "items/awaits_user.sql",
        concat!(
            include_str!("sql/items/waiting.sql"),
            include_str!("sql/items/awaits_user.sql")
        ),
        [thread.as_str()],
    )
}

pub(crate) fn child_context(conn: &Connection, child: &ThreadId) -> Result<crate::ChildContext> {
    let step = "state/child_context.sql";
    let (thread, awaits_user) = conn
        .prepare_cached(concat!(
            include_str!("sql/items/waiting.sql"),
            include_str!("sql/state/child_context.sql")
        ))
        .at(step)?
        .query_row([child.as_str()], |row| {
            Ok((row.get::<_, Option<JsonBody<Thread>>>(0)?, row.get(1)?))
        })
        .at(step)?;
    Ok(crate::ChildContext {
        config: thread
            .map(JsonBody::decode)
            .transpose()?
            .map(|thread| thread.config),
        awaits_user,
    })
}

pub(crate) fn child_requests(
    conn: &Connection,
    child: &ThreadId,
) -> Result<crate::ChildRequests, ContentError> {
    let mut requests = crate::ChildRequests::default();
    for item in items(
        conn,
        "items/child_requests.sql",
        include_str!("sql/items/child_requests.sql"),
        [child.as_str()],
    )? {
        match open_question(conn, item)? {
            Some(question) => requests.questions.push(question),
            None => requests.approval = true,
        }
    }
    Ok(requests)
}

pub(crate) fn open_questions(conn: &Connection, child: &ThreadId) -> Result<Vec<Item>> {
    items(
        conn,
        "items/open_questions.sql",
        include_str!("sql/items/open_questions.sql"),
        [child.as_str()],
    )
}

pub(crate) fn open_question(
    conn: &Connection,
    mut item: Item,
) -> Result<Option<artisan_api::AgentQuestion>, ContentError> {
    crate::collection::hydrate_item(conn, &mut item.kind)?;
    let artisan_api::ItemKind::Question {
        blocking,
        questions: artisan_api::Collection::Inline(mut questions),
        ..
    } = item.kind
    else {
        return Ok(None);
    };
    for question in &mut questions {
        question.text = crate::content::resolve(conn, &question.text)?.into();
    }
    Ok(Some(artisan_api::AgentQuestion {
        id: item.id,
        blocking,
        questions,
    }))
}

pub(crate) fn agent_threads(conn: &Connection, parent: &ThreadId) -> Result<Vec<Thread>> {
    many(
        conn,
        "state/agent_threads.sql",
        include_str!("sql/state/agent_threads.sql"),
        [parent.as_str()],
    )
}

pub(crate) fn local_agents(
    conn: &Connection,
    parent: &ThreadId,
) -> Result<Vec<(Thread, Item, bool)>> {
    let step = "state/local_agents.sql";
    let mut statement = conn
        .prepare_cached(concat!(
            include_str!("sql/items/waiting.sql"),
            include_str!("sql/state/local_agents.sql")
        ))
        .at(step)?;
    let mut rows = statement.query([parent.as_str()]).at(step)?;
    let mut found = Vec::new();
    while let Some(row) = rows.next().at(step)? {
        let thread = row.get::<_, JsonBody<Thread>>(4).at(step)?.decode()?;
        if !matches!(row.get_ref(1).at(step)?, rusqlite::types::ValueRef::Null) {
            found.push((thread, item_row(row).at(step)?, row.get(5).at(step)?));
        }
    }
    Ok(found)
}

pub(crate) fn agent_tree(conn: &Connection, root: &ThreadId) -> Result<Vec<ThreadId>> {
    let mut statement = conn
        .prepare_cached(include_str!("sql/state/agent_tree.sql"))
        .at("state/agent_tree.sql")?;
    let rows = statement
        .query_map([root.as_str()], |row| {
            Ok(ThreadId::from(row.get::<_, String>(0)?))
        })
        .at("state/agent_tree.sql")?;
    rows.collect::<rusqlite::Result<Vec<_>>>()
        .at("state/agent_tree.sql")
}

pub(crate) fn remote_agents(conn: &Connection, parent: &ThreadId) -> Result<Vec<Item>> {
    items(
        conn,
        "state/remote_agents.sql",
        include_str!("sql/state/remote_agents.sql"),
        [parent.as_str()],
    )
}

pub(crate) fn last_reply(
    conn: &Connection,
    thread: &ThreadId,
) -> Result<Option<crate::AgentReply>, ContentError> {
    ChildStates::new(conn).last_reply(thread)
}

fn statement<'a, 'conn>(
    conn: &'conn Connection,
    slot: &'a mut Option<rusqlite::CachedStatement<'conn>>,
    step: &'static str,
    sql: &'static str,
) -> Result<&'a mut rusqlite::CachedStatement<'conn>> {
    match slot {
        Some(query) => Ok(query),
        None => Ok(slot.insert(conn.prepare_cached(sql).at(step)?)),
    }
}

pub(crate) struct ChildStates<'a> {
    conn: &'a Connection,
    watched: Option<rusqlite::CachedStatement<'a>>,
    runnable: Option<rusqlite::CachedStatement<'a>>,
    latest: Option<rusqlite::CachedStatement<'a>>,
    reply: Option<rusqlite::CachedStatement<'a>>,
}

impl<'a> ChildStates<'a> {
    pub(crate) const fn new(conn: &'a Connection) -> Self {
        Self {
            conn,
            watched: None,
            runnable: None,
            latest: None,
            reply: None,
        }
    }

    fn latest_run(&mut self, thread: &ThreadId) -> Result<Option<Run>> {
        let step = "runs/latest.sql";
        statement(
            self.conn,
            &mut self.latest,
            step,
            include_str!("sql/runs/latest.sql"),
        )?
        .query_row([thread.as_str()], |row| row.get::<_, JsonBody<Run>>(0))
        .optional()
        .at(step)?
        .map(JsonBody::decode)
        .transpose()
    }

    fn last_reply(&mut self, thread: &ThreadId) -> Result<Option<crate::AgentReply>, ContentError> {
        let step = "state/last_reply.sql";
        let item = statement(
            self.conn,
            &mut self.reply,
            step,
            include_str!("sql/state/last_reply.sql"),
        )?
        .query_row([thread.as_str()], item_body)
        .optional()
        .at(step)?;
        let Some(artisan_api::ItemKind::AssistantMessage { text, .. }) = item.map(|item| item.kind)
        else {
            return Ok(None);
        };
        Ok(Some(match text {
            artisan_api::TextContent::Inline(value) => crate::AgentReply::Inline(value),
            artisan_api::TextContent::Stored(ref source) => {
                let value = crate::content::resolve(self.conn, &text)?;
                if value.len() <= artisan_api::INLINE_TEXT_BYTES {
                    crate::AgentReply::Inline(value)
                } else {
                    crate::AgentReply::Stored {
                        source: source.clone(),
                        text: value,
                    }
                }
            }
        }))
    }

    pub(crate) fn watched_agent(
        &mut self,
        task: &ItemId,
        child: &ThreadId,
    ) -> Result<(Option<Item>, Option<Thread>, bool)> {
        let step = "state/watched_agent.sql";
        let query = statement(
            self.conn,
            &mut self.watched,
            step,
            concat!(
                include_str!("sql/items/waiting.sql"),
                include_str!("sql/state/watched_agent.sql")
            ),
        )?;
        let (item, thread, waiting) = query
            .query_row([task.as_str(), child.as_str()], |row| {
                let item = if matches!(row.get_ref(1)?, rusqlite::types::ValueRef::Null) {
                    None
                } else {
                    Some(item_row(row)?)
                };
                Ok((
                    item,
                    row.get::<_, Option<JsonBody<Thread>>>(4)?,
                    row.get(5)?,
                ))
            })
            .at(step)?;
        Ok((item, thread.map(JsonBody::decode).transpose()?, waiting))
    }

    pub(crate) fn has_runnable_input(&mut self, thread: &ThreadId) -> Result<bool> {
        let step = "pending/thread_has_input.sql";
        let query = statement(
            self.conn,
            &mut self.runnable,
            step,
            concat!(
                include_str!("sql/pending/by_position.sql"),
                include_str!("sql/pending/ready_inputs.sql"),
                include_str!("sql/pending/runnable_inputs.sql"),
                include_str!("sql/pending/thread_has_input.sql")
            ),
        )?;
        query
            .query_row([thread.as_str()], |row| row.get(0))
            .at(step)
    }

    pub(crate) fn activity(
        &mut self,
        child: &ThreadId,
        continuing: impl FnOnce() -> Result<bool>,
    ) -> Result<crate::ChildActivity> {
        use crate::ChildActivity;
        use artisan_api::{RunOutcome, RunState};
        if self.has_runnable_input(child)? {
            return Ok(ChildActivity::RunnableInput);
        }
        let Some(run) = self.latest_run(child)? else {
            return Ok(ChildActivity::Cancelled);
        };
        let RunState::Finished { outcome, error, .. } = run.state else {
            return Ok(ChildActivity::Working);
        };
        if matches!(outcome, RunOutcome::Failed | RunOutcome::Interrupted) && continuing()? {
            return Ok(ChildActivity::Working);
        }
        Ok(match outcome {
            RunOutcome::Done => ChildActivity::Done { seq: run.seq },
            RunOutcome::Cancelled => ChildActivity::Cancelled,
            RunOutcome::Failed | RunOutcome::Refused | RunOutcome::Interrupted => {
                ChildActivity::Failed {
                    seq: run.seq,
                    error,
                }
            }
        })
    }

    pub(crate) fn snapshot(
        &mut self,
        child: &ThreadId,
        waiting: bool,
    ) -> Result<crate::threads::ChildStateSnapshot, ContentError> {
        use crate::ChildActivity;
        let activity = if waiting {
            ChildActivity::WaitingForUser
        } else {
            let conn = self.conn;
            self.activity(child, || Ok(continue_request(conn, child)?.is_some()))?
        };
        self.with_reply(child, activity)
    }

    pub(crate) fn with_reply(
        &mut self,
        child: &ThreadId,
        activity: crate::ChildActivity,
    ) -> Result<crate::threads::ChildStateSnapshot, ContentError> {
        use crate::ChildActivity;
        let reply = match activity {
            ChildActivity::WaitingForUser
            | ChildActivity::RunnableInput
            | ChildActivity::Working => None,
            ChildActivity::Done { .. }
            | ChildActivity::Cancelled
            | ChildActivity::Failed { .. } => self.last_reply(child)?,
        };
        Ok(crate::threads::ChildStateSnapshot {
            activity,
            last_reply: reply,
        })
    }
}

pub(crate) fn resolve_agent_task(
    conn: &Connection,
    item: &Item,
) -> Result<Option<String>, ContentError> {
    let artisan_api::ItemKind::Agent {
        label, description, ..
    } = &item.kind
    else {
        return Ok(None);
    };
    match label {
        Some(label) => Ok(Some(label.clone())),
        None => Ok(Some(crate::content::resolve(conn, description)?)),
    }
}

pub(crate) fn resolve_remote_result(
    conn: &Connection,
    item: &Item,
) -> Result<Option<String>, ContentError> {
    let artisan_api::ItemKind::Agent { result, .. } = &item.kind else {
        return Ok(None);
    };
    match result {
        Some(result) => Ok(Some(crate::content::resolve(conn, result)?)),
        None => Ok(None),
    }
}

pub(crate) fn typed_setting<T: DeserializeOwned>(
    conn: &Connection,
    key: &str,
) -> Result<Option<T>> {
    Ok(stored_setting(conn, key)?.map(|(value, _)| value))
}

pub(crate) fn stored_setting<T: DeserializeOwned>(
    conn: &Connection,
    key: &str,
) -> Result<Option<(T, usize)>> {
    let step = "settings/value.sql";
    conn.prepare_cached(include_str!("sql/settings/value.sql"))
        .at(step)?
        .query_row([key], |row| {
            let raw = row.get_ref(0)?.as_str()?;
            Ok((JsonBody(serde_json::from_str(raw)), raw.len()))
        })
        .optional()
        .at(step)?
        .map(|(body, bytes)| Ok((body.decode()?, bytes)))
        .transpose()
}

pub(crate) fn setting_pair<A: DeserializeOwned, B: DeserializeOwned>(
    conn: &Connection,
    keys: [&str; 2],
) -> Result<(Option<A>, Option<B>), crate::ReadSettingsError> {
    const STEP: &str = "settings/pair.sql";

    fn value<T: DeserializeOwned>(
        row: &rusqlite::Row<'_>,
        index: usize,
        key: &str,
    ) -> Result<Option<T>, crate::ReadSettingsError> {
        row.get::<_, Option<JsonBody<T>>>(index)
            .at(STEP)?
            .map(|body| {
                body.0.map_err(|source| crate::ReadSettingsError::Decode {
                    key: key.to_owned(),
                    source,
                })
            })
            .transpose()
    }

    let mut statement = conn
        .prepare_cached(include_str!("sql/settings/pair.sql"))
        .at(STEP)?;
    let mut rows = statement.query(keys).at(STEP)?;
    let row = rows
        .next()
        .at(STEP)?
        .expect("invariant: scalar setting lookups always return a row");
    Ok((value(row, 0, keys[0])?, value(row, 1, keys[1])?))
}

pub(crate) fn setting_values<const N: usize>(
    conn: &Connection,
    keys: [&str; N],
) -> Result<[Option<serde_json::Value>; N]> {
    let mut values = [const { None }; N];
    let (step, sql) = match N {
        2 => ("settings/pair.sql", include_str!("sql/settings/pair.sql")),
        3 => (
            "settings/triple.sql",
            include_str!("sql/settings/triple.sql"),
        ),
        4 => ("settings/four.sql", include_str!("sql/settings/four.sql")),
        _ => {
            for (slot, key) in values.iter_mut().zip(keys) {
                *slot = setting(conn, key)?;
            }
            return Ok(values);
        }
    };
    let mut statement = conn.prepare_cached(sql).at(step)?;
    let mut rows = statement.query(rusqlite::params_from_iter(keys)).at(step)?;
    let row = rows
        .next()
        .at(step)?
        .expect("invariant: scalar setting lookups always return a row");
    for (index, value) in values.iter_mut().enumerate() {
        *value = row
            .get::<_, Option<JsonBody<serde_json::Value>>>(index)
            .at(step)?
            .map(JsonBody::decode)
            .transpose()?;
    }
    Ok(values)
}

pub(crate) fn setting(conn: &Connection, key: &str) -> Result<Option<serde_json::Value>> {
    typed_setting(conn, key)
}

pub(crate) fn subagent_limit(conn: &Connection) -> Result<artisan_api::SubagentLimit> {
    typed_setting(conn, artisan_api::SUBAGENT_LIMIT_KEY).map(Option::flatten)
}

pub(crate) fn reached_agent_limit(
    conn: &Connection,
    parent: &ThreadId,
) -> Result<artisan_api::SubagentLimit> {
    let step = "state/active_agents.sql";
    let capacity = conn
        .prepare_cached(include_str!("sql/state/active_agents.sql"))
        .at(step)?
        .query_row([artisan_api::SUBAGENT_LIMIT_KEY, parent.as_str()], |row| {
            Ok((
                row.get::<_, JsonBody<artisan_api::SubagentLimit>>(0)?,
                row.get::<_, u32>(1)?,
            ))
        })
        .optional()
        .at(step)?;
    match capacity {
        Some((limit, active)) => Ok(limit.decode()?.filter(|limit| active >= limit.get())),
        None => Ok(None),
    }
}

pub(crate) fn prompt_snapshot(conn: &Connection) -> Result<crate::PromptSnapshot> {
    let step = "settings/prompt.sql";
    let (body, version): (Option<JsonBody<serde_json::Value>>, i64) = conn
        .prepare_cached(include_str!("sql/settings/prompt.sql"))
        .at(step)?
        .query_row([], |row| Ok((row.get(0)?, row.get(1)?)))
        .at(step)?;
    decode_prompt(body, version)
}

pub(crate) fn prompt_with_switches(
    conn: &Connection,
    keys: [&str; 2],
) -> Result<(crate::PromptSnapshot, [artisan_api::Switch; 2])> {
    type Stored = Option<JsonBody<serde_json::Value>>;
    let step = "settings/prompt_with_switches.sql";
    let (body, version, first, second) = conn
        .prepare_cached(include_str!("sql/settings/prompt_with_switches.sql"))
        .at(step)?
        .query_row(keys, |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get::<_, Stored>(2)?,
                row.get::<_, Stored>(3)?,
            ))
        })
        .at(step)?;
    let switch = |key: &str, stored: Stored| -> Result<artisan_api::Switch> {
        let value = stored.map(JsonBody::decode).transpose()?;
        Ok(artisan_api::switch_decl(key).switch(value.as_ref()))
    };
    let switches = [switch(keys[0], first)?, switch(keys[1], second)?];
    Ok((decode_prompt(body, version)?, switches))
}

fn decode_prompt(
    body: Option<JsonBody<serde_json::Value>>,
    version: i64,
) -> Result<crate::PromptSnapshot> {
    let text = match body.map(JsonBody::decode).transpose()? {
        Some(serde_json::Value::String(text)) => Some(text),
        Some(_) | None => None,
    };
    Ok(crate::PromptSnapshot {
        text,
        version: u64::try_from(version).unwrap_or(0),
    })
}

pub(crate) fn prompt_version(conn: &Connection) -> Result<u64> {
    let version: i64 = scalar(
        conn,
        "settings/prompt_version.sql",
        include_str!("sql/settings/prompt_version.sql"),
        [],
    )?;
    Ok(u64::try_from(version).unwrap_or(0))
}

pub(crate) fn draft(conn: &Connection, scope: &str) -> Result<artisan_api::DraftSnapshot> {
    let step = "settings/draft.sql";
    let row: Option<(u64, JsonBody<serde_json::Value>)> = conn
        .prepare_cached(include_str!("sql/settings/draft.sql"))
        .at(step)?
        .query_row([scope], |row| Ok((row.get(0)?, row.get(1)?)))
        .optional()
        .at(step)?;
    match row {
        Some((revision, body)) => Ok(artisan_api::DraftSnapshot {
            revision,
            body: body.decode()?,
        }),
        None => Ok(artisan_api::DraftSnapshot::default()),
    }
}

pub(crate) fn items_page(
    conn: &Connection,
    thread_id: &ThreadId,
    query: &ItemsQuery,
) -> Result<ItemsPage> {
    let snapshot =
        rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Deferred)
            .at("begin a read snapshot")?;
    let limit = page_limit(query);
    let (after, before) = page_bounds(query);
    let (step, sql) = match direction(query) {
        Direction::Later => (
            "items/page/all_forward.sql",
            include_str!("sql/items/page/all_forward.sql"),
        ),
        Direction::Earlier => (
            "items/page/all_backward.sql",
            include_str!("sql/items/page/all_backward.sql"),
        ),
    };
    let mut statement = conn.prepare_cached(sql).at(step)?;
    let mut rows = statement
        .query(params![thread_id.as_str(), after, before, limit + 1])
        .at(step)?;
    let read = read_budgeted(step, &mut rows, &mut Budget::new(limit))?;
    drop(rows);
    drop(statement);
    let page = TranscriptItems::ordered(direction(query), read).with_runs(conn)?;
    snapshot.commit().at("finish an items read snapshot")?;
    Ok(page)
}

#[derive(Debug)]
pub struct TranscriptItems {
    pub items: Vec<Item>,
    pub more: bool,
}

impl TranscriptItems {
    fn ordered(direction: Direction, (mut items, more): (Vec<Item>, bool)) -> Self {
        if direction == Direction::Earlier {
            items.reverse();
        }
        Self { items, more }
    }

    pub(crate) fn with_runs(self, conn: &Connection) -> Result<ItemsPage> {
        Ok(ItemsPage {
            runs: page_runs(conn, &self.items)?,
            items: self.items,
            more: self.more,
            work: Vec::new(),
        })
    }
}

fn transcript_header<'id>(
    conn: &Connection,
    id: &'id ThreadId,
) -> Result<Option<(Thread, Option<NumberedThread<'id>>)>> {
    let step = "state/thread_transcript.sql";
    let header = conn
        .prepare_cached(include_str!("sql/state/thread_transcript.sql"))
        .at(step)?
        .query_row([id.as_str()], |row| {
            Ok((
                row.get::<_, JsonBody<Thread>>(0)?,
                row.get::<_, Option<i64>>(1)?,
            ))
        })
        .optional()
        .at(step)?;
    let Some((body, number)) = header else {
        return Ok(None);
    };
    let thread = body.decode()?;
    let numbered = number.map(|number| NumberedThread::new(id, number));
    Ok(Some((thread, numbered)))
}

pub(crate) fn thread_with_goal(
    conn: &Connection,
    id: &ThreadId,
) -> Result<Option<(Thread, Option<artisan_api::ThreadGoal>)>, ContentError> {
    let snapshot = conn
        .unchecked_transaction()
        .at("begin the thread goal snapshot")?;
    let context = match transcript_header(&snapshot, id)? {
        Some((thread, numbered)) => Some((thread, current_goal(&snapshot, numbered)?)),
        None => None,
    };
    snapshot.commit().at("finish the thread goal snapshot")?;
    Ok(context)
}

pub(crate) fn thread_transcript(
    conn: &Connection,
    id: &ThreadId,
    query: &ItemsQuery,
) -> Result<Option<(Thread, TranscriptItems)>> {
    let Some((thread, numbered)) = transcript_header(conn, id)? else {
        return Ok(None);
    };
    let page = numbered_items(conn, numbered, query, None)?;
    Ok(Some((thread, page)))
}

pub(crate) fn scoped_items_page(
    conn: &Connection,
    thread_id: &ThreadId,
    query: &ItemsQuery,
    agent: Option<&ItemId>,
) -> Result<TranscriptItems> {
    numbered_items(
        conn,
        crate::entries::numbered(conn, thread_id)?,
        query,
        agent,
    )
}

fn numbered_items(
    conn: &Connection,
    thread: Option<NumberedThread<'_>>,
    query: &ItemsQuery,
    agent: Option<&ItemId>,
) -> Result<TranscriptItems> {
    let direction = direction(query);
    let mut budget = Budget::new(page_limit(query));
    let read = match thread {
        None => (Vec::new(), false),
        Some(thread) => {
            if let Some(agent) = agent {
                let mut sources = AgentSources::new(conn, direction)?;
                let mut entries =
                    sources.open(direction, thread, agent, page_bounds(query), cursor::entry)?;
                full_items(conn, thread, &mut entries, &mut budget)?
            } else {
                let mut sources = TopLevelSources::new(conn, direction)?;
                let mut entries = sources.open(direction, thread, page_bounds(query))?;
                full_items(conn, thread, &mut entries, &mut budget)?
            }
        }
    };
    Ok(TranscriptItems::ordered(direction, read))
}

fn full_items<const SOURCES: usize>(
    conn: &Connection,
    thread: NumberedThread<'_>,
    entries: &mut Merged<'_, Entry, SOURCES>,
    budget: &mut Budget,
) -> Result<(Vec<Item>, bool)> {
    let mut items = Vec::new();
    while let Some(entry) = entries.next()? {
        if budget.items == 0 {
            return Ok((items, true));
        }
        let (item, bytes) = entry.full(conn, thread)?;
        if !budget.admit(bytes) {
            return Ok((items, true));
        }
        items.push(item);
    }
    Ok((items, false))
}

fn page_limit(query: &ItemsQuery) -> usize {
    query
        .limit
        .map_or(DEFAULT_PAGE, |limit| {
            usize::try_from(limit).unwrap_or(MAX_PAGE)
        })
        .clamp(1, MAX_PAGE)
}

fn page_bounds(query: &ItemsQuery) -> (i64, i64) {
    let after = query
        .after
        .map_or(0, |after| i64::try_from(after).unwrap_or(i64::MAX));
    let before = query
        .before
        .map_or(i64::MAX, |before| i64::try_from(before).unwrap_or(i64::MAX));
    (after, before)
}

const PAGE_BYTES: usize = 8 * 1024 * 1024;

struct Budget {
    items: usize,
    bytes: usize,
    admitted: usize,
}

impl Budget {
    const fn new(items: usize) -> Self {
        Self {
            items,
            bytes: PAGE_BYTES,
            admitted: 0,
        }
    }

    fn admit(&mut self, bytes: usize) -> bool {
        let fits = self.items > 0 && bytes <= self.bytes;
        if !(fits || self.admitted == 0) {
            return false;
        }
        self.items = self.items.saturating_sub(1);
        self.bytes = self.bytes.saturating_sub(bytes);
        self.admitted += 1;
        true
    }
}

fn read_budgeted(
    step: &'static str,
    rows: &mut rusqlite::Rows<'_>,
    budget: &mut Budget,
) -> Result<(Vec<Item>, bool)> {
    let mut items: Vec<Item> = Vec::new();
    while let Some(row) = rows.next().at(step)? {
        let body = row
            .get_ref(0)
            .at(step)?
            .as_str()
            .map_err(rusqlite::Error::from)
            .at(step)?;
        if !budget.admit(body.len()) {
            return Ok((items, true));
        }
        items.push(item_row(row).at(step)?);
    }
    Ok((items, false))
}

fn page_runs(conn: &Connection, items: &[Item]) -> Result<Vec<Run>> {
    let ids: std::collections::BTreeSet<_> = items
        .iter()
        .filter_map(|item| item.run_id.as_ref())
        .collect();
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    many(
        conn,
        "runs/by_ids.sql",
        include_str!("sql/runs/by_ids.sql"),
        [to_body(&ids)?],
    )
}

mod context;
mod rows;
mod transcript;
pub use context::ItemContext;
pub(crate) use context::item_context;
pub use rows::AgentPage;
pub(crate) use rows::{RowsOf, agent_page, rows_page};
pub(crate) use transcript::transcript_page;

const fn direction(query: &ItemsQuery) -> Direction {
    if query.after.is_some() {
        Direction::Later
    } else {
        Direction::Earlier
    }
}

pub(crate) fn work_page(
    conn: &Connection,
    thread_id: &ThreadId,
    query: &ItemsQuery,
) -> Result<ItemsPage> {
    let snapshot =
        rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Deferred)
            .at("begin a read snapshot")?;
    let Some(thread) = crate::entries::numbered(conn, thread_id)? else {
        return Ok(ItemsPage {
            items: Vec::new(),
            runs: Vec::new(),
            more: false,
            work: Vec::new(),
        });
    };
    let read = transcript::work_bodies(
        conn,
        thread,
        Direction::Earlier,
        page_bounds(query),
        &mut Budget::new(page_limit(query)),
    )?;
    let page = TranscriptItems::ordered(Direction::Earlier, read).with_runs(conn)?;
    snapshot.commit().at("finish a work read snapshot")?;
    Ok(page)
}

fn exceeds_change_limit(conn: &Connection, since: Seq, limit: usize) -> Result<bool> {
    let step = "state/exceeds_change_limit.sql";
    conn.prepare_cached(include_str!("sql/state/exceeds_change_limit.sql"))
        .at(step)?
        .query_row(params![since, limit], |row| row.get(0))
        .at(step)
}

pub(crate) fn changes_since(
    conn: &Connection,
    since: Seq,
    limit: usize,
    summary: bool,
    observed: Option<&ThreadId>,
) -> Result<Option<Vec<Envelope>>> {
    let snapshot =
        rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Deferred)
            .at("begin a read snapshot")?;
    let changes = match max_seq(&snapshot)?.checked_sub(since) {
        None => None,
        Some(0) => Some(Vec::new()),
        Some(gap) if gap > limit as Seq && exceeds_change_limit(&snapshot, since, limit)? => None,
        Some(_) => read_changes(&snapshot, since, limit, summary, observed)?,
    };
    snapshot.commit().at("finish a changes read snapshot")?;
    Ok(changes)
}

fn read_changes(
    conn: &Connection,
    since: Seq,
    limit: usize,
    summary: bool,
    observed: Option<&ThreadId>,
) -> Result<Option<Vec<Envelope>>> {
    let mut statement = conn
        .prepare_cached(include_str!("sql/state/changes_since.sql"))
        .at("state/changes_since.sql")?;
    let step = "state/changes_since.sql";
    let mut rows = statement
        .query(params![
            since,
            limit.saturating_add(1),
            summary,
            observed.map(ThreadId::as_str),
            MAX_REPLAY_BYTES
        ])
        .at(step)?;
    let mut envelopes = Vec::new();
    let mut edits = ReplayEdits::default();
    let mut bytes = 0usize;
    while let Some(row) = rows.next().at(step)? {
        let seq = row.get::<_, Seq>(0).at(step)?;
        let text = |column: usize| -> rusqlite::Result<&str> { Ok(row.get_ref(column)?.as_str()?) };
        let optional = |column: usize| -> rusqlite::Result<Option<&str>> {
            Ok(row.get_ref(column)?.as_str_or_null()?)
        };
        let table = text(1).at(step)?;
        let Some(body) = optional(2).at(step)? else {
            return Ok(None);
        };
        let id = text(3).at(step)?;
        let thread = optional(4).at(step)?;
        let position = row.get::<_, Option<Seq>>(5).at(step)?;
        bytes = bytes.saturating_add(body.len());
        if envelopes.len() == limit || bytes > MAX_REPLAY_BYTES {
            return Ok(None);
        }
        let of_item = || match (thread, position) {
            (Some(thread), Some(position)) => (ThreadId::from(thread), position),
            (None, _) | (_, None) => {
                unreachable!(
                    "invariant: the {table} change at seq {seq} carries its thread and position"
                )
            }
        };
        let item = || -> Result<Item> {
            let (thread_id, position) = of_item();
            Ok(Item {
                id: ItemId::from(id),
                thread_id,
                position,
                ..from_body(body)?
            })
        };
        let event = match table {
            "project" => Event::Project {
                project: from_body(body)?,
            },
            "thread" => Event::Thread {
                thread: from_body(body)?,
            },
            "thread_removed" => Event::ThreadRemoved {
                thread_id: from_body(body)?,
            },
            "item" => {
                envelopes.push(edits.item_change(conn, item()?)?);
                continue;
            }
            "item_state" => Event::ItemState {
                id: ItemId::from(id),
                thread_id: of_item().0,
                status: from_body(body)?,
                holds_the_turn: Some(false),
            },
            "running_item_state" => {
                let item = item()?;
                Event::ItemState {
                    holds_the_turn: Some(item.holds_the_turn()),
                    id: item.id,
                    thread_id: item.thread_id,
                    status: item.status,
                }
            }
            "run" => Event::Run {
                run: from_body(body)?,
            },
            "setting" => Event::Setting {
                key: id.to_owned(),
                value: from_body(body)?,
            },
            other => {
                unreachable!("invariant: changes_since.sql names no {other} change (seq {seq})")
            }
        };
        envelopes.push(Envelope {
            seq: Some(seq),
            live_revision: 0,
            edits: None,
            event,
        });
    }
    Ok(Some(envelopes))
}

#[derive(Default)]
pub(crate) struct ReplayEdits(HashMap<ThreadId, ThreadEdits>);

impl ReplayEdits {
    pub(crate) fn item_change(&mut self, conn: &Connection, item: Item) -> Result<Envelope> {
        let edits = if let Some(edits) = self.0.get(&item.thread_id) {
            edits.clone()
        } else {
            let edits = thread_edits(conn, &item.thread_id)?;
            self.0.insert(item.thread_id.clone(), edits.clone());
            edits
        };
        Ok(item_envelope(item, edits))
    }
}

pub(crate) fn item_change(
    conn: &Connection,
    item: Item,
    previous: Option<&Envelope>,
) -> Result<Envelope> {
    let edits = if let Some(Envelope {
        event: Event::Item { item: prior },
        edits: Some(edits),
        ..
    }) = previous
        && prior.thread_id == item.thread_id
    {
        edits.clone()
    } else {
        thread_edits(conn, &item.thread_id)?
    };
    Ok(item_envelope(item, edits))
}

fn item_envelope(item: Item, edits: ThreadEdits) -> Envelope {
    Envelope {
        seq: Some(item.seq),
        live_revision: 0,
        edits: Some(edits),
        event: Event::Item { item },
    }
}

fn thread_edits(conn: &Connection, thread: &ThreadId) -> Result<ThreadEdits> {
    let totals = conn
        .prepare_cached(include_str!("sql/inspector/edit_totals.sql"))
        .at("inspector/edit_totals.sql")?
        .query_row([thread.as_str()], |row| {
            Ok(EditTotals {
                added: row.get(0)?,
                removed: row.get(1)?,
            })
        })
        .optional()
        .at("inspector/edit_totals.sql")?;
    Ok(totals.map_or(ThreadEdits::Unedited, ThreadEdits::Edited))
}

pub(crate) fn inspector(
    conn: &Connection,
    thread: &ThreadId,
    known_outline: Option<Seq>,
) -> Result<artisan_api::InspectorSummary, ContentError> {
    use artisan_api::{
        InspectorSummary, InspectorTerminal, InspectorWorkflow, ThreadQuestionnaire,
    };

    #[derive(serde::Deserialize)]
    enum Control {
        Terminal(InspectorTerminal),
        Workflow(InspectorWorkflow),
        Question(ThreadQuestionnaire),
    }

    let snapshot =
        rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Deferred)
            .at("begin a read snapshot")?;
    let step = "inspector/metadata.sql";
    let (revision, outline_revision, number, edits) = conn
        .prepare_cached(include_str!("sql/inspector/metadata.sql"))
        .at(step)?
        .query_row([thread.as_str()], |row| {
            let edits = match row.get(3)? {
                Some(added) => Some(EditTotals {
                    added,
                    removed: row.get(4)?,
                }),
                None => None,
            };
            Ok((
                row.get(0)?,
                row.get::<_, Seq>(1)?,
                row.get::<_, Option<i64>>(2)?,
                edits,
            ))
        })
        .at(step)?;
    let mut terminals = Vec::new();
    let mut workflows = Vec::new();
    let mut questions = Vec::new();
    {
        let step = "inspector/controls.sql";
        let mut statement = conn
            .prepare_cached(include_str!("sql/inspector/controls.sql"))
            .at(step)?;
        let rows = statement
            .query_map([thread.as_str()], |row| row.get::<_, JsonBody<Control>>(0))
            .at(step)?;
        for row in rows {
            match row.at(step)?.decode()? {
                Control::Terminal(terminal) => terminals.push(terminal),
                Control::Workflow(workflow) => workflows.push(workflow),
                Control::Question(question) => questions.push(question),
            }
        }
    }
    questions.reverse();
    let agents = live_agents(conn, thread)?;
    let plan = current_plan(conn, thread)?;
    let goal = current_goal(conn, number.map(|n| NumberedThread::new(thread, n)))?;
    let outline = if known_outline == Some(outline_revision) {
        Vec::new()
    } else {
        outline(conn, thread)?
    };
    snapshot.commit().at("commit inspector snapshot")?;
    Ok(InspectorSummary {
        goal,
        questions,
        revision,
        terminals,
        agents,
        workflows,
        plan,
        edits,
        outline,
        outline_revision,
    })
}

fn live_agents(conn: &Connection, thread: &ThreadId) -> Result<Vec<artisan_api::InspectorAgent>> {
    let mut agents: Vec<artisan_api::InspectorAgent> = many(
        conn,
        "inspector/agents.sql",
        include_str!("sql/inspector/agents.sql"),
        [thread.as_str()],
    )?;
    for agent in &mut agents {
        if agent.label.is_empty() {
            agent.label = artisan_api::fallback_agent_name(agent.id.as_str()).into();
        }
        if let Some(config) = &mut agent.config
            && let Some(model) = &agent.model
            && config.model.as_ref() != Some(model)
            && agent.thread.is_none()
        {
            config.model = Some(model.clone());
        }
    }
    Ok(agents)
}

fn goal_state(state: &str) -> Option<artisan_api::ThreadGoalState> {
    match state {
        "active" => Some(artisan_api::ThreadGoalState::Active),
        "paused" => Some(artisan_api::ThreadGoalState::Paused),
        "blocked" => Some(artisan_api::ThreadGoalState::Blocked),
        "usageLimited" => Some(artisan_api::ThreadGoalState::UsageLimited),
        "budgetLimited" => Some(artisan_api::ThreadGoalState::BudgetLimited),
        _ => None,
    }
}

fn text_prefix<'a>(
    conn: &Connection,
    text: &'a artisan_api::TextContent,
) -> Result<Cow<'a, str>, ContentError> {
    match text {
        artisan_api::TextContent::Inline(text) => Ok(Cow::Borrowed(text)),
        artisan_api::TextContent::Stored(source) => crate::content::range(
            conn,
            &source.id,
            &artisan_api::ContentQuery {
                offset: 0,
                limit: Some(1024),
            },
        )?
        .map(|range| Cow::Owned(range.text))
        .ok_or_else(|| ContentError::Missing {
            content: source.id.clone(),
        }),
    }
}

fn current_goal(
    conn: &Connection,
    thread: Option<NumberedThread<'_>>,
) -> Result<Option<artisan_api::ThreadGoal>, ContentError> {
    let Some(thread) = thread else {
        return Ok(None);
    };
    let keys = thread.everything();
    let Some((state, objective)) = conn
        .prepare_cached(include_str!("sql/inspector/goal.sql"))
        .at("inspector/goal.sql")?
        .query_row(
            params![
                thread.id.as_str(),
                keys.after,
                keys.before,
                POSITION_MASK,
                VERSION
            ],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        )
        .optional()
        .at("inspector/goal.sql")?
    else {
        return Ok(None);
    };
    let Some(state) = goal_state(&state) else {
        return Ok(None);
    };
    let objective = from_body::<artisan_api::TextContent>(&objective)?;
    let prefix = text_prefix(conn, &objective)?;
    let mut summary: String = prefix.chars().take(160).collect();
    if objective.byte_len() > summary.len() as u64 {
        summary.push('…');
    }
    Ok(Some(artisan_api::ThreadGoal {
        objective,
        summary,
        state,
    }))
}

fn current_plan(
    conn: &Connection,
    thread: &ThreadId,
) -> Result<artisan_api::Collection<artisan_api::PlanStep>, ContentError> {
    let step = "inspector/current_plan.sql";
    let Some((steps, asked_since)) = conn
        .prepare_cached(include_str!("sql/inspector/current_plan.sql"))
        .at(step)?
        .query_row([thread.as_str()], |row| {
            Ok((row.get::<_, JsonBody<_>>(0)?, row.get::<_, bool>(1)?))
        })
        .optional()
        .at(step)?
    else {
        return Ok(artisan_api::Collection::default());
    };
    let plan: artisan_api::Collection<artisan_api::PlanStep> = steps.decode()?;
    if !asked_since {
        return Ok(plan);
    }
    let mut done = true;
    crate::collection::visit_until(conn, &plan, |step| {
        done &= matches!(
            step.status,
            artisan_api::StepStatus::Done | artisan_api::StepStatus::Cancelled
        );
        Ok(std::ops::ControlFlow::Continue(()))
    })?;
    Ok(if done {
        artisan_api::Collection::default()
    } else {
        plan
    })
}

fn outline(
    conn: &Connection,
    thread: &ThreadId,
) -> Result<Vec<artisan_api::OutlineEntry>, ContentError> {
    let step = "inspector/outline.sql";
    let mut statement = conn
        .prepare_cached(include_str!("sql/inspector/outline.sql"))
        .at(step)?;
    let rows = statement
        .query_map([thread.as_str()], |row| {
            Ok((
                ItemId(row.get(0)?),
                row.get(1)?,
                row.get(2)?,
                row.get::<_, JsonBody<_>>(3)?,
            ))
        })
        .at(step)?;
    let mut entries = Vec::new();
    for row in rows {
        let (id, position, label, images) = row.at(step)?;
        entries.push(artisan_api::OutlineEntry {
            id,
            position,
            label,
            images: images.decode()?,
        });
    }
    Ok(entries)
}

pub(crate) fn outline_entry(
    conn: &Connection,
    item: &Item,
) -> Result<Option<String>, ContentError> {
    match &item.kind {
        artisan_api::ItemKind::UserMessage {
            text,
            steer,
            from_agent: None,
            ..
        } if item.parent_id.is_none() && !(*steer && item.run_id.is_some()) => {
            Ok(Some(outline_label(&text_prefix(conn, text)?)))
        }
        artisan_api::ItemKind::UserMessage { .. }
        | artisan_api::ItemKind::AssistantMessage { .. }
        | artisan_api::ItemKind::Tool { .. }
        | artisan_api::ItemKind::Agent { .. }
        | artisan_api::ItemKind::Question { .. }
        | artisan_api::ItemKind::Plan { .. }
        | artisan_api::ItemKind::Image { .. }
        | artisan_api::ItemKind::Compaction { .. }
        | artisan_api::ItemKind::Notice { .. }
        | artisan_api::ItemKind::Error { .. } => Ok(None),
    }
}

fn outline_label(text: &str) -> String {
    let prefix: String = text.chars().take(1024).collect();
    let line = prefix
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("Image");
    let mut label: String = line.chars().take(160).collect();
    if line.chars().nth(160).is_some() {
        label.push('…');
    }
    label
}

#[derive(Debug, thiserror::Error)]
pub enum ThreadsPageFailure {
    #[error("the search is {bytes} bytes; the limit is 256")]
    SearchTooLong { bytes: usize },
    #[error(transparent)]
    Storage(#[from] StorageError),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RunInclusion {
    All,
    ActiveOnly,
}

pub(crate) fn threads_page(
    conn: &Connection,
    query: &artisan_api::ThreadsQuery,
    runs: RunInclusion,
) -> Result<artisan_api::ThreadsPage, ThreadsPageFailure> {
    let limit = query.limit.unwrap_or(100).clamp(1, 200) as usize;
    let (newer, cursor, id) = match &query.window {
        artisan_api::ThreadWindow::Latest => (false, i64::MAX as u64, ""),
        artisan_api::ThreadWindow::Before(cursor) => (
            false,
            cursor.activity_seq.min(i64::MAX as u64),
            cursor.id.as_str(),
        ),
        artisan_api::ThreadWindow::After(cursor) => (
            true,
            cursor.activity_seq.min(i64::MAX as u64),
            cursor.id.as_str(),
        ),
    };
    let search = query.query.as_deref().unwrap_or("").trim();
    if search.len() > MAX_SEARCH_BYTES {
        return Err(ThreadsPageFailure::SearchTooLong {
            bytes: search.len(),
        });
    }
    let indexed = search.chars().count() >= 3;
    let (step, sql) = match (newer, indexed) {
        (true, true) => (
            "state/threads/newer_indexed.sql",
            include_str!("sql/state/threads/newer_indexed.sql"),
        ),
        (true, false) => (
            "state/threads/newer_like.sql",
            include_str!("sql/state/threads/newer_like.sql"),
        ),
        (false, true) => (
            "state/threads/older_indexed.sql",
            include_str!("sql/state/threads/older_indexed.sql"),
        ),
        (false, false) => (
            "state/threads/older_like.sql",
            include_str!("sql/state/threads/older_like.sql"),
        ),
    };
    let search = if indexed {
        format!("\"{}\"", search.replace('\"', "\"\""))
    } else {
        search
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_")
    };
    let mut threads: Vec<Thread> = many(
        conn,
        step,
        sql,
        params![query.archived, cursor, id, search, limit + 1],
    )?;
    if threads.is_empty() {
        return Ok(artisan_api::ThreadsPage {
            threads,
            runs: Vec::new(),
            next: None,
            newer: false,
        });
    }
    let more = threads.len() > limit;
    threads.truncate(limit);
    if newer {
        threads.reverse();
    }
    let next = if more && !newer {
        threads.last().map(|thread| artisan_api::ThreadCursor {
            activity_seq: thread.activity_seq,
            id: thread.id.clone(),
        })
    } else {
        None
    };
    let mut ids: Vec<_> = threads.iter().map(|thread| &thread.id).collect();
    ids.sort_unstable();
    let runs = many(
        conn,
        "state/latest_runs.sql",
        include_str!("sql/state/latest_runs.sql"),
        params![to_body(&ids)?, runs == RunInclusion::All],
    )?;
    Ok(artisan_api::ThreadsPage {
        threads,
        runs,
        next,
        newer: newer && more,
    })
}

#[cfg(test)]
#[path = "../tests/read/stream_seed.rs"]
mod stream_seed_tests;

#[cfg(test)]
#[path = "../tests/read/waiting_query.rs"]
mod waiting_query_tests;

#[cfg(test)]
#[path = "../tests/read/cancelled_query.rs"]
mod cancelled_query_tests;

#[cfg(test)]
#[path = "../tests/read/outline.rs"]
mod outline_tests;

#[cfg(test)]
#[path = "../tests/read/partial_index_plans.rs"]
mod partial_index_plans_tests;
