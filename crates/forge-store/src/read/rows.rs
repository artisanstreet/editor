use super::transcript::{PageRuns, RowSources, around, inside};
use super::{Result, page_bounds};
use crate::entries::cursor::{
    self, AgentSources, Cursor, Direction, Entry, Foldable, Link, Merged, Prepared, Slot,
};
use crate::entries::{Lane, NumberedThread};
use crate::error::AtStep as _;
use crate::work_spans;
use artisan_api::{
    Item, ItemId, ItemsQuery, PageRow, RowsPage, RowsView, ThreadId, WorkChain, WorkSpan,
};
use rusqlite::{Connection, OptionalExtension as _, params};

struct Reading<'a> {
    conn: &'a Connection,
    thread: NumberedThread<'a>,
    direction: Direction,
    view: RowsView,
    limit: Option<usize>,
    found: Vec<PageRow>,
    runs: PageRuns,
}

impl Reading<'_> {
    fn full(&self) -> bool {
        self.limit.is_some_and(|limit| self.found.len() >= limit)
    }

    fn add_entry(&mut self, entry: Entry) -> Result<()> {
        self.add_item(entry.drawn(self.conn, self.thread)?)
    }

    fn add_item(&mut self, item: Box<Item>) -> Result<()> {
        self.runs
            .add(self.conn, self.thread.id, item.run_id.as_ref())?;
        self.found.push(PageRow::Item(item));
        Ok(())
    }

    fn add_chain(&mut self, chain: WorkChain) -> Result<()> {
        self.runs
            .add(self.conn, self.thread.id, chain.run_id.as_ref())?;
        self.found.push(PageRow::Chain(chain));
        Ok(())
    }

    fn add_entries<const SOURCES: usize>(
        &mut self,
        entries: &mut Merged<'_, Entry, SOURCES>,
    ) -> Result<bool> {
        while let Some(entry) = entries.next()? {
            if self.full() {
                return Ok(true);
            }
            self.add_entry(entry)?;
        }
        Ok(false)
    }

    fn fold<const SOURCES: usize>(
        &mut self,
        foldable: &mut Merged<'_, Foldable, SOURCES>,
    ) -> Result<bool> {
        let mut open: Option<WorkChain> = None;
        while let Some(next) = foldable.next()? {
            let link = next.link(self.conn, self.thread)?;
            let link = match (link, &mut open) {
                (Link::Member(member), Some(chain)) if chain.run_id == member.run => {
                    chain.include(member.position, member.item, member.category);
                    continue;
                }
                (link, _) => link,
            };
            if let Some(chain) = open.take() {
                self.add_chain(chain)?;
            }
            if self.full() {
                return Ok(true);
            }
            match link {
                Link::Member(member) => {
                    open = Some(WorkChain::of(
                        member.run,
                        member.position,
                        member.item,
                        member.category,
                    ));
                }
                Link::Apart(item) => self.add_item(item)?,
            }
        }
        if let Some(chain) = open {
            self.add_chain(chain)?;
        }
        Ok(false)
    }

    fn add_members(&mut self, span: &WorkSpan, low: u64, high: u64) -> Result<bool> {
        let (after, before) = around(span.first.max(low), span.last.min(high));
        let keys = self.thread.between(Lane::Work, after, before);
        let params = params![keys.after, keys.before];
        let direction = self.direction;
        match self.view {
            RowsView::Items => {
                let mut lane = Prepared::new(self.conn, direction.lane())?;
                let sources = [Cursor::open(&mut lane, self.thread, params, cursor::entry)?];
                self.add_entries(&mut Merged { direction, sources })
            }
            RowsView::Chains => {
                let mut lane = Prepared::new(self.conn, direction.lane())?;
                let sources = [Cursor::open(
                    &mut lane,
                    self.thread,
                    params,
                    cursor::foldable,
                )?];
                self.fold(&mut Merged { direction, sources })
            }
        }
    }

    fn add_span(&mut self, span: WorkSpan, low: u64, high: u64) -> Result<bool> {
        if let Some(run) = self
            .runs
            .add(self.conn, self.thread.id, span.run_id.as_ref())?
            && run.expands(self.conn)?
        {
            return self.add_members(&span, low, high);
        }
        if let Some(span) = work_spans::clip(self.conn, self.thread, span, low, high)? {
            self.found.push(PageRow::Work(span));
        }
        Ok(false)
    }

    fn read_transcript(&mut self, bounds: (i64, i64)) -> Result<bool> {
        let (low, high) = inside(bounds);
        let mut sources = RowSources::new(self.conn, self.direction)?;
        let mut slots = sources.open(self.direction, self.thread, bounds)?;
        while let Some(slot) = slots.next()? {
            if self.full() {
                return Ok(true);
            }
            match slot {
                Slot::Entry(entry) => self.add_entry(entry)?,
                Slot::Span(span) => {
                    if self.add_span(span, low, high)? {
                        return Ok(true);
                    }
                }
            }
        }
        Ok(false)
    }

    fn read_work(&mut self, bounds: (i64, i64)) -> Result<bool> {
        let (low, high) = inside(bounds);
        let direction = self.direction;
        let mut prepared = Prepared::new(self.conn, direction.spans())?;
        let mut spans = Merged {
            direction,
            sources: [Cursor::open(
                &mut prepared,
                self.thread,
                params![self.thread.id.as_str(), bounds.0, bounds.1],
                cursor::work,
            )?],
        };
        while let Some(span) = spans.next()? {
            if self.full() || self.add_members(&span, low, high)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn read_agent(&mut self, agent: &ItemId, bounds: (i64, i64)) -> Result<bool> {
        let direction = self.direction;
        let mut sources = AgentSources::new(self.conn, direction)?;
        match self.view {
            RowsView::Items => self.add_entries(&mut sources.open(
                direction,
                self.thread,
                agent,
                bounds,
                cursor::entry,
            )?),
            RowsView::Chains => self.fold(&mut sources.open(
                direction,
                self.thread,
                agent,
                bounds,
                cursor::foldable,
            )?),
        }
    }
}

#[derive(Debug)]
pub enum AgentPage {
    Missing,
    NotInThread,
    Items(artisan_api::ItemsPage),
    Rows(RowsPage),
}

pub(crate) fn agent_page(
    conn: &Connection,
    thread: &ThreadId,
    agent: &ItemId,
    query: &ItemsQuery,
    view: Option<RowsView>,
) -> Result<AgentPage> {
    let step = "items/agent_page.sql";
    let owner = conn
        .prepare_cached(include_str!("../sql/items/agent_page.sql"))
        .at(step)?
        .query_row([agent.as_str()], |row| {
            Ok((super::item_row(row)?, row.get::<_, Option<i64>>(4)?))
        })
        .optional()
        .at(step)?;
    let Some((item, number)) = owner else {
        return Ok(AgentPage::Missing);
    };
    if item.thread_id != *thread || !matches!(item.kind, artisan_api::ItemKind::Agent { .. }) {
        return Ok(AgentPage::NotInThread);
    }
    drop(item);
    let numbered = number.map(|n| NumberedThread::new(thread, n));
    match view {
        None => super::numbered_items(conn, numbered, query, Some(agent))?
            .with_runs(conn)
            .map(AgentPage::Items),
        Some(view) => numbered_rows(
            conn,
            numbered,
            RowsOf::Agent(agent),
            query,
            view,
            PageRuns::default(),
        )
        .map(AgentPage::Rows),
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum RowsOf<'a> {
    Transcript,
    Work,
    Agent(&'a ItemId),
}

pub(crate) fn rows_page(
    conn: &Connection,
    thread: &ThreadId,
    of: RowsOf<'_>,
    query: &ItemsQuery,
    view: RowsView,
) -> Result<RowsPage> {
    let snapshot =
        rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Deferred)
            .at("begin a read snapshot")?;
    let tail = matches!(of, RowsOf::Transcript) && query.before.is_none() && query.after.is_none();
    let runs = if tail {
        PageRuns::with_latest(conn, thread)?
    } else {
        PageRuns::default()
    };
    let thread = crate::entries::numbered(conn, thread)?;
    let page = numbered_rows(conn, thread, of, query, view, runs)?;
    snapshot.commit().at("finish a transcript read snapshot")?;
    Ok(page)
}

fn numbered_rows(
    conn: &Connection,
    thread: Option<NumberedThread<'_>>,
    of: RowsOf<'_>,
    query: &ItemsQuery,
    view: RowsView,
    runs: PageRuns,
) -> Result<RowsPage> {
    let Some(thread) = thread else {
        return Ok(RowsPage {
            rows: Vec::new(),
            runs: runs.into_runs(),
            more: false,
        });
    };
    let mut page = Reading {
        conn,
        thread,
        direction: super::direction(query),
        view,
        limit: query
            .limit
            .map(|limit| usize::try_from(limit).expect("invariant: Forge runs on 64-bit targets"))
            .map(|limit| limit.max(1)),
        found: Vec::new(),
        runs,
    };
    let bounds = page_bounds(query);
    let more = match of {
        RowsOf::Transcript => page.read_transcript(bounds)?,
        RowsOf::Work => page.read_work(bounds)?,
        RowsOf::Agent(agent) => page.read_agent(agent, bounds)?,
    };
    if page.direction == Direction::Earlier {
        page.found.reverse();
    }
    Ok(RowsPage {
        rows: page.found,
        runs: page.runs.into_runs(),
        more,
    })
}
