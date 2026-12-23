use super::{Budget, Result, latest_run, page_bounds, page_limit, run};
use crate::entries::cursor::{self, Cursor, Direction, Merged, Prepared, Slot};
use crate::entries::{Lane, NumberedThread, POSITION_MASK};
use crate::error::AtStep as _;
use crate::work_spans;
use artisan_api::{Item, ItemsPage, ItemsQuery, Run, RunId, Seq, ThreadId, WorkSpan};
use rusqlite::{Connection, OptionalExtension as _, params};
use std::collections::{BTreeMap, btree_map::Entry};

pub(super) enum PageRun {
    Expanded(Run),
    Collapsed(Run),
}

impl PageRun {
    fn load(conn: &Connection, run: Run) -> Result<Self> {
        if !run.expands_transcript_work() {
            return Ok(Self::Collapsed(run));
        }
        if run.is_live() {
            return Ok(Self::Expanded(run));
        }
        let step = "transcript/answered_continuation.sql";
        let answered = conn
            .prepare_cached(include_str!("../sql/transcript/answered_continuation.sql"))
            .at(step)?
            .query_row(params![run.thread_id.as_str(), run.id.as_str()], |row| {
                row.get::<_, bool>(0)
            })
            .at(step)?;
        Ok(if answered {
            Self::Collapsed(run)
        } else {
            Self::Expanded(run)
        })
    }

    fn into_run(self) -> Run {
        match self {
            Self::Expanded(run) | Self::Collapsed(run) => run,
        }
    }
}

fn run_in_thread(conn: &Connection, thread: &ThreadId, id: &RunId) -> Result<Option<Run>> {
    let step = "runs/in_thread.sql";
    let body: Option<String> = conn
        .prepare_cached(include_str!("../sql/runs/in_thread.sql"))
        .at(step)?
        .query_row([thread.as_str(), id.as_str()], |row| row.get(0))
        .optional()
        .at(step)?;
    match body {
        Some(body) => super::from_body(&body).map(Some),
        None => run(conn, id),
    }
}

#[derive(Default)]
pub(super) struct PageRuns(BTreeMap<RunId, Option<PageRun>>);

impl PageRuns {
    pub(super) fn with_latest(conn: &Connection, thread: &ThreadId) -> Result<Self> {
        let mut runs = Self::default();
        if let Some(latest) = latest_run(conn, thread)? {
            runs.0
                .insert(latest.id.clone(), Some(PageRun::load(conn, latest)?));
        }
        Ok(runs)
    }

    pub(super) fn add(
        &mut self,
        conn: &Connection,
        thread: &ThreadId,
        id: Option<&RunId>,
    ) -> Result<Option<&PageRun>> {
        let Some(id) = id else { return Ok(None) };
        let record = match self.0.entry(id.clone()) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => entry.insert(
                run_in_thread(conn, thread, id)?
                    .map(|run| PageRun::load(conn, run))
                    .transpose()?,
            ),
        };
        Ok(record.as_ref())
    }

    pub(super) fn into_runs(self) -> Vec<Run> {
        self.0
            .into_values()
            .flatten()
            .map(PageRun::into_run)
            .collect()
    }
}

pub(super) struct RowSources<'c> {
    visible: Prepared<'c>,
    spans: Prepared<'c>,
}

impl<'c> RowSources<'c> {
    pub(super) fn new(conn: &'c Connection, direction: Direction) -> Result<Self> {
        Ok(Self {
            visible: Prepared::new(conn, direction.lane())?,
            spans: Prepared::new(conn, direction.spans())?,
        })
    }

    pub(super) fn open<'s>(
        &'s mut self,
        direction: Direction,
        thread: NumberedThread<'s>,
        (after, before): (i64, i64),
    ) -> Result<Merged<'s, Slot, 2>> {
        let keys = thread.between(Lane::Visible, after, before);
        Ok(Merged {
            direction,
            sources: [
                Cursor::open(
                    &mut self.visible,
                    thread,
                    params![keys.after, keys.before],
                    cursor::slot,
                )?,
                Cursor::open(
                    &mut self.spans,
                    thread,
                    params![thread.id.as_str(), after, before],
                    cursor::span,
                )?,
            ],
        })
    }
}

struct Page<'a> {
    conn: &'a Connection,
    thread: NumberedThread<'a>,
    direction: Direction,
    budget: Budget,
    items: Vec<Item>,
    work: Vec<WorkSpan>,
    runs: PageRuns,
}

impl Page<'_> {
    fn add_work(&mut self, span: WorkSpan, low: u64, high: u64) -> Result<bool> {
        if let Some(PageRun::Expanded(_)) =
            self.runs
                .add(self.conn, self.thread.id, span.run_id.as_ref())?
        {
            let (items, more) = work_bodies(
                self.conn,
                self.thread,
                self.direction,
                around(span.first.max(low), span.last.min(high)),
                &mut self.budget,
            )?;
            self.items.extend(items);
            return Ok(more);
        }
        if let Some(span) = work_spans::clip(self.conn, self.thread, span, low, high)? {
            if !self.budget.admit(0) {
                return Ok(true);
            }
            self.work.push(span);
        }
        Ok(false)
    }

    fn read(&mut self, bounds: (i64, i64)) -> Result<bool> {
        let (low, high) = inside(bounds);
        let mut sources = RowSources::new(self.conn, self.direction)?;
        let mut slots = sources.open(self.direction, self.thread, bounds)?;
        while let Some(slot) = slots.next()? {
            if self.budget.items == 0 {
                return Ok(true);
            }
            match slot {
                Slot::Entry(entry) => {
                    let (item, bytes) = entry.full(self.conn, self.thread)?;
                    if !self.budget.admit(bytes) {
                        return Ok(true);
                    }
                    self.runs
                        .add(self.conn, self.thread.id, item.run_id.as_ref())?;
                    self.items.push(item);
                }
                Slot::Span(span) => {
                    if self.add_work(span, low, high)? {
                        return Ok(true);
                    }
                }
            }
        }
        Ok(false)
    }
}

pub(super) fn inside((after, before): (i64, i64)) -> (Seq, Seq) {
    (
        after.saturating_add(1).unsigned_abs(),
        before.saturating_sub(1).max(0).unsigned_abs(),
    )
}

pub(super) fn around(first: Seq, last: Seq) -> (i64, i64) {
    let bound = |position| {
        i64::try_from(position).expect("invariant: an item's position fits its entry key")
    };
    (bound(first) - 1, bound(last).saturating_add(1))
}

pub(super) fn work_bodies(
    conn: &Connection,
    thread: NumberedThread<'_>,
    direction: Direction,
    (after, before): (i64, i64),
    budget: &mut Budget,
) -> Result<(Vec<Item>, bool)> {
    let keys = thread.between(Lane::Work, after, before);
    let (step, sql) = direction.bodies();
    let mut statement = conn.prepare_cached(sql).at(step)?;
    let mut rows = statement
        .query(params![
            keys.after,
            keys.before,
            thread.id.as_str(),
            POSITION_MASK
        ])
        .at(step)?;
    super::read_budgeted(step, &mut rows, budget)
}

pub(crate) fn transcript_page(
    conn: &Connection,
    thread: &ThreadId,
    query: &ItemsQuery,
) -> Result<ItemsPage> {
    let snapshot =
        rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Deferred)
            .at("begin a read snapshot")?;
    let runs = if query.before.is_none() && query.after.is_none() {
        PageRuns::with_latest(conn, thread)?
    } else {
        PageRuns::default()
    };
    let Some(thread) = crate::entries::numbered(conn, thread)? else {
        return Ok(ItemsPage {
            items: Vec::new(),
            runs: runs.into_runs(),
            more: false,
            work: Vec::new(),
        });
    };
    let mut page = Page {
        conn,
        thread,
        direction: super::direction(query),
        budget: Budget::new(page_limit(query)),
        items: Vec::new(),
        work: Vec::new(),
        runs,
    };
    let more = page.read(page_bounds(query))?;
    if page.direction == Direction::Earlier {
        page.items.reverse();
        page.work.reverse();
    }
    snapshot.commit().at("finish a transcript read snapshot")?;
    Ok(ItemsPage {
        items: page.items,
        runs: page.runs.into_runs(),
        more,
        work: page.work,
    })
}
