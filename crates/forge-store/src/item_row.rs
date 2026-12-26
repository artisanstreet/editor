use crate::entries::{Lane, NumberedThread};
use crate::error::{AtStep as _, StorageError};
use crate::read::{tag, to_body};
use crate::work_spans::Place;
use artisan_api::{EditTotals, Item, ItemId, ItemKind, RunId};
use rusqlite::{Connection, params};

type Result<T, E = StorageError> = std::result::Result<T, E>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Placement {
    run_id: Option<String>,
    parent_id: Option<String>,
    work: bool,
    kind_type: Option<String>,
    outline: Option<String>,
    edits: Option<EditTotals>,
}

pub(crate) const fn kind_type(kind: &ItemKind) -> &'static str {
    match kind {
        ItemKind::UserMessage { .. } => "user_message",
        ItemKind::AssistantMessage { .. } => "assistant_message",
        ItemKind::Tool { .. } => "tool",
        ItemKind::Agent { .. } => "agent",
        ItemKind::Question { .. } => "question",
        ItemKind::Plan { .. } => "plan",
        ItemKind::Image { .. } => "image",
        ItemKind::Compaction { .. } => "compaction",
        ItemKind::Notice { .. } => "notice",
        ItemKind::Error { .. } => "error",
    }
}

impl Placement {
    pub(crate) fn of(item: &Item, outline: Option<String>, edits: Option<EditTotals>) -> Self {
        Self {
            run_id: item.run_id.as_ref().map(|run| run.as_str().to_owned()),
            parent_id: item
                .parent_id
                .as_ref()
                .map(|parent| parent.as_str().to_owned()),
            work: item.folds_into_work(),
            kind_type: Some(kind_type(&item.kind).to_owned()),
            outline,
            edits,
        }
    }

    pub(crate) fn place(&self) -> Place {
        if self.parent_id.is_some() {
            Place::Outside
        } else if self.work {
            Place::Member {
                run: self.run_id.as_deref().map(RunId::from),
                worked: matches!(self.kind_type.as_deref(), Some("tool" | "agent" | "plan")),
            }
        } else {
            Place::Breaker
        }
    }
}

impl Lane {
    pub(crate) const fn of(place: &Place) -> Self {
        match place {
            Place::Outside => Self::Child,
            Place::Breaker => Self::Visible,
            Place::Member { .. } => Self::Work,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct StoredRow {
    rowid: i64,
    status: String,
    pub(crate) placement: Placement,
}

impl StoredRow {
    pub(crate) fn read(conn: &Connection, item: &ItemId) -> Result<(Self, Option<i64>)> {
        conn.prepare_cached(include_str!("sql/items/placement.sql"))
            .at("items/placement.sql")?
            .query_row([item.as_str()], |row| {
                let stored = Self {
                    rowid: row.get(9)?,
                    status: row.get(0)?,
                    placement: Placement {
                        run_id: row.get(1)?,
                        parent_id: row.get(2)?,
                        work: row.get(3)?,
                        kind_type: row.get(4)?,
                        outline: row.get(5)?,
                        edits: row
                            .get::<_, Option<u64>>(6)?
                            .zip(row.get::<_, Option<u64>>(7)?)
                            .map(|(added, removed)| EditTotals { added, removed }),
                    },
                };
                Ok((stored, row.get(8)?))
            })
            .at("items/placement.sql")
    }
}

pub(crate) struct Stored {
    pub(crate) item: Item,
    pub(crate) row: StoredRow,
}

pub(crate) fn save(
    conn: &Connection,
    thread: NumberedThread<'_>,
    item: &Item,
    placement: &Placement,
    native_id: Option<&str>,
    previous: Option<&Stored>,
) -> Result<i64> {
    let rowid = match previous {
        None => insert(conn, item, placement, native_id)?,
        Some(previous) => {
            update(conn, item, placement, &previous.row)?;
            previous.row.rowid
        }
    };
    let place = placement.place();
    let before = previous.map(|previous| previous.row.placement.place());
    let replaced = previous.zip(before.as_ref()).map(|(previous, place)| {
        let stored = &previous.row.placement;
        crate::entries::Previous {
            item: &previous.item,
            lane: Lane::of(place),
            moved: stored.run_id != placement.run_id || stored.parent_id != placement.parent_id,
        }
    });
    crate::entries::save(conn, thread, item, Lane::of(&place), replaced.as_ref())?;
    crate::work_spans::moved(
        conn,
        thread,
        item.position,
        before.as_ref().unwrap_or(&Place::Outside),
        &place,
    )?;
    Ok(rowid)
}

fn insert(
    conn: &Connection,
    item: &Item,
    placement: &Placement,
    native_id: Option<&str>,
) -> Result<i64> {
    conn.prepare_cached(include_str!("sql/items/insert.sql"))
        .at("items/insert.sql")?
        .insert(params![
            item.id.as_str(),
            item.thread_id.as_str(),
            item.position,
            item.seq,
            placement.run_id,
            native_id,
            tag(&item.status),
            to_body(item)?,
            placement.edits.as_ref().map(|edits| edits.added),
            placement.edits.as_ref().map(|edits| edits.removed),
            placement.kind_type,
            placement.parent_id,
            placement.work,
            placement.outline,
        ])
        .at("items/insert.sql")
}

fn update(conn: &Connection, item: &Item, placement: &Placement, stored: &StoredRow) -> Result<()> {
    let body = to_body(item)?;
    if tag(&item.status) == stored.status {
        conn.prepare_cached(include_str!("sql/items/update.sql"))
            .at("items/update.sql")?
            .execute(params![item.id.as_str(), item.seq, body])
            .at("items/update.sql")?;
    } else {
        conn.prepare_cached(include_str!("sql/items/update_status.sql"))
            .at("items/update_status.sql")?
            .execute(params![item.id.as_str(), item.seq, body, tag(&item.status)])
            .at("items/update_status.sql")?;
    }
    if *placement == stored.placement {
        return Ok(());
    }
    conn.prepare_cached(include_str!("sql/items/set_placement.sql"))
        .at("items/set_placement.sql")?
        .execute(params![
            item.id.as_str(),
            placement.run_id,
            placement.parent_id,
            placement.work,
            placement.kind_type,
            placement.outline,
            placement.edits.as_ref().map(|edits| edits.added),
            placement.edits.as_ref().map(|edits| edits.removed),
        ])
        .at("items/set_placement.sql")?;
    Ok(())
}
