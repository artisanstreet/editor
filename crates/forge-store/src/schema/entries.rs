use super::space::{self, Need};
use super::{MigrationFailure, Result};
use crate::entries::{Lane, NumberedThread, POSITION_MASK, VERSION};
use crate::error::{AtStep as _, StorageError};
use artisan_api::ThreadId;
use rusqlite::{Connection, params};

const ENTRY_BYTES: u64 = 128;
const IMAGE_BYTES: u64 = 256;
const COPIES_OF_AN_ID: u64 = 3;
const WRITTEN_TO_LOG_AND_DATABASE: u64 = 2;

pub(super) fn needed(conn: &Connection) -> Result<Need> {
    let (items, parents, members, runs, images): (u64, u64, u64, u64, u64) = conn
        .query_row(
            include_str!("../sql/migrations/entries/size.sql"),
            [],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            },
        )
        .at("migrations/entries/size.sql")?;
    let added =
        items * ENTRY_BYTES + images * IMAGE_BYTES + (parents + members) * COPIES_OF_AN_ID + runs;
    Ok(Need {
        database: added * WRITTEN_TO_LOG_AND_DATABASE,
        sorting: added,
    })
}

pub(super) fn require_space(conn: &Connection) -> Result<()> {
    space::require(conn, needed(conn)?)
}

pub(super) fn separate_positions(conn: &Connection) -> Result<()> {
    let newest: i64 = conn
        .query_row(
            include_str!("../sql/migrations/entries/newest.sql"),
            [],
            |row| row.get(0),
        )
        .at("migrations/entries/newest.sql")?;
    let highest = newest.min(POSITION_MASK);
    let step = "migrations/entries/crowded_threads.sql";
    let threads: Vec<ThreadId> = conn
        .prepare(include_str!(
            "../sql/migrations/entries/crowded_threads.sql"
        ))
        .at(step)?
        .query_map([highest], |row| row.get(0).map(ThreadId))
        .at(step)?
        .collect::<rusqlite::Result<_>>()
        .at(step)?;
    let mut taken = newest;
    for thread in &threads {
        let last =
            separate(conn, thread, highest).map_err(|source| MigrationFailure::Positions {
                thread: thread.clone(),
                source,
            })?;
        taken = taken.max(last);
    }
    for (thread, seq) in threads.into_iter().zip(taken + 1..) {
        renew(conn, &thread, seq)
            .map_err(|source| MigrationFailure::Positions { thread, source })?;
    }
    Ok(())
}

fn renew(conn: &Connection, thread: &ThreadId, seq: i64) -> Result<(), StorageError> {
    let mut renewed = 0;
    for (step, sql) in [
        (
            "migrations/entries/renew_run.sql",
            include_str!("../sql/migrations/entries/renew_run.sql"),
        ),
        (
            "migrations/entries/renew_item.sql",
            include_str!("../sql/migrations/entries/renew_item.sql"),
        ),
    ] {
        if renewed == 0 {
            renewed = conn.execute(sql, params![thread.as_str(), seq]).at(step)?;
        }
    }
    assert_eq!(
        renewed, 1,
        "invariant: thread {thread} has a newest item or run"
    );
    Ok(())
}

fn separate(conn: &Connection, thread: &ThreadId, highest: i64) -> Result<i64, StorageError> {
    let step = "migrations/entries/positions.sql";
    let items: Vec<(i64, String, i64)> = conn
        .prepare(include_str!("../sql/migrations/entries/positions.sql"))
        .at(step)?
        .query_map([thread.as_str()], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .at(step)?
        .collect::<rusqlite::Result<_>>()
        .at(step)?;
    let mut last = 0;
    for (row, item, stored) in items {
        let next = last + 1;
        last = if (next..=highest).contains(&stored) {
            stored
        } else {
            next
        };
        if last == stored {
            continue;
        }
        tracing::warn!(
            %thread,
            item,
            stored,
            given = last,
            "an item had no position of its own, so it was given the next free one"
        );
        conn.execute(
            include_str!("../sql/migrations/entries/move_item.sql"),
            params![row, last],
        )
        .at("migrations/entries/move_item.sql")?;
    }
    conn.execute(
        include_str!("../sql/migrations/entries/forget_spans.sql"),
        [thread.as_str()],
    )
    .at("migrations/entries/forget_spans.sql")?;
    crate::work_spans::backfill_thread(conn, thread)?;
    Ok(last)
}

pub(super) fn place(conn: &Connection) -> Result<()> {
    let step = "migrations/thread_numbers.sql";
    let numbers: Vec<(i64, ThreadId)> = conn
        .prepare(include_str!("../sql/migrations/thread_numbers.sql"))
        .at(step)?
        .query_map([], |row| Ok((row.get(0)?, ThreadId(row.get(1)?))))
        .at(step)?
        .collect::<rusqlite::Result<_>>()
        .at(step)?;
    for (number, thread) in numbers {
        place_thread(conn, NumberedThread::new(&thread, number)).map_err(|source| {
            MigrationFailure::Place {
                thread: thread.clone(),
                source,
            }
        })?;
    }
    require_every_item(conn)?;
    conn.execute(
        include_str!("../sql/migrations/set_projection.sql"),
        [VERSION],
    )
    .at("migrations/set_projection.sql")?;
    Ok(())
}

fn place_thread(conn: &Connection, thread: NumberedThread<'_>) -> Result<(), StorageError> {
    let lane = |lane| thread.key(lane, 0).value();
    let (visible, work, child) = (lane(Lane::Visible), lane(Lane::Work), lane(Lane::Child));
    let place = |step, sql, lane| {
        conn.prepare_cached(sql)
            .at(step)?
            .execute(params![thread.id.as_str(), lane])
            .at(step)
    };
    place(
        "migrations/entries/place_visible.sql",
        include_str!("../sql/migrations/entries/place_visible.sql"),
        visible,
    )?;
    place(
        "migrations/entries/place_work.sql",
        include_str!("../sql/migrations/entries/place_work.sql"),
        work,
    )?;
    place(
        "migrations/entries/place_children.sql",
        include_str!("../sql/migrations/entries/place_children.sql"),
        child,
    )?;
    for (step, sql) in [
        (
            "migrations/entries/place_messages.sql",
            include_str!("../sql/migrations/entries/place_messages.sql"),
        ),
        (
            "migrations/entries/place_notices.sql",
            include_str!("../sql/migrations/entries/place_notices.sql"),
        ),
    ] {
        conn.prepare_cached(sql)
            .at(step)?
            .execute(params![thread.id.as_str(), visible, work])
            .at(step)?;
    }
    let step = "migrations/entries/own_images.sql";
    conn.prepare_cached(include_str!("../sql/migrations/entries/own_images.sql"))
        .at(step)?
        .execute([thread.id.as_str()])
        .at(step)?;
    Ok(())
}

fn require_every_item(conn: &Connection) -> Result<()> {
    let step = "migrations/entries/counts.sql";
    let (items, placed): (u64, u64) = conn
        .query_row(
            include_str!("../sql/migrations/entries/counts.sql"),
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .at(step)?;
    if items == placed {
        return Ok(());
    }
    let none = ThreadId::from("");
    let start = NumberedThread::new(&none, 0);
    let (thread, item) = conn
        .query_row(
            include_str!("../sql/migrations/entries/unplaced.sql"),
            params![
                NumberedThread::SHIFT,
                start.key(Lane::Work, 0).value(),
                start.key(Lane::Child, 0).value()
            ],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .at("migrations/entries/unplaced.sql")?;
    Err(MigrationFailure::Unplaced { thread, item })
}
