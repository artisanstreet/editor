use super::{JsonBody, Result, item_row, numbered_items};
use crate::entries::NumberedThread;
use crate::error::AtStep as _;
use artisan_api::{Item, ItemId, ItemsQuery, Seq, Thread, ThreadId};
use rusqlite::{Connection, params};

#[derive(Debug)]
pub enum ItemContext {
    MissingThread(ThreadId),
    MissingItem,
    Found {
        thread: Box<Thread>,
        items: Vec<Item>,
        older: Option<Seq>,
    },
}

pub(crate) fn item_context(
    conn: &Connection,
    id: &ItemId,
    scope: Option<&ThreadId>,
    before: u32,
    after: u32,
) -> Result<ItemContext> {
    let step = "items/context.sql";
    let (item, header, number) = conn
        .prepare_cached(include_str!("../sql/items/context.sql"))
        .at(step)?
        .query_row(params![id.as_str(), scope.map(ThreadId::as_str)], |row| {
            let item = if row.get_ref(1)? == rusqlite::types::ValueRef::Null {
                None
            } else {
                Some(item_row(row)?)
            };
            Ok((
                item,
                row.get::<_, Option<JsonBody<Thread>>>(4)?,
                row.get::<_, Option<i64>>(5)?,
            ))
        })
        .at(step)?;
    let Some(header) = header else {
        return Ok(
            match scope.or_else(|| item.as_ref().map(|item| &item.thread_id)) {
                Some(thread) => ItemContext::MissingThread(thread.clone()),
                None => ItemContext::MissingItem,
            },
        );
    };
    let thread = header.decode()?;
    let Some(item) = item else {
        return Ok(ItemContext::MissingItem);
    };
    let numbered = number.map(|no| NumberedThread::new(&item.thread_id, no));
    let neighbors = |limit, before, after| {
        let query = ItemsQuery {
            before,
            after,
            limit: Some(limit),
        };
        numbered_items(conn, numbered, &query, item.parent_id.as_ref())
    };
    let earlier = neighbors(before.max(1), Some(item.position), None)?;
    let (mut items, older) = if before == 0 {
        (
            Vec::new(),
            (!earlier.items.is_empty()).then_some(item.position),
        )
    } else {
        let cursor = earlier
            .items
            .first()
            .filter(|_| earlier.more)
            .map(|entry| entry.position);
        (earlier.items, cursor)
    };
    let later = if after > 0 {
        neighbors(after, None, Some(item.position))?.items
    } else {
        Vec::new()
    };
    items.push(item);
    items.extend(later);
    Ok(ItemContext::Found {
        thread: Box::new(thread),
        items,
        older,
    })
}
