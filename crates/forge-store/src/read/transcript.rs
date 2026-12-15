use super::{Budget, Result, from_body, latest_run, page_bounds, page_limit, read_budgeted, run};
use crate::error::AtStep as _;
use crate::work_spans;
use artisan_api::{Item, ItemsPage, ItemsQuery, Run, RunId, ThreadId, WorkSpan};
use rusqlite::{Connection, params};
use std::collections::{BTreeMap, btree_map::Entry};

#[derive(Clone, Copy)]
enum Direction {
    Earlier,
    Later,
}

impl Direction {
    const fn entries(self) -> (&'static str, &'static str) {
        match self {
            Self::Earlier => (
                "transcript/rows_backward.sql",
                include_str!("../sql/transcript/rows_backward.sql"),
            ),
            Self::Later => (
                "transcript/rows_forward.sql",
                include_str!("../sql/transcript/rows_forward.sql"),
            ),
        }
    }

    const fn work(self) -> (&'static str, &'static str) {
        match self {
            Self::Earlier => (
                "transcript/work_rows.sql",
                include_str!("../sql/transcript/work_rows.sql"),
            ),
            Self::Later => (
                "transcript/work_forward.sql",
                include_str!("../sql/transcript/work_forward.sql"),
            ),
        }
    }
}

enum PageRun {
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

struct Page<'a> {
    conn: &'a Connection,
    thread: &'a ThreadId,
    direction: Direction,
    budget: Budget,
    items: Vec<Item>,
    work: Vec<WorkSpan>,
    runs: BTreeMap<RunId, Option<PageRun>>,
}

impl Page<'_> {
    fn lookup(&mut self, id: Option<&RunId>) -> Result<Option<&PageRun>> {
        let Some(id) = id else { return Ok(None) };
        let record = match self.runs.entry(id.clone()) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => entry.insert(
                run(self.conn, id)?
                    .map(|run| PageRun::load(self.conn, run))
                    .transpose()?,
            ),
        };
        Ok(record.as_ref())
    }

    fn add_work(&mut self, span: WorkSpan, low: u64, high: u64) -> Result<bool> {
        if let Some(PageRun::Expanded(_)) = self.lookup(span.run_id.as_ref())? {
            let (step, sql) = self.direction.work();
            let mut statement = self.conn.prepare_cached(sql).at(step)?;
            let mut rows = statement
                .query(params![
                    self.thread.as_str(),
                    span.first.max(low),
                    span.last.min(high)
                ])
                .at(step)?;
            let (items, more) = read_budgeted(step, &mut rows, &mut self.budget)?;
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

    fn read(&mut self, query: &ItemsQuery) -> Result<bool> {
        let (after, before) = page_bounds(query);
        let low = after.saturating_add(1).unsigned_abs();
        let high = before.saturating_sub(1).max(0).unsigned_abs();
        let (step, sql) = self.direction.entries();
        let mut statement = self.conn.prepare_cached(sql).at(step)?;
        let mut rows = statement
            .query(params![self.thread.as_str(), after, before])
            .at(step)?;
        while let Some(row) = rows.next().at(step)? {
            if self.budget.items == 0 {
                return Ok(true);
            }
            let body = row
                .get_ref(5)
                .at(step)?
                .as_str_or_null()
                .map_err(rusqlite::Error::from)
                .at(step)?;
            if let Some(body) = body {
                if !self.budget.admit(body.len()) {
                    return Ok(true);
                }
                let item: Item = from_body(body)?;
                self.lookup(item.run_id.as_ref())?;
                self.items.push(item);
            } else {
                let span = work_spans::read(row).at(step)?;
                if self.add_work(span, low, high)? {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }
}

pub(crate) fn transcript_page(
    conn: &Connection,
    thread: &ThreadId,
    query: &ItemsQuery,
) -> Result<ItemsPage> {
    let snapshot =
        rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Deferred)
            .at("begin a read snapshot")?;
    let mut page = Page {
        conn,
        thread,
        direction: if query.after.is_some() {
            Direction::Later
        } else {
            Direction::Earlier
        },
        budget: Budget::new(page_limit(query)),
        items: Vec::new(),
        work: Vec::new(),
        runs: BTreeMap::new(),
    };
    if query.before.is_none()
        && query.after.is_none()
        && let Some(latest) = latest_run(conn, thread)?
    {
        page.runs
            .insert(latest.id.clone(), Some(PageRun::load(conn, latest)?));
    }
    let more = page.read(query)?;
    if matches!(page.direction, Direction::Earlier) {
        page.items.reverse();
        page.work.reverse();
    }
    snapshot.commit().at("finish a transcript read snapshot")?;
    Ok(ItemsPage {
        items: page.items,
        runs: page
            .runs
            .into_values()
            .flatten()
            .map(PageRun::into_run)
            .collect(),
        more,
        work: page.work,
    })
}
