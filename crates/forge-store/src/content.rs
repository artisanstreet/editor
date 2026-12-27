use crate::collection::AnswerRefused;
use crate::error::AtStep as _;
use crate::error::StorageError;
use crate::item_row::Origin;
use artisan_api::{
    ContentId, ContentQuery, ContentRange, ContentRef, EditTotals, ElidedItem, FileChange, Item,
    TextContent, ToolBody, ToolKind,
};
use forge_content::ItemTexts as _;
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::BTreeSet;

mod diff;

pub const MAX_SOURCE_BYTES: u64 = 64 * 1024 * 1024;
pub(crate) const CHUNK_BYTES: usize = 32 * 1024;
pub const MAX_ITEM_BYTES: usize = 512 * 1024;
pub const MAX_FIELD_BYTES: usize = 4096;
pub const MAX_FIELD_ENTRIES: usize = 256;
const GRACE_MILLIS: i64 = 24 * 60 * 60 * 1000;

type Result<T, E = ContentError> = std::result::Result<T, E>;

#[derive(Debug, thiserror::Error)]
pub enum ContentError {
    #[error("the text is {bytes} bytes; the limit is 64 MiB")]
    TextTooLarge { bytes: u64 },
    #[error("metadata field {key} is {bytes} bytes; the limit is 4 KiB")]
    FieldTooLong { key: String, bytes: usize },
    #[error("field {key} has {entries} entries; the limit is 256")]
    TooManyEntries { key: String, entries: usize },
    #[error("the item's metadata is {bytes} bytes; the limit is 512 KiB")]
    MetadataTooLarge { bytes: u64 },
    #[error("the item's authored and structural data is {bytes} bytes; the limit is 64 MiB")]
    DataTooLarge { bytes: u64 },
    #[error("{content} is not a content identity")]
    InvalidIdentity { content: ContentId },
    #[error("content {content} is unknown or does not match its reference")]
    UnknownReference { content: ContentId },
    #[error("content {content} is no longer stored")]
    Missing { content: ContentId },
    #[error("a range of {limit} bytes is outside 4..65536")]
    RangeLimit { limit: u32 },
    #[error("offset {offset} is past the end of content {content}, which has {total}")]
    OffsetPastEnd {
        content: ContentId,
        offset: u64,
        total: u64,
    },
    #[error("stored content {content} is damaged: {damage}")]
    Damaged { content: ContentId, damage: Damage },
    #[error(
        "a collection record is {bytes} bytes; the limit is 64 KiB, so authored text needs a source reference"
    )]
    RecordTooLarge { bytes: usize },
    #[error("a collection record's identity is empty or longer than 4096 bytes")]
    RecordIdentity,
    #[error("the collection's data is {bytes} bytes; the limit is 64 MiB")]
    CollectionTooLarge { bytes: u64 },
    #[error("collection {content} depends on itself")]
    SelfDependency { content: ContentId },
    #[error("collection dependency {content} is not stored")]
    MissingDependency { content: ContentId },
    #[error("a page of {limit} records is outside 1..64")]
    CollectionLimit { limit: u32 },
    #[error("offset {offset} is past the {total} records of collection {content}")]
    RecordOffsetPastEnd {
        content: ContentId,
        offset: u64,
        total: u64,
    },
    #[error("an answer's display text exceeds 64 MiB")]
    AnswerDisplayTooLarge,
    #[error("{questions} questions have {answers} saved answers")]
    SavedAnswerCount { questions: u64, answers: u64 },
    #[error(transparent)]
    Refused(#[from] AnswerRefused),
    #[error(transparent)]
    Elided(#[from] ElidedItem),
    #[error(transparent)]
    Storage(#[from] StorageError),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Damage {
    #[error("a chunk is not UTF-8")]
    NotUtf8,
    #[error("its chunks have a gap")]
    ChunkGap,
    #[error("a chunk is missing")]
    MissingChunk,
    #[error("a range is incomplete")]
    IncompleteRange,
    #[error("its reference does not match the stored bytes")]
    DescriptorMismatch,
    #[error("its record index is missing or inconsistent")]
    RecordIndex,
    #[error("a record is larger than a range")]
    OversizedRecord,
    #[error("a record's bytes are incomplete")]
    IncompleteRecord,
    #[error("its record index lacks a trailing record")]
    MissingTrailingRecord,
    #[error("a page did not advance")]
    StalledPage,
}

pub(crate) fn to_usize(value: u64) -> usize {
    usize::try_from(value).expect("invariant: Forge runs on 64-bit targets")
}

fn damaged(content: &ContentId, damage: Damage) -> ContentError {
    ContentError::Damaged {
        content: content.clone(),
        damage,
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Stamped<'c> {
    pub(crate) conn: &'c Connection,
    pub(crate) now: artisan_api::Timestamp,
}

impl std::ops::Deref for Stamped<'_> {
    type Target = Connection;

    fn deref(&self) -> &Connection {
        self.conn
    }
}

pub(crate) fn normalize(
    conn: &Stamped<'_>,
    item: &mut Item,
    previous: Option<&Item>,
) -> Result<()> {
    if let Err(ElidedItem { item }) = item.require_full() {
        unreachable!("invariant: a stored item is never elided, item {item}");
    }
    let mut bytes = 0u64;
    item.kind.try_visit_texts_mut(|text| {
        bytes = bytes.saturating_add(text.byte_len());
        check_source_bytes(bytes)?;
        normalize_text(conn, text)
    })?;
    let checked = crate::collection::normalize_item(conn, &mut item.kind)?;
    if let Some(text) = crate::collection::derive_answer_text(
        conn.conn,
        &mut item.kind,
        previous.map(|item| &item.kind),
    )? {
        normalize_text(conn, text)?;
    }
    bytes = 0;
    item.kind.try_visit_texts(|text| {
        bytes = bytes.saturating_add(text.byte_len());
        Ok::<_, ContentError>(())
    })?;
    if let artisan_api::ItemKind::Question {
        answers: Some(artisan_api::Collection::Inline(answers)),
        ..
    } = &item.kind
    {
        for answer in answers.iter().flatten() {
            if let artisan_api::QuestionAnswer::Text { text } = answer {
                bytes = bytes.saturating_add(text.len() as u64);
            }
        }
    }
    let mut structural = 0u64;
    item.kind.try_visit_collection_sources(|source| {
        let metrics = checked.totals(source)?;
        bytes = bytes.saturating_add(metrics.authored);
        structural = structural.saturating_add(metrics.structural);
        Ok::<_, ContentError>(())
    })?;
    let encoded = crate::read::to_value(&*item)?;
    validate_metadata(&encoded["kind"], "")?;
    let encoded_bytes = json_len(&encoded);
    if encoded_bytes > MAX_ITEM_BYTES as u64 {
        return Err(ContentError::MetadataTooLarge {
            bytes: encoded_bytes,
        });
    }
    let total = bytes
        .saturating_add(structural)
        .saturating_add(encoded_bytes);
    if total > MAX_SOURCE_BYTES {
        return Err(ContentError::DataTooLarge { bytes: total });
    }
    Ok(())
}

fn json_len(value: &serde_json::Value) -> u64 {
    struct Count(u64);
    impl std::io::Write for Count {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0 += buf.len() as u64;
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut count = Count(0);
    serde_json::to_writer(&mut count, value)
        .expect("invariant: a JSON value always writes to a counter");
    count.0
}

pub(crate) fn validate_metadata(value: &serde_json::Value, key: &str) -> Result<()> {
    use serde_json::Value;
    match value {
        Value::String(text)
            if !matches!(
                key,
                "text"
                    | "answer_text"
                    | "description"
                    | "prompt"
                    | "result"
                    | "proposal"
                    | "caption"
                    | "message"
                    | "command"
                    | "input"
                    | "diff"
                    | "reason"
                    | "summary"
            ) =>
        {
            if text.len() > MAX_FIELD_BYTES {
                return Err(ContentError::FieldTooLong {
                    key: key.to_owned(),
                    bytes: text.len(),
                });
            }
        }
        Value::Array(values) => {
            if values.len() > MAX_FIELD_ENTRIES {
                return Err(ContentError::TooManyEntries {
                    key: key.to_owned(),
                    entries: values.len(),
                });
            }
            for value in values {
                validate_metadata(value, key)?;
            }
        }
        Value::Object(values) => {
            for (key, value) in values {
                validate_metadata(value, key)?;
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {}
    }
    Ok(())
}

pub(crate) fn source_present(conn: &Connection, source: &ContentRef) -> Result<bool, StorageError> {
    let step = "content/exists_with_size.sql";
    conn.prepare_cached(include_str!("sql/content/exists_with_size.sql"))
        .at(step)?
        .query_row(
            params![source.id.as_str(), source.bytes, source.lines],
            |row| row.get(0),
        )
        .at(step)
}

pub(crate) fn normalize_text(conn: &Stamped<'_>, text: &mut TextContent) -> Result<()> {
    match text {
        TextContent::Inline(value) if value.len() > artisan_api::INLINE_TEXT_BYTES => {
            let source = store_source(conn, value)?;
            *text = TextContent::Stored(source);
        }
        TextContent::Stored(source) => {
            if !source.id.is_valid() {
                return Err(ContentError::InvalidIdentity {
                    content: source.id.clone(),
                });
            }
            if !source_present(conn, source)? {
                return Err(ContentError::UnknownReference {
                    content: source.id.clone(),
                });
            }
        }
        TextContent::Inline(_) => {}
    }
    Ok(())
}

pub(crate) fn own(conn: &Connection, item: &Item, origin: Origin) -> Result<()> {
    let mut next = BTreeSet::new();
    item.kind.try_visit_texts(|text| {
        if let TextContent::Stored(source) = text {
            next.insert(source.id.0.clone());
        }
        Ok::<_, ContentError>(())
    })?;
    item.kind.try_visit_collection_sources(|source| {
        next.insert(source.id.0.clone());
        Ok::<_, ContentError>(())
    })?;
    let old = match origin {
        Origin::Inserted => BTreeSet::new(),
        Origin::Existing => conn
            .prepare_cached(include_str!("sql/content/owned.sql"))
            .at("content/owned.sql")?
            .query_map([item.id.as_str()], |row| row.get::<_, String>(0))
            .at("content/owned.sql")?
            .collect::<rusqlite::Result<BTreeSet<_>>>()
            .at("content/owned.sql")?,
    };
    for (step, sql, ids) in [
        (
            "content/disown.sql",
            include_str!("sql/content/disown.sql"),
            old.difference(&next),
        ),
        (
            "content/own.sql",
            include_str!("sql/content/own.sql"),
            next.difference(&old),
        ),
    ] {
        let mut ids = ids.peekable();
        if ids.peek().is_none() {
            continue;
        }
        let mut update = conn.prepare_cached(sql).at(step)?;
        for id in ids {
            update.execute(params![item.id.as_str(), id]).at(step)?;
        }
    }
    Ok(())
}

fn reaches_expected_end(start: u64, end: u64, limit: u32, total: u64) -> bool {
    let expected_end = start.saturating_add(u64::from(limit)).min(total);
    end <= expected_end
        && if expected_end == total {
            end == total
        } else {
            expected_end - end <= 3
        }
}

fn stored_bytes(conn: &Connection, id: &ContentId) -> Result<Option<u64>, StorageError> {
    conn.prepare_cached(include_str!("sql/content/bytes.sql"))
        .at("content/bytes.sql")?
        .query_row([id.as_str()], |row| row.get(0))
        .optional()
        .at("content/bytes.sql")
}

fn read_chunk<'r>(
    row: &'r rusqlite::Row<'_>,
    id: &ContentId,
    step: &'static str,
) -> Result<(u64, &'r str)> {
    let start = row.get(0).at(step)?;
    let bytes = row
        .get_ref(1)
        .at(step)?
        .as_blob()
        .map_err(rusqlite::Error::from)
        .at(step)?;
    let text = std::str::from_utf8(bytes).map_err(|_not_utf8| damaged(id, Damage::NotUtf8))?;
    Ok((start, text))
}

pub(crate) fn range(
    conn: &Connection,
    id: &ContentId,
    query: &ContentQuery,
) -> Result<Option<ContentRange>> {
    if !id.is_valid() {
        return Err(ContentError::InvalidIdentity {
            content: id.clone(),
        });
    }
    let limit = query.limit.unwrap_or(artisan_api::CONTENT_RANGE_BYTES);
    if !(4..=artisan_api::CONTENT_RANGE_BYTES).contains(&limit) {
        return Err(ContentError::RangeLimit { limit });
    }
    let Some(total) = stored_bytes(conn, id)? else {
        return Ok(None);
    };
    read_range(conn, id, total, query.offset, limit).map(Some)
}

pub(crate) fn read_range(
    conn: &Connection,
    id: &ContentId,
    total: u64,
    offset: u64,
    limit: u32,
) -> Result<ContentRange> {
    if offset > total {
        return Err(ContentError::OffsetPastEnd {
            content: id.clone(),
            offset,
            total,
        });
    }
    if offset == total {
        return Ok(ContentRange {
            id: id.clone(),
            start: total,
            end: total,
            total,
            text: String::new(),
        });
    }
    let locate = || {
        conn.prepare_cached(include_str!("sql/content/chunk_start.sql"))
            .at("content/chunk_start.sql")?
            .query_row(params![id.as_str(), offset], |row| row.get::<_, u64>(0))
            .at("content/chunk_start.sql")
    };
    let start_chunk = if offset == 0 { 0 } else { locate()? };
    let step = "content/chunks.sql";
    let mut read = conn
        .prepare_cached(include_str!("sql/content/chunks.sql"))
        .at(step)?;
    let mut rows = read
        .query(params![
            id.as_str(),
            start_chunk,
            offset.saturating_add(u64::from(limit))
        ])
        .at(step)?;
    let mut current = rows.next().at(step)?;
    if offset == 0
        && current
            .map(|row| row.get::<_, u64>(0))
            .transpose()
            .at(step)?
            != Some(0)
    {
        locate()?;
        return Err(damaged(id, Damage::MissingChunk));
    }
    let mut text = String::new();
    let mut actual_start = offset;
    while let Some(row) = current {
        let (chunk_start, chunk) = read_chunk(row, id, step)?;
        let from = chunk.floor_char_boundary(to_usize(offset.saturating_sub(chunk_start)));
        if text.is_empty() {
            actual_start = chunk_start + from as u64;
            let remaining = total.saturating_sub(actual_start);
            text.reserve_exact(to_usize(remaining.min(u64::from(limit))));
        }
        if chunk_start + from as u64 != actual_start + text.len() as u64 {
            return Err(damaged(id, Damage::ChunkGap));
        }
        let room = limit as usize - text.len();
        let to = chunk.floor_char_boundary(from + room);
        text.push_str(
            chunk
                .get(from..to)
                .expect("invariant: both ends are floored to character boundaries"),
        );
        if to < chunk.len() || text.len() == limit as usize {
            break;
        }
        current = rows.next().at(step)?;
    }
    if text.is_empty() {
        return Err(damaged(id, Damage::MissingChunk));
    }
    let end = actual_start + text.len() as u64;
    if !reaches_expected_end(actual_start, end, limit, total) {
        return Err(damaged(id, Damage::IncompleteRange));
    }
    Ok(ContentRange {
        id: id.clone(),
        start: actual_start,
        end,
        total,
        text,
    })
}

fn validate_reference(source: &ContentRef) -> Result<()> {
    check_source_bytes(source.bytes)?;
    let id = &source.id;
    if !id.is_valid() {
        return Err(ContentError::InvalidIdentity {
            content: id.clone(),
        });
    }
    Ok(())
}

pub(crate) fn source_text(conn: &Connection, source: &ContentRef) -> Result<String> {
    validate_reference(source)?;
    read_chunks(conn, source, String::with_capacity, String::push_str)
}

fn read_stored<T>(
    conn: &Connection,
    source: &ContentRef,
    init: impl FnOnce(usize) -> T,
    visit: impl FnMut(&mut T, &str),
) -> Result<T> {
    validate_reference(source)?;
    let id = &source.id;
    let total = stored_bytes(conn, id)?.ok_or_else(|| ContentError::Missing {
        content: id.clone(),
    })?;
    if total != source.bytes {
        return Err(damaged(id, Damage::DescriptorMismatch));
    }
    read_chunks(conn, source, init, visit)
}

fn read_chunks<T>(
    conn: &Connection,
    source: &ContentRef,
    init: impl FnOnce(usize) -> T,
    mut visit: impl FnMut(&mut T, &str),
) -> Result<T> {
    let id = &source.id;
    let total = source.bytes;
    let mut read = conn
        .prepare_cached(include_str!("sql/content/all_chunks.sql"))
        .at("content/all_chunks.sql")?;
    let mut rows = read.query([id.as_str()]).at("content/all_chunks.sql")?;
    let mut output = init(to_usize(total));
    let mut offset = 0;
    while let Some(row) = rows.next().at("content/all_chunks.sql")? {
        let (start, text) = read_chunk(row, id, "content/all_chunks.sql")?;
        if start != offset {
            return Err(damaged(id, Damage::ChunkGap));
        }
        if text.is_empty() {
            return Err(damaged(id, Damage::MissingChunk));
        }
        offset += text.len() as u64;
        if offset > total {
            return Err(damaged(id, Damage::DescriptorMismatch));
        }
        visit(&mut output, text);
    }
    if offset == 0 && total != 0 {
        return Err(damaged(id, Damage::MissingChunk));
    }
    if offset != total {
        return Err(damaged(id, Damage::IncompleteRange));
    }
    Ok(output)
}

pub(crate) fn resolve(conn: &Connection, text: &TextContent) -> Result<String> {
    match text {
        TextContent::Inline(text) => Ok(text.clone()),
        TextContent::Stored(source) => {
            read_stored(conn, source, String::with_capacity, String::push_str)
        }
    }
}

pub(crate) fn stored_prefix(
    conn: &Connection,
    source: &ContentRef,
    limit: usize,
) -> Result<String> {
    let mut remaining = limit;
    read_stored(
        conn,
        source,
        |size| String::with_capacity(size.min(limit)),
        |prefix, chunk| {
            let take = remaining.min(chunk.len());
            prefix.push_str(chunk.split_at(chunk.floor_char_boundary(take)).0);
            remaining -= take;
        },
    )
}

fn stored_diff_totals(conn: &Connection, source: &ContentRef) -> Result<EditTotals> {
    let cached = conn
        .prepare_cached(include_str!("sql/content/diff_totals.sql"))
        .at("content/diff_totals.sql")?
        .query_row([source.id.as_str()], |row| {
            Ok(EditTotals {
                added: row.get(0)?,
                removed: row.get(1)?,
            })
        })
        .optional()
        .at("content/diff_totals.sql")?;
    if let Some(totals) = cached {
        return Ok(totals);
    }
    let scan = read_stored(
        conn,
        source,
        |_| diff::DiffScan::default(),
        |scan, chunk| scan.feed(chunk.as_bytes()),
    )?;
    let totals = scan.finish();
    conn.prepare_cached(include_str!("sql/content/insert_diff_totals.sql"))
        .at("content/insert_diff_totals.sql")?
        .execute(params![source.id.as_str(), totals.added, totals.removed])
        .at("content/insert_diff_totals.sql")?;
    Ok(totals)
}

pub(crate) fn stored_diff(change: &FileChange) -> Option<&TextContent> {
    change.diff.as_ref().map(|diff| match diff {
        ToolBody::Full(text) => text,
        ToolBody::Elided { .. } => unreachable!(
            "invariant: the stored change to {} is never elided",
            change.path
        ),
    })
}

pub(crate) fn edit_totals(conn: &Connection, tool: &ToolKind) -> Result<Option<EditTotals>> {
    let ToolKind::Edit { changes } = tool else {
        return Ok(None);
    };
    let mut total = EditTotals::default();
    let mut offset = 0;
    loop {
        let stored_page;
        let slice = match changes {
            artisan_api::Collection::Inline(records) => records.as_slice(),
            artisan_api::Collection::Stored(reference) => {
                stored_page = crate::collection::range::<FileChange>(
                    conn,
                    &reference.source.id,
                    artisan_api::CollectionQuery {
                        offset,
                        limit: None,
                    },
                )?
                .ok_or_else(|| ContentError::Missing {
                    content: reference.source.id.clone(),
                })?;
                if stored_page.total != reference.count {
                    return Err(damaged(&reference.source.id, Damage::DescriptorMismatch));
                }
                stored_page.records.as_slice()
            }
        };
        for diff in slice.iter().filter_map(stored_diff) {
            let count = match diff {
                TextContent::Inline(text) => diff::totals(text),
                TextContent::Stored(source) => stored_diff_totals(conn, source)?,
            };
            total.added = total.added.saturating_add(count.added);
            total.removed = total.removed.saturating_add(count.removed);
        }
        offset += slice.len() as u64;
        match changes {
            artisan_api::Collection::Inline(_) => break,
            artisan_api::Collection::Stored(reference) if offset >= reference.count => break,
            artisan_api::Collection::Stored(reference) => {
                if slice.is_empty() {
                    return Err(damaged(&reference.source.id, Damage::StalledPage));
                }
            }
        }
    }
    Ok(Some(total))
}

pub(crate) fn collect(conn: &Connection, now: i64) -> Result<usize, StorageError> {
    const BATCH_BYTES: u64 = 16 * 1024 * 1024;
    let mut query = conn
        .prepare_cached(include_str!("sql/content/unreferenced.sql"))
        .at("content/unreferenced.sql")?;
    let mut rows = query
        .query([now.saturating_sub(GRACE_MILLIS)])
        .at("content/unreferenced.sql")?;
    let mut selected = Vec::new();
    let mut bytes = 0u64;
    while let Some(row) = rows.next().at("content/unreferenced.sql")? {
        let size: u64 = row.get(1).at("content/unreferenced.sql")?;
        if !selected.is_empty() && bytes.saturating_add(size) > BATCH_BYTES {
            break;
        }
        selected.push(row.get::<_, String>(0).at("content/unreferenced.sql")?);
        bytes = bytes.saturating_add(size);
        if bytes >= BATCH_BYTES {
            break;
        }
    }
    let mut delete = conn
        .prepare_cached(include_str!("sql/content/delete_unreferenced.sql"))
        .at("content/delete_unreferenced.sql")?;
    let mut removed = 0;
    for id in selected {
        removed += delete.execute([id]).at("content/delete_unreferenced.sql")?;
    }
    Ok(removed)
}

pub(crate) fn migrate(conn: &Stamped<'_>, collections: bool) -> Result<()> {
    let mut select = conn
        .prepare(include_str!("sql/migrations/items_by_rowid.sql"))
        .at("migrations/items_by_rowid.sql")?;
    let mut rows = select.query([]).at("migrations/items_by_rowid.sql")?;
    while let Some(row) = rows.next().at("migrations/items_by_rowid.sql")? {
        let id: String = row.get(0).at("migrations/items_by_rowid.sql")?;
        let original: String = row.get(1).at("migrations/items_by_rowid.sql")?;
        let mut value: serde_json::Value = crate::read::from_body(&original)?;
        if let Some(output) = value
            .pointer_mut("/kind/output")
            .and_then(serde_json::Value::as_object_mut)
            && !output.contains_key("text")
        {
            let head = output
                .remove("head")
                .and_then(|value| value.as_str().map(str::to_owned))
                .unwrap_or_default();
            let tail = output
                .remove("tail")
                .and_then(|value| value.as_str().map(str::to_owned))
                .unwrap_or_default();
            let omitted = output
                .remove("truncated_bytes")
                .and_then(|value| value.as_u64())
                .unwrap_or(0);
            let text = if omitted == 0 {
                format!("{head}{tail}")
            } else {
                format!(
                    "{head}\n… {omitted} bytes were not retained by the earlier Forge …\n{tail}"
                )
            };
            output.insert("text".into(), text.into());
            output.insert("omitted_bytes".into(), omitted.into());
        }
        crate::schema::legacy_approval(&mut value);
        let mut item: Item = crate::read::from_value(value)?;
        if collections {
            normalize(conn, &mut item, None)?;
        } else {
            item.kind
                .try_visit_texts_mut(|text| normalize_text(conn, text))?;
        }
        let normalized = crate::read::to_body(&item)?;
        if normalized != original {
            conn.execute(
                include_str!("sql/migrations/set_item_body.sql"),
                params![id, normalized],
            )
            .at("migrations/set_item_body.sql")?;
        }
        own(conn.conn, &item, Origin::Existing)?;
    }
    Ok(())
}

pub(crate) fn replay_input_text(
    conn: &Stamped<'_>,
    previous: &TextContent,
    text: &TextContent,
) -> Result<bool> {
    if let TextContent::Inline(value) = text
        && value.len() > artisan_api::INLINE_TEXT_BYTES
    {
        let TextContent::Stored(source) = previous else {
            return Ok(false);
        };
        if source.bytes != value.len() as u64 || *source != ContentRef::from_text(value) {
            return Ok(false);
        }
        ensure_source(conn, source, value)?;
        return Ok(true);
    }
    Ok(previous == text)
}

pub(crate) fn check_source_bytes(bytes: u64) -> Result<()> {
    if bytes > MAX_SOURCE_BYTES {
        return Err(ContentError::TextTooLarge { bytes });
    }
    Ok(())
}

fn store_source(conn: &Stamped<'_>, value: &str) -> Result<ContentRef> {
    check_source_bytes(value.len() as u64)?;
    let source = ContentRef::from_text(value);
    ensure_source(conn, &source, value)?;
    Ok(source)
}

fn ensure_source(conn: &Stamped<'_>, source: &ContentRef, value: &str) -> Result<()> {
    if let Some(mut chunks) = begin_source(conn, source)? {
        let mut remaining = value;
        while !remaining.is_empty() {
            let end = remaining.floor_char_boundary(CHUNK_BYTES);
            let (chunk, rest) = remaining.split_at(end);
            chunks.append(chunk)?;
            remaining = rest;
        }
    }
    Ok(())
}

pub(crate) struct SourceChunks<'a> {
    id: &'a ContentId,
    insert: rusqlite::CachedStatement<'a>,
    offset: u64,
}

impl SourceChunks<'_> {
    pub(crate) fn append(&mut self, text: &str) -> Result<(), StorageError> {
        self.insert
            .execute(params![self.id.as_str(), self.offset, text.as_bytes()])
            .at("content/insert_chunk.sql")?;
        self.offset += text.len() as u64;
        Ok(())
    }
}

pub(crate) fn begin_source<'a>(
    conn: &'a Stamped<'_>,
    source: &'a ContentRef,
) -> Result<Option<SourceChunks<'a>>, StorageError> {
    let exists: bool = conn
        .prepare_cached(include_str!("sql/content/exists.sql"))
        .at("content/exists.sql")?
        .query_row([source.id.as_str()], |row| row.get(0))
        .at("content/exists.sql")?;
    if exists {
        return Ok(None);
    }
    conn.prepare_cached(include_str!("sql/content/insert.sql"))
        .at("content/insert.sql")?
        .execute(params![
            source.id.as_str(),
            source.bytes,
            source.lines,
            conn.now
        ])
        .at("content/insert.sql")?;
    let insert = conn
        .prepare_cached(include_str!("sql/content/insert_chunk.sql"))
        .at("content/insert_chunk.sql")?;
    Ok(Some(SourceChunks {
        id: &source.id,
        insert,
        offset: 0,
    }))
}

#[cfg(test)]
#[path = "../tests/content/unit.rs"]
mod tests;
