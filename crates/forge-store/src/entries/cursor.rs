use super::{EntryKey, Lane, NumberedThread, VERSION, drawn};
use crate::error::{AtStep as _, StorageError};
use crate::read::{from_body, untag};
use artisan_api::activity::ActivityCategory;
use artisan_api::{Item, ItemId, RunId, Seq, WorkSpan};
use rusqlite::{CachedStatement, Connection, Params, Row, Rows, params};

type Result<T, E = StorageError> = std::result::Result<T, E>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Direction {
    Earlier,
    Later,
}

type Query = (&'static str, &'static str);

macro_rules! by_direction {
    ($direction:expr, $folder:literal, $backward:literal, $forward:literal) => {
        match $direction {
            Direction::Earlier => (
                concat!($folder, $backward),
                include_str!(concat!("../sql/", $folder, $backward)),
            ),
            Direction::Later => (
                concat!($folder, $forward),
                include_str!(concat!("../sql/", $folder, $forward)),
            ),
        }
    };
}

impl Direction {
    pub(crate) const fn lane(self) -> Query {
        by_direction!(self, "entries/", "lane_backward.sql", "lane_forward.sql")
    }

    pub(crate) const fn shape(self) -> Query {
        by_direction!(self, "entries/", "shape_backward.sql", "shape_forward.sql")
    }

    pub(crate) const fn children(self) -> Query {
        by_direction!(
            self,
            "entries/",
            "children_backward.sql",
            "children_forward.sql"
        )
    }

    pub(crate) const fn messages(self) -> Query {
        by_direction!(
            self,
            "entries/",
            "messages_backward.sql",
            "messages_forward.sql"
        )
    }

    pub(crate) const fn bodies(self) -> Query {
        by_direction!(
            self,
            "entries/",
            "bodies_backward.sql",
            "bodies_forward.sql"
        )
    }

    pub(crate) const fn spans(self) -> Query {
        by_direction!(
            self,
            "transcript/",
            "spans_backward.sql",
            "spans_forward.sql"
        )
    }
}

pub(crate) trait Placed {
    fn position(&self) -> Seq;
}

pub(crate) enum Shown {
    Entry {
        item: Box<Item>,
        whole: bool,
        bytes: usize,
    },
    OnlyInItems,
}

pub(crate) struct Entry {
    pub(crate) position: Seq,
    pub(crate) shown: Shown,
}

impl Placed for Entry {
    fn position(&self) -> Seq {
        self.position
    }
}

pub(crate) struct Member {
    pub(crate) position: Seq,
    pub(crate) item: ItemId,
    pub(crate) run: Option<RunId>,
    pub(crate) category: ActivityCategory,
}

pub(crate) enum Link {
    Member(Member),
    Apart(Box<Item>),
}

pub(crate) enum Foldable {
    Link { position: Seq, link: Link },
    OnlyInItems { position: Seq },
}

impl Placed for Foldable {
    fn position(&self) -> Seq {
        match self {
            Self::Link { position, .. } | Self::OnlyInItems { position } => *position,
        }
    }
}

impl Placed for WorkSpan {
    fn position(&self) -> Seq {
        self.first
    }
}

pub(crate) enum Slot {
    Entry(Entry),
    Span(WorkSpan),
}

impl Placed for Slot {
    fn position(&self) -> Seq {
        match self {
            Self::Entry(entry) => entry.position,
            Self::Span(span) => span.first,
        }
    }
}

const ROW: &str = "read an entry";

pub(crate) fn entry(thread: NumberedThread<'_>, row: &Row<'_>) -> Result<Entry> {
    let position = EntryKey::stored(row.get(0).at(ROW)?).position();
    if row.get::<_, i64>(1).at(ROW)? != VERSION {
        return Ok(Entry {
            position,
            shown: Shown::OnlyInItems,
        });
    }
    let item = drawn_item(thread, position, row)?;
    Ok(Entry {
        position,
        shown: Shown::Entry {
            item,
            whole: row.get(10).at(ROW)?,
            bytes: entry_text(row)?.len(),
        },
    })
}

fn entry_text<'r>(row: &'r Row<'_>) -> Result<&'r str> {
    row.get_ref(11)
        .at(ROW)?
        .as_str()
        .map_err(rusqlite::Error::from)
        .at(ROW)
}

fn drawn_item(thread: NumberedThread<'_>, position: Seq, row: &Row<'_>) -> Result<Box<Item>> {
    Ok(Box::new(Item {
        id: ItemId(row.get(3).at(ROW)?),
        thread_id: thread.id.clone(),
        position,
        seq: row.get(6).at(ROW)?,
        run_id: row.get::<_, Option<String>>(4).at(ROW)?.map(RunId),
        parent_id: row.get::<_, Option<String>>(5).at(ROW)?.map(ItemId),
        status: untag(row.get(7).at(ROW)?)?,
        created_at: row.get(8).at(ROW)?,
        updated_at: row.get(9).at(ROW)?,
        kind: from_body(entry_text(row)?)?,
    }))
}

pub(crate) fn only_in_items(_thread: NumberedThread<'_>, row: &Row<'_>) -> Result<Entry> {
    Ok(Entry {
        position: EntryKey::stored(row.get(0).at(ROW)?).position(),
        shown: Shown::OnlyInItems,
    })
}

pub(crate) fn slot(thread: NumberedThread<'_>, row: &Row<'_>) -> Result<Slot> {
    entry(thread, row).map(Slot::Entry)
}

pub(crate) fn work(_thread: NumberedThread<'_>, row: &Row<'_>) -> Result<WorkSpan> {
    crate::work_spans::read(row).at("read a work span")
}

pub(crate) fn span(thread: NumberedThread<'_>, row: &Row<'_>) -> Result<Slot> {
    work(thread, row).map(Slot::Span)
}

pub(crate) fn foldable(thread: NumberedThread<'_>, row: &Row<'_>) -> Result<Foldable> {
    let position = EntryKey::stored(row.get(0).at(ROW)?).position();
    if row.get::<_, i64>(1).at(ROW)? != VERSION {
        return Ok(Foldable::OnlyInItems { position });
    }
    let activity = row
        .get_ref(2)
        .at(ROW)?
        .as_str_or_null()
        .map_err(rusqlite::Error::from)
        .at(ROW)?;
    let link = match activity {
        Some(activity) => Link::Member(Member {
            position,
            item: ItemId(row.get(3).at(ROW)?),
            run: row.get::<_, Option<String>>(4).at(ROW)?.map(RunId),
            category: from_body(activity)?,
        }),
        None => Link::Apart(drawn_item(thread, position, row)?),
    };
    Ok(Foldable::Link { position, link })
}

type Read<T> = fn(NumberedThread<'_>, &Row<'_>) -> Result<T>;

pub(crate) struct Prepared<'c> {
    step: &'static str,
    statement: CachedStatement<'c>,
}

impl<'c> Prepared<'c> {
    pub(crate) fn new(conn: &'c Connection, (step, sql): Query) -> Result<Self> {
        Ok(Self {
            step,
            statement: conn.prepare_cached(sql).at(step)?,
        })
    }
}

pub(crate) struct Cursor<'s, T> {
    step: &'static str,
    thread: NumberedThread<'s>,
    rows: Rows<'s>,
    read: Read<T>,
    head: Option<T>,
}

impl<'s, T: Placed> Cursor<'s, T> {
    pub(crate) fn open(
        prepared: &'s mut Prepared<'_>,
        thread: NumberedThread<'s>,
        params: impl Params,
        read: Read<T>,
    ) -> Result<Self> {
        let mut cursor = Self {
            step: prepared.step,
            thread,
            rows: prepared.statement.query(params).at(prepared.step)?,
            read,
            head: None,
        };
        cursor.advance()?;
        Ok(cursor)
    }

    fn advance(&mut self) -> Result<Option<T>> {
        let next = match self.rows.next().at(self.step)? {
            Some(row) => Some((self.read)(self.thread, row)?),
            None => None,
        };
        Ok(std::mem::replace(&mut self.head, next))
    }
}

pub(crate) struct Merged<'s, T, const SOURCES: usize> {
    pub(crate) direction: Direction,
    pub(crate) sources: [Cursor<'s, T>; SOURCES],
}

impl<T: Placed, const SOURCES: usize> Merged<'_, T, SOURCES> {
    pub(crate) fn next(&mut self) -> Result<Option<T>> {
        let heads = self.sources.iter_mut().filter_map(|source| {
            let position = source.head.as_ref()?.position();
            Some((position, source))
        });
        let nearest = match self.direction {
            Direction::Earlier => heads.max_by_key(|(position, _)| *position),
            Direction::Later => heads.min_by_key(|(position, _)| *position),
        };
        match nearest {
            Some((_, source)) => source.advance(),
            None => Ok(None),
        }
    }
}

pub(crate) fn full_item(
    conn: &Connection,
    thread: NumberedThread<'_>,
    position: Seq,
) -> Result<(Item, usize)> {
    conn.prepare_cached(include_str!("../sql/entries/body.sql"))
        .at("entries/body.sql")?
        .query_row(params![thread.id.as_str(), position], |row| {
            Ok((crate::read::item_row(row)?, row.get_ref(0)?.as_str()?.len()))
        })
        .at("entries/body.sql")
}

impl Entry {
    pub(crate) fn full(
        self,
        conn: &Connection,
        thread: NumberedThread<'_>,
    ) -> Result<(Item, usize)> {
        match self.shown {
            Shown::Entry {
                item,
                whole: true,
                bytes,
            } => Ok((*item, bytes)),
            Shown::Entry { whole: false, .. } | Shown::OnlyInItems => {
                full_item(conn, thread, self.position)
            }
        }
    }

    pub(crate) fn drawn(self, conn: &Connection, thread: NumberedThread<'_>) -> Result<Box<Item>> {
        match self.shown {
            Shown::Entry { item, .. } => Ok(item),
            Shown::OnlyInItems => {
                let (item, _bytes) = full_item(conn, thread, self.position)?;
                drawn(conn, &item).map(|shown| Box::new(shown.into_owned()))
            }
        }
    }
}

impl Foldable {
    pub(crate) fn link(self, conn: &Connection, thread: NumberedThread<'_>) -> Result<Link> {
        let position = match self {
            Self::Link { link, .. } => return Ok(link),
            Self::OnlyInItems { position } => position,
        };
        let (item, _bytes) = full_item(conn, thread, position)?;
        Ok(match artisan_api::activity::chain_member(&item) {
            Some(category) => Link::Member(Member {
                position,
                item: item.id,
                run: item.run_id,
                category,
            }),
            None => Link::Apart(Box::new(drawn(conn, &item)?.into_owned())),
        })
    }
}

pub(crate) struct AgentSources<'c> {
    children: Prepared<'c>,
    messages: Prepared<'c>,
}

impl<'c> AgentSources<'c> {
    pub(crate) fn new(conn: &'c Connection, direction: Direction) -> Result<Self> {
        Ok(Self {
            children: Prepared::new(conn, direction.children())?,
            messages: Prepared::new(conn, direction.messages())?,
        })
    }

    pub(crate) fn open<'s, T: Placed>(
        &'s mut self,
        direction: Direction,
        thread: NumberedThread<'s>,
        agent: &ItemId,
        (after, before): (i64, i64),
        read: Read<T>,
    ) -> Result<Merged<'s, T, 2>> {
        let children = thread.between(Lane::Child, after, before);
        let everything = thread.everything();
        Ok(Merged {
            direction,
            sources: [
                Cursor::open(
                    &mut self.children,
                    thread,
                    params![children.after, children.before, agent.as_str()],
                    read,
                )?,
                Cursor::open(
                    &mut self.messages,
                    thread,
                    params![
                        after,
                        before,
                        agent.as_str(),
                        everything.after,
                        everything.before
                    ],
                    read,
                )?,
            ],
        })
    }
}

pub(crate) struct TopLevelSources<'c> {
    visible: Prepared<'c>,
    work: Prepared<'c>,
}

impl<'c> TopLevelSources<'c> {
    pub(crate) fn new(conn: &'c Connection, direction: Direction) -> Result<Self> {
        Ok(Self {
            visible: Prepared::new(conn, direction.lane())?,
            work: Prepared::new(conn, direction.shape())?,
        })
    }

    pub(crate) fn open<'s>(
        &'s mut self,
        direction: Direction,
        thread: NumberedThread<'s>,
        (after, before): (i64, i64),
    ) -> Result<Merged<'s, Entry, 2>> {
        let visible = thread.between(Lane::Visible, after, before);
        let work = thread.between(Lane::Work, after, before);
        Ok(Merged {
            direction,
            sources: [
                Cursor::open(
                    &mut self.visible,
                    thread,
                    params![visible.after, visible.before],
                    entry,
                )?,
                Cursor::open(
                    &mut self.work,
                    thread,
                    params![work.after, work.before],
                    only_in_items,
                )?,
            ],
        })
    }
}
