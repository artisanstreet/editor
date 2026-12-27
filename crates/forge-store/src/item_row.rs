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

    fn preserves_metadata(&self, stored: &StoredRow) -> bool {
        stored.paired_edits
            && self.edits == stored.placement.edits
            && self.outline == stored.placement.outline
            && self.kind_type == stored.placement.kind_type
            && self.parent_id == stored.placement.parent_id
    }

    pub(crate) fn preserves_edits(&self, previous: Option<&Stored>) -> bool {
        match previous {
            None => self.edits.is_none(),
            Some(old) => old.row.paired_edits && self.edits == old.row.placement.edits,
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
    paired_edits: bool,
}

impl StoredRow {
    pub(crate) fn read(conn: &Connection, item: &ItemId) -> Result<(Self, Option<i64>)> {
        conn.prepare_cached(include_str!("sql/items/placement.sql"))
            .at("items/placement.sql")?
            .query_row([item.as_str()], |row| Self::columns(row, 0))
            .at("items/placement.sql")
    }

    fn columns(row: &rusqlite::Row<'_>, at: usize) -> rusqlite::Result<(Self, Option<i64>)> {
        let added = row.get::<_, Option<u64>>(at + 6)?;
        let removed = row.get::<_, Option<u64>>(at + 7)?;
        let stored = Self {
            rowid: row.get(at + 9)?,
            status: row.get(at)?,
            placement: Placement {
                run_id: row.get(at + 1)?,
                parent_id: row.get(at + 2)?,
                work: row.get(at + 3)?,
                kind_type: row.get(at + 4)?,
                outline: row.get(at + 5)?,
                edits: added
                    .zip(removed)
                    .map(|(added, removed)| EditTotals { added, removed }),
            },
            paired_edits: added.is_some() == removed.is_some(),
        };
        Ok((stored, row.get(at + 8)?))
    }
}

pub(crate) struct Prior {
    pub(crate) item: Item,
    placed: Option<(StoredRow, i64)>,
}

impl Prior {
    pub(crate) fn unplaced(item: Item) -> Self {
        Self { item, placed: None }
    }

    pub(crate) fn batch(
        conn: &Connection,
        step: &'static str,
        sql: &'static str,
        params: impl rusqlite::Params,
    ) -> Result<Vec<Self>> {
        conn.prepare_cached(sql)
            .at(step)?
            .query_map(params, Self::from_row)
            .at(step)?
            .collect::<rusqlite::Result<_>>()
            .at(step)
    }

    pub(crate) fn from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Self::with_placement(crate::read::item_row(row)?, row)
    }

    pub(crate) fn for_revision(
        conn: &Connection,
        id: &ItemId,
        revise: impl FnOnce(&Item) -> Result<bool, crate::writer::WriteFailure>,
    ) -> Result<Option<Self>, crate::writer::WriteFailure> {
        let step = "items/for_revision.sql";
        let mut statement = conn
            .prepare_cached(include_str!("sql/items/for_revision.sql"))
            .at(step)?;
        let mut rows = statement.query([id.as_str()]).at(step)?;
        let Some(row) = rows.next().at(step)? else {
            return Ok(None);
        };
        let item = crate::read::item_row(row).at(step)?;
        if !revise(&item)? {
            return Ok(None);
        }
        Ok(Some(Self::with_placement(item, row).at(step)?))
    }

    pub(crate) fn with_placement(item: Item, row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        let (stored, number) = StoredRow::columns(row, 4)?;
        Ok(Self {
            item,
            placed: number.map(|number| (stored, number)),
        })
    }

    pub(crate) fn load(self, conn: &Connection) -> Result<(Stored, Option<i64>)> {
        let (row, number) = match self.placed {
            Some((row, number)) => (row, Some(number)),
            None => StoredRow::read(conn, &self.item.id)?,
        };
        Ok((
            Stored {
                item: self.item,
                row,
            },
            number,
        ))
    }
}

pub(crate) struct Stored {
    pub(crate) item: Item,
    pub(crate) row: StoredRow,
}

#[derive(Clone, Copy)]
pub(crate) enum Origin {
    Inserted,
    Existing,
}

pub(crate) fn save(
    conn: &Connection,
    thread: NumberedThread<'_>,
    item: &Item,
    placement: &Placement,
    native_id: Option<&str>,
    previous: Option<&Stored>,
) -> Result<(i64, Origin)> {
    let saved = match previous {
        None => (insert(conn, item, placement, native_id)?, Origin::Inserted),
        Some(previous) => {
            update(conn, item, placement, &previous.row)?;
            (previous.row.rowid, Origin::Existing)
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
    match before {
        Some(old) => crate::work_spans::moved(conn, thread, item.position, &old, &place)?,
        None => crate::work_spans::appended(conn, thread, item.position, &place)?,
    }
    Ok(saved)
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
    let status = tag(&item.status);
    let moved = *placement != stored.placement;
    if moved && placement.preserves_metadata(stored) {
        conn.prepare_cached(include_str!("sql/items/update_run.sql"))
            .at("items/update_run.sql")?
            .execute(params![
                stored.rowid,
                item.seq,
                body,
                status,
                placement.run_id,
                placement.work
            ])
            .at("items/update_run.sql")?;
        return Ok(());
    }
    if status == stored.status {
        conn.prepare_cached(include_str!("sql/items/update.sql"))
            .at("items/update.sql")?
            .execute(params![stored.rowid, item.seq, body])
            .at("items/update.sql")?;
    } else {
        conn.prepare_cached(include_str!("sql/items/update_status.sql"))
            .at("items/update_status.sql")?
            .execute(params![stored.rowid, item.seq, body, status])
            .at("items/update_status.sql")?;
    }
    if !moved {
        return Ok(());
    }
    conn.prepare_cached(include_str!("sql/items/set_placement.sql"))
        .at("items/set_placement.sql")?
        .execute(params![
            stored.rowid,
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
