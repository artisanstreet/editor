use crate::entries::{EntryKey, Lane, NumberedThread};
use crate::error::AtStep as _;
use crate::error::StorageError;
use artisan_api::{RunId, Seq, ThreadId, WorkSpan};
use rusqlite::{Connection, OptionalExtension, Row, Rows, params};

type Result<T, E = StorageError> = std::result::Result<T, E>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Place {
    Outside,
    Breaker,
    Member { run: Option<RunId>, worked: bool },
}

impl Place {
    fn worked(&self) -> u32 {
        u32::from(matches!(self, Self::Member { worked: true, .. }))
    }
}

fn worked_kind(kind_type: Option<&str>) -> bool {
    matches!(kind_type, Some("tool" | "agent" | "plan"))
}

enum Neighbour {
    Boundary,
    Member { position: Seq, run: Option<RunId> },
}

impl Neighbour {
    fn member_of(&self, run: Option<&RunId>) -> Option<Seq> {
        match self {
            Self::Member {
                position,
                run: theirs,
            } if theirs.as_ref() == run => Some(*position),
            Self::Member { .. } | Self::Boundary => None,
        }
    }

    fn position(&self) -> Option<Seq> {
        match self {
            Self::Member { position, .. } => Some(*position),
            Self::Boundary => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Span {
    first: Seq,
    last: Seq,
    run: Option<RunId>,
    items: u32,
    worked: u32,
}

impl Span {
    fn single(position: Seq, run: Option<RunId>, worked: u32) -> Self {
        Self {
            first: position,
            last: position,
            run,
            items: 1,
            worked,
        }
    }

    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            first: row.get(0)?,
            last: row.get(1)?,
            run: row.get::<_, Option<String>>(2)?.map(RunId::from),
            items: row.get(3)?,
            worked: row.get(4)?,
        })
    }

    fn shown(self) -> WorkSpan {
        WorkSpan {
            run_id: self.run,
            first: self.first,
            last: self.last,
            count: self.items,
            worked: self.worked > 0,
        }
    }
}

pub(crate) fn appended(
    conn: &Connection,
    thread: NumberedThread<'_>,
    position: Seq,
    place: &Place,
) -> Result<()> {
    let run = match place {
        Place::Outside | Place::Breaker => return Ok(()),
        Place::Member { run, .. } => run,
    };
    match neighbour(conn, thread, position, Side::Before)?.member_of(run.as_ref()) {
        None => insert(
            conn,
            thread.id,
            &Span::single(position, run.clone(), place.worked()),
        ),
        Some(last) => {
            let extended = conn
                .prepare_cached(include_str!("sql/work_spans/extend.sql"))
                .at("work_spans/extend.sql")?
                .execute(params![thread.id.as_str(), last, position, place.worked()])
                .at("work_spans/extend.sql")?;
            assert_eq!(
                extended, 1,
                "invariant: work in thread {} at {last} ends a span before appending {position}",
                thread.id
            );
            Ok(())
        }
    }
}

pub(crate) fn moved(
    conn: &Connection,
    thread: NumberedThread<'_>,
    position: Seq,
    old: &Place,
    new: &Place,
) -> Result<()> {
    if old == new {
        return Ok(());
    }
    if matches!(old, Place::Outside) {
        let crossing = reaching(conn, thread, position)?.filter(|span| span.last > position);
        return enter(conn, thread, position, new, crossing);
    }
    if let Place::Member { .. } = old {
        let mut span = reaching(conn, thread, position)?
            .filter(|span| span.last >= position)
            .expect("invariant: every work row lies in a stored work span");
        if span.items > 1 {
            span.items -= 1;
            span.worked -= old.worked();
            return keep_span(conn, thread, position, span, new);
        }
        delete(conn, thread.id, span.first)?;
    }
    match new {
        Place::Outside => join_across(conn, thread, position),
        Place::Breaker => Ok(()),
        Place::Member { .. } => enter(conn, thread, position, new, None),
    }
}

fn keep_span(
    conn: &Connection,
    thread: NumberedThread<'_>,
    position: Seq,
    mut span: Span,
    new: &Place,
) -> Result<()> {
    let first = span.first;
    if position == first {
        span.first = neighbour(conn, thread, position, Side::After)?
            .position()
            .expect("invariant: a span's later rows follow its first");
    } else if position == span.last {
        span.last = neighbour(conn, thread, position, Side::Before)?
            .position()
            .expect("invariant: a span's earlier rows precede its last");
    } else if !matches!(new, Place::Outside) {
        return enter(conn, thread, position, new, Some(span));
    }
    replace(conn, thread.id, first, &span)?;
    enter(conn, thread, position, new, None)
}

fn join_across(conn: &Connection, thread: NumberedThread<'_>, position: Seq) -> Result<()> {
    let before = neighbour(conn, thread, position, Side::Before)?;
    let after = neighbour(conn, thread, position, Side::After)?;
    let (
        Neighbour::Member {
            position: left,
            run,
        },
        Neighbour::Member {
            position: right,
            run: theirs,
        },
    ) = (before, after)
    else {
        return Ok(());
    };
    if run != theirs {
        return Ok(());
    }
    let left_span = ending_at(conn, thread, left)?;
    let right_span = starting_at(conn, thread, right)?;
    delete(conn, thread.id, right_span.first)?;
    replace(
        conn,
        thread.id,
        left_span.first,
        &Span {
            first: left_span.first,
            last: right_span.last,
            run,
            items: left_span.items + right_span.items,
            worked: left_span.worked + right_span.worked,
        },
    )
}

fn enter(
    conn: &Connection,
    thread: NumberedThread<'_>,
    position: Seq,
    new: &Place,
    crossing: Option<Span>,
) -> Result<()> {
    let Place::Member { run, .. } = new else {
        if matches!(new, Place::Breaker)
            && let Some(span) = crossing
        {
            split_around(conn, thread, position, span)?;
        }
        return Ok(());
    };
    if let Some(span) = crossing {
        if &span.run == run {
            return replace(
                conn,
                thread.id,
                span.first,
                &Span {
                    items: span.items + 1,
                    worked: span.worked + new.worked(),
                    ..span
                },
            );
        }
        split_around(conn, thread, position, span)?;
    }
    let left = neighbour(conn, thread, position, Side::Before)?
        .member_of(run.as_ref())
        .map(|left| ending_at(conn, thread, left))
        .transpose()?;
    let right = neighbour(conn, thread, position, Side::After)?
        .member_of(run.as_ref())
        .map(|right| starting_at(conn, thread, right))
        .transpose()?;
    let alone = Span::single(position, run.clone(), new.worked());
    match (left, right) {
        (Some(left), Some(right)) => {
            delete(conn, thread.id, right.first)?;
            replace(
                conn,
                thread.id,
                left.first,
                &Span {
                    last: right.last,
                    items: left.items + 1 + right.items,
                    worked: left.worked + alone.worked + right.worked,
                    ..left
                },
            )
        }
        (Some(left), None) => replace(
            conn,
            thread.id,
            left.first,
            &Span {
                last: position,
                items: left.items + 1,
                worked: left.worked + alone.worked,
                ..left
            },
        ),
        (None, Some(right)) => {
            delete(conn, thread.id, right.first)?;
            insert(
                conn,
                thread.id,
                &Span {
                    first: position,
                    items: right.items + 1,
                    worked: right.worked + alone.worked,
                    ..right
                },
            )
        }
        (None, None) => insert(conn, thread.id, &alone),
    }
}

fn split_around(
    conn: &Connection,
    thread: NumberedThread<'_>,
    position: Seq,
    span: Span,
) -> Result<()> {
    let first = thread.key(Lane::Work, span.first).value();
    let at = thread.key(Lane::Work, position).value();
    let last = thread.key(Lane::Work, span.last).value();
    let count_left = at - first <= last - at;
    let (low, high) = if count_left {
        (first, at - 1)
    } else {
        (at + 1, last)
    };
    let step = "work_spans/split.sql";
    let (items, worked, left_end, right_start) = conn
        .prepare_cached(include_str!("sql/work_spans/split.sql"))
        .at(step)?
        .query_row(params![first, at, last, low, high], |row| {
            Ok((
                row.get::<_, u32>(0)?,
                row.get::<_, u32>(1)?,
                row.get::<_, Option<i64>>(2)?,
                row.get::<_, Option<i64>>(3)?,
            ))
        })
        .at(step)?;
    let (Some(left_end), Some(right_start)) = (left_end, right_start) else {
        unreachable!(
            "invariant: splitting work in thread {} at {position} leaves a row on each side",
            thread.id
        );
    };
    assert!(
        items > 0
            && items < span.items
            && worked <= span.worked
            && span.worked - worked <= span.items - items,
        "invariant: work counts in thread {} partition at {position}",
        thread.id
    );
    let (left_items, left_worked) = if count_left {
        (items, worked)
    } else {
        (span.items - items, span.worked - worked)
    };
    let left = Span {
        first: span.first,
        last: EntryKey::stored(left_end).position(),
        run: span.run.clone(),
        items: left_items,
        worked: left_worked,
    };
    let right = Span {
        first: EntryKey::stored(right_start).position(),
        last: span.last,
        run: span.run,
        items: span.items - left_items,
        worked: span.worked - left_worked,
    };
    delete(conn, thread.id, span.first)?;
    insert(conn, thread.id, &left)?;
    insert(conn, thread.id, &right)
}

#[derive(Clone, Copy)]
enum Side {
    Before,
    After,
}

fn neighbour(
    conn: &Connection,
    thread: NumberedThread<'_>,
    position: Seq,
    side: Side,
) -> Result<Neighbour> {
    let at = i64::try_from(position).expect("invariant: an item's position fits its entry key");
    let (step, sql, low, high) = match side {
        Side::Before => (
            "work_spans/before.sql",
            include_str!("sql/work_spans/before.sql"),
            0,
            at,
        ),
        Side::After => (
            "work_spans/after.sql",
            include_str!("sql/work_spans/after.sql"),
            at,
            i64::MAX,
        ),
    };
    let work = thread.between(Lane::Work, low, high);
    let visible = thread.between(Lane::Visible, low, high);
    let found = conn
        .prepare_cached(sql)
        .at(step)?
        .query_row(
            params![work.after, work.before, visible.after, visible.before],
            |row| {
                let position = EntryKey::stored(row.get(0)?).position();
                let breaker = row
                    .get::<_, Option<i64>>(2)?
                    .map(|key| EntryKey::stored(key).position());
                if breaker.is_some_and(|boundary| match side {
                    Side::Before => boundary >= position,
                    Side::After => boundary <= position,
                }) {
                    return Ok(Neighbour::Boundary);
                }
                Ok(Neighbour::Member {
                    position,
                    run: row.get::<_, Option<String>>(1)?.map(RunId::from),
                })
            },
        )
        .optional()
        .at(step)?;
    Ok(found.unwrap_or(Neighbour::Boundary))
}

fn reaching(conn: &Connection, thread: NumberedThread<'_>, position: Seq) -> Result<Option<Span>> {
    conn.prepare_cached(include_str!("sql/work_spans/reaching.sql"))
        .at("work_spans/reaching.sql")?
        .query_row(params![thread.id.as_str(), position], Span::from_row)
        .optional()
        .at("work_spans/reaching.sql")
}

fn ending_at(conn: &Connection, thread: NumberedThread<'_>, last: Seq) -> Result<Span> {
    Ok(conn
        .prepare_cached(include_str!("sql/work_spans/ending_at.sql"))
        .at("work_spans/ending_at.sql")?
        .query_row(params![thread.id.as_str(), last], Span::from_row)
        .optional()
        .at("work_spans/ending_at.sql")?
        .expect("invariant: the last row of a run of work ends a stored span"))
}

fn starting_at(conn: &Connection, thread: NumberedThread<'_>, first: Seq) -> Result<Span> {
    Ok(conn
        .prepare_cached(include_str!("sql/work_spans/starting_at.sql"))
        .at("work_spans/starting_at.sql")?
        .query_row(params![thread.id.as_str(), first], Span::from_row)
        .optional()
        .at("work_spans/starting_at.sql")?
        .expect("invariant: the first row of a run of work starts a stored span"))
}

fn members(
    conn: &Connection,
    thread: NumberedThread<'_>,
    from: Seq,
    to: Seq,
    run: Option<RunId>,
) -> Result<Option<Span>> {
    let bound = |position| {
        i64::try_from(position).expect("invariant: an item's position fits its entry key")
    };
    let keys = thread.between(Lane::Work, bound(from) - 1, bound(to) + 1);
    let position = |key: Option<i64>| key.map(|key| EntryKey::stored(key).position());
    let (items, worked, first, last) = conn
        .prepare_cached(include_str!("sql/work_spans/members.sql"))
        .at("work_spans/members.sql")?
        .query_row(params![keys.after, keys.before], |row| {
            Ok((
                row.get::<_, u32>(0)?,
                row.get::<_, u32>(1)?,
                position(row.get(2)?),
                position(row.get(3)?),
            ))
        })
        .at("work_spans/members.sql")?;
    Ok(first.zip(last).map(|(first, last)| Span {
        first,
        last,
        run,
        items,
        worked,
    }))
}

fn insert(conn: &Connection, thread: &ThreadId, span: &Span) -> Result<()> {
    conn.prepare_cached(include_str!("sql/work_spans/insert.sql"))
        .at("work_spans/insert.sql")?
        .execute(params![
            thread.as_str(),
            span.first,
            span.last,
            span.run.as_ref().map(RunId::as_str),
            span.items,
            span.worked
        ])
        .at("work_spans/insert.sql")?;
    Ok(())
}

fn delete(conn: &Connection, thread: &ThreadId, first: Seq) -> Result<()> {
    conn.prepare_cached(include_str!("sql/work_spans/delete.sql"))
        .at("work_spans/delete.sql")?
        .execute(params![thread.as_str(), first])
        .at("work_spans/delete.sql")?;
    Ok(())
}

fn replace(conn: &Connection, thread: &ThreadId, first: Seq, span: &Span) -> Result<()> {
    delete(conn, thread, first)?;
    insert(conn, thread, span)
}

pub(crate) fn read(row: &Row<'_>) -> rusqlite::Result<WorkSpan> {
    Span::from_row(row).map(Span::shown)
}

pub(crate) fn clip(
    conn: &Connection,
    thread: NumberedThread<'_>,
    span: WorkSpan,
    low: Seq,
    high: Seq,
) -> Result<Option<WorkSpan>> {
    if span.first >= low && span.last <= high {
        return Ok(Some(span));
    }
    members(
        conn,
        thread,
        span.first.max(low),
        span.last.min(high),
        span.run_id,
    )
    .map(|part| part.map(Span::shown))
}

pub(crate) fn backfill(conn: &Connection) -> Result<()> {
    let step = "migrations/root_items.sql";
    let mut select = conn
        .prepare(include_str!("sql/migrations/root_items.sql"))
        .at(step)?;
    let mut rows = select.query([]).at(step)?;
    insert_spans_of(conn, step, &mut rows)
}

pub(crate) fn backfill_thread(conn: &Connection, thread: &ThreadId) -> Result<()> {
    let step = "migrations/root_items_of_thread.sql";
    let mut select = conn
        .prepare(include_str!("sql/migrations/root_items_of_thread.sql"))
        .at(step)?;
    let mut rows = select.query([thread.as_str()]).at(step)?;
    insert_spans_of(conn, step, &mut rows)
}

fn insert_spans_of(conn: &Connection, step: &'static str, rows: &mut Rows<'_>) -> Result<()> {
    let mut open: Option<(ThreadId, Span)> = None;
    while let Some(row) = rows.next().at(step)? {
        let thread = ThreadId::from(row.get::<_, String>(0).at(step)?);
        let position: Seq = row.get(1).at(step)?;
        let work: bool = row.get(2).at(step)?;
        let run = row.get::<_, Option<String>>(3).at(step)?.map(RunId::from);
        let worked = u32::from(worked_kind(
            row.get::<_, Option<String>>(4).at(step)?.as_deref(),
        ));
        match &mut open {
            Some((open_thread, span)) if work && *open_thread == thread && span.run == run => {
                span.last = position;
                span.items += 1;
                span.worked += worked;
                continue;
            }
            Some(_) | None => {}
        }
        if let Some((finished_thread, span)) = open.take() {
            insert(conn, &finished_thread, &span)?;
        }
        if work {
            open = Some((
                thread,
                Span {
                    first: position,
                    last: position,
                    run,
                    items: 1,
                    worked,
                },
            ));
        }
    }
    if let Some((thread, span)) = open {
        insert(conn, &thread, &span)?;
    }
    Ok(())
}
