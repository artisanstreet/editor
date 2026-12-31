use super::{Budget, Result, latest_run, page_bounds, page_limit, run};
use crate::entries::cursor::{self, Cursor, Direction, Merged, Prepared, Slot};
use crate::entries::{Lane, NumberedThread, POSITION_MASK};
use crate::error::AtStep as _;
use crate::work_spans;
use artisan_api::{Item, ItemsPage, ItemsQuery, Run, RunId, Seq, ThreadId, WorkSpan};
use rusqlite::{Connection, params};
use std::collections::{BTreeMap, btree_map::Entry};

pub(super) struct PageRun {
    run: Run,
    answered: Option<bool>,
}

impl PageRun {
    const fn new(run: Run) -> Self {
        Self {
            run,
            answered: None,
        }
    }

    pub(super) fn expands(&mut self, conn: &Connection) -> Result<bool> {
        if !self.run.expands_transcript_work() {
            return Ok(false);
        }
        if self.run.is_live() {
            return Ok(true);
        }
        if let Some(answered) = self.answered {
            return Ok(!answered);
        }
        let step = "transcript/answered_continuation.sql";
        let answered = conn
            .prepare_cached(include_str!("../sql/transcript/answered_continuation.sql"))
            .at(step)?
            .query_row(
                params![self.run.thread_id.as_str(), self.run.id.as_str()],
                |row| row.get::<_, bool>(0),
            )
            .at(step)?;
        self.answered = Some(answered);
        Ok(!answered)
    }
}

fn run_in_thread(conn: &Connection, thread: &ThreadId, id: &RunId) -> Result<Option<Run>> {
    let found = super::one(
        conn,
        "runs/in_thread.sql",
        include_str!("../sql/runs/in_thread.sql"),
        [thread.as_str(), id.as_str()],
    )?;
    match found {
        Some(found) => Ok(Some(found)),
        None => run(conn, id),
    }
}

#[derive(Default)]
pub(super) struct PageRuns(BTreeMap<RunId, Option<PageRun>>);

impl PageRuns {
    pub(super) fn with_latest(conn: &Connection, thread: &ThreadId) -> Result<Self> {
        let mut runs = Self::default();
        if let Some(latest) = latest_run(conn, thread)? {
            runs.0.insert(latest.id.clone(), Some(PageRun::new(latest)));
        }
        Ok(runs)
    }

    pub(super) fn add(
        &mut self,
        conn: &Connection,
        thread: &ThreadId,
        id: Option<&RunId>,
    ) -> Result<Option<&mut PageRun>> {
        let Some(id) = id else { return Ok(None) };
        let record = match self.0.entry(id.clone()) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                entry.insert(run_in_thread(conn, thread, id)?.map(PageRun::new))
            }
        };
        Ok(record.as_mut())
    }

    pub(super) fn finish<'a>(
        self,
        conn: &Connection,
        thread: &ThreadId,
        ids: impl Iterator<Item = &'a RunId>,
    ) -> Result<Vec<Run>> {
        let mut needed = Vec::new();
        for id in ids {
            if needed.last() != Some(&id) && !self.0.contains_key(id) {
                needed.push(id);
            }
        }
        if needed.is_empty() {
            return Ok(self.into_runs());
        }
        needed.sort_unstable();
        needed.dedup();
        let mut runs = Vec::with_capacity(self.0.len() + needed.len());
        runs.extend(self.0.into_values().flatten().map(|record| record.run));
        if needed.len() < 8 {
            for id in needed {
                runs.extend(run_in_thread(conn, thread, id)?);
            }
        } else {
            let step = "runs/page.sql";
            let mut query = conn
                .prepare_cached(include_str!("../sql/runs/page.sql"))
                .at(step)?;
            let mut rows = query
                .query(params![thread.as_str(), super::to_body(&needed)?])
                .at(step)?;
            while let Some(row) = rows.next().at(step)? {
                if let Some(body) = row.get::<_, Option<super::JsonBody<Run>>>(1).at(step)? {
                    runs.push(body.decode()?);
                } else {
                    let index: usize = row.get(0).at(step)?;
                    let id = needed
                        .get(index)
                        .expect("invariant: json_each indexes the supplied run ids");
                    runs.extend(run(conn, id)?);
                }
            }
        }
        runs.sort_unstable_by(|a, b| a.id.cmp(&b.id));
        Ok(runs)
    }

    pub(super) fn into_runs(self) -> Vec<Run> {
        self.0
            .into_values()
            .flatten()
            .map(|record| record.run)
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
        if let Some(run) = self
            .runs
            .add(self.conn, self.thread.id, span.run_id.as_ref())?
            && run.expands(self.conn)?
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
    let runs = page.runs.finish(
        conn,
        thread.id,
        page.items.iter().filter_map(|item| item.run_id.as_ref()),
    )?;
    snapshot.commit().at("finish a transcript read snapshot")?;
    Ok(ItemsPage {
        items: page.items,
        runs,
        more,
        work: page.work,
    })
}
