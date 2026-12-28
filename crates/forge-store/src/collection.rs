use crate::content::{ContentError, Damage, to_usize};
use crate::error::AtStep as _;
use artisan_api::{CollectionQuery, CollectionRange, CollectionRef, ContentId, ContentRef};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Serialize, de::DeserializeOwned};
use std::collections::{BTreeSet, HashMap};
use std::fmt::Write as _;
use std::ops::{ControlFlow, Range};

pub const MAX_COLLECTION_BYTES: u64 = 64 * 1024 * 1024;
const BATCH_ENTRIES: u32 = 256;

type Result<T, E = ContentError> = std::result::Result<T, E>;

#[derive(Debug, thiserror::Error)]
pub enum AnswerRefused {
    #[error("{0}")]
    Invalid(&'static str),
    #[error("submitted choices must be inline")]
    StoredChoices,
    #[error("unknown question choice")]
    UnknownChoice,
    #[error("answer count does not match questions")]
    CountMismatch,
    #[error("This question needs its engine, which has stopped.")]
    EngineStopped,
    #[error("This question was already answered differently.")]
    AnsweredDifferently,
    #[error("This question is not waiting for an answer.")]
    NotWaiting,
    #[error("Item {item} is not a question.")]
    NotAQuestion { item: artisan_api::ItemId },
}

fn damaged(content: &ContentId, damage: Damage) -> ContentError {
    ContentError::Damaged {
        content: content.clone(),
        damage,
    }
}

fn missing(content: &ContentId) -> ContentError {
    ContentError::Missing {
        content: content.clone(),
    }
}

fn written(result: std::fmt::Result) {
    result.expect("invariant: writing to a String cannot fail");
}

fn encode<T: Serialize>(record: &T) -> Result<String> {
    let json = crate::read::to_body(record)?;
    if json.len() > forge_content::INLINE_COLLECTION_BYTES {
        return Err(ContentError::RecordTooLarge { bytes: json.len() });
    }
    Ok(json)
}

fn record_key(encoded: &str) -> Result<(Option<String>, Option<String>)> {
    let value: serde_json::Value = crate::read::from_body(encoded)?;
    let key = match &value {
        serde_json::Value::String(key) => Some(key.clone()),
        serde_json::Value::Object(record) => record
            .get("id")
            .and_then(|id| id.as_str())
            .map(str::to_owned),
        serde_json::Value::Null
        | serde_json::Value::Bool(_)
        | serde_json::Value::Number(_)
        | serde_json::Value::Array(_) => None,
    };
    if !key
        .as_ref()
        .is_none_or(|key| !key.is_empty() && key.len() <= 4096)
    {
        return Err(ContentError::RecordIdentity);
    }
    let label = value
        .get("label")
        .and_then(|label| label.as_str())
        .map(str::to_owned);
    Ok((key, label))
}

const INSERT_CONTENT: &str = include_str!("sql/collection/insert_content.sql");
const INSERT_COLLECTION: &str = include_str!("sql/collection/insert.sql");
const INSERT_RECORD: &str = include_str!("sql/collection/insert_record.sql");
const INSERT_CHUNK: &str = include_str!("sql/content/insert_chunk.sql");
const RECORD_COUNT: &str = include_str!("sql/collection/count.sql");
const INSERT_DEPENDENCY: &str = include_str!("sql/content/insert_dependency.sql");

fn check_dependencies(
    conn: &Connection,
    source: &ContentId,
    dependencies: &BTreeSet<ContentId>,
) -> Result<()> {
    if dependencies.is_empty() {
        return Ok(());
    }
    let step = "collection/invalid_dependency.sql";
    let invalid: Option<String> = conn
        .prepare_cached(include_str!("sql/collection/invalid_dependency.sql"))
        .at(step)?
        .query_row(
            params![crate::read::to_body(dependencies)?, source.as_str()],
            |row| row.get(0),
        )
        .at(step)?;
    match invalid.map(ContentId) {
        Some(content) if &content == source => Err(ContentError::SelfDependency { content }),
        Some(content) => Err(ContentError::MissingDependency { content }),
        None => Ok(()),
    }
}

fn record_dependencies(
    conn: &Connection,
    parent: &ContentId,
    dependencies: &BTreeSet<ContentId>,
) -> Result<()> {
    if dependencies.is_empty() {
        return Ok(());
    }
    let step = "content/insert_dependency.sql";
    let mut insert = conn.prepare_cached(INSERT_DEPENDENCY).at(step)?;
    for child in dependencies {
        insert
            .execute(params![parent.as_str(), child.as_str()])
            .at(step)?;
    }
    Ok(())
}

fn check_record_count(conn: &Connection, id: &ContentId, expected: u64) -> Result<()> {
    let step = "collection/count.sql";
    let known: u64 = conn
        .prepare_cached(RECORD_COUNT)
        .at(step)?
        .query_row([id.as_str()], |row| row.get(0))
        .at(step)?;
    if known != expected {
        return Err(damaged(id, Damage::DescriptorMismatch));
    }
    Ok(())
}

fn store<T: Serialize>(
    conn: &crate::content::Stamped<'_>,
    records: &[T],
    dependencies: &BTreeSet<ContentId>,
    authored_bytes: u64,
    nested_structural_bytes: u64,
) -> Result<CollectionRef> {
    let reference = forge_content::collection_ref(records)
        .map_err(crate::error::StorageError::encode::<[T]>)?;
    let source = reference.source;
    let bytes = source
        .bytes
        .saturating_add(authored_bytes)
        .saturating_add(nested_structural_bytes);
    if bytes > MAX_COLLECTION_BYTES {
        return Err(ContentError::CollectionTooLarge { bytes });
    }
    check_dependencies(conn, &source.id, dependencies)?;
    let inserted = conn
        .prepare_cached(INSERT_CONTENT)
        .at("collection/insert_content.sql")?
        .execute(params![
            source.id.as_str(),
            source.bytes,
            source.lines,
            conn.now
        ])
        .at("collection/insert_content.sql")?
        != 0;
    let indexed = conn
        .prepare_cached(INSERT_COLLECTION)
        .at("collection/insert.sql")?
        .execute(params![
            source.id.as_str(),
            records.len() as u64,
            authored_bytes,
            source.bytes.saturating_add(nested_structural_bytes)
        ])
        .at("collection/insert.sql")?
        != 0;
    if inserted || indexed {
        let mut insert_record = conn
            .prepare_cached(INSERT_RECORD)
            .at("collection/insert_record.sql")?;
        let mut insert_chunk = conn
            .prepare_cached(INSERT_CHUNK)
            .at("content/insert_chunk.sql")?;
        let mut buffer = String::with_capacity(if inserted {
            crate::content::CHUNK_BYTES + artisan_api::COLLECTION_RANGE_BYTES
        } else {
            0
        });
        let mut chunk_start = 0u64;
        let mut position = 0u64;
        for (ordinal, record) in records.iter().enumerate() {
            let encoded = encode(record)?;
            let end = position + encoded.len() as u64;
            if indexed {
                let (key, label) = record_key(&encoded)?;
                insert_record
                    .execute(params![
                        source.id.as_str(),
                        ordinal as u64,
                        position,
                        end,
                        key,
                        label
                    ])
                    .at("collection/insert_record.sql")?;
            }
            position = end + 1;
            if !inserted {
                continue;
            }
            buffer.push_str(&encoded);
            buffer.push('\n');
            while buffer.len() >= crate::content::CHUNK_BYTES {
                let mut boundary = crate::content::CHUNK_BYTES;
                while !buffer.is_char_boundary(boundary) {
                    boundary -= 1;
                }
                insert_chunk
                    .execute(params![
                        source.id.as_str(),
                        chunk_start,
                        &buffer.as_bytes()[..boundary]
                    ])
                    .at("content/insert_chunk.sql")?;
                buffer.drain(..boundary);
                chunk_start += boundary as u64;
            }
        }
        if !buffer.is_empty() {
            insert_chunk
                .execute(params![source.id.as_str(), chunk_start, buffer.as_bytes()])
                .at("content/insert_chunk.sql")?;
        }
    }
    if !indexed {
        check_record_count(conn, &source.id, records.len() as u64)?;
    }
    record_dependencies(conn, &source.id, dependencies)?;
    Ok(CollectionRef {
        source,
        count: records.len() as u64,
    })
}

pub(crate) fn range<T: DeserializeOwned>(
    conn: &Connection,
    id: &ContentId,
    query: CollectionQuery,
) -> Result<Option<CollectionRange<T>>> {
    read_range(conn, id, query, artisan_api::COLLECTION_RANGE_ENTRIES)
}

pub(crate) fn batch<T: DeserializeOwned>(
    conn: &Connection,
    id: &ContentId,
    wanted: Range<u64>,
) -> Result<Option<CollectionRange<T>>> {
    let count = u32::try_from(wanted.end.saturating_sub(wanted.start))
        .unwrap_or(BATCH_ENTRIES)
        .min(BATCH_ENTRIES);
    let query = CollectionQuery {
        offset: wanted.start,
        limit: Some(count),
    };
    read_range(conn, id, query, BATCH_ENTRIES)
}

fn read_range<T: DeserializeOwned>(
    conn: &Connection,
    id: &ContentId,
    query: CollectionQuery,
    max_entries: u32,
) -> Result<Option<CollectionRange<T>>> {
    if !id.is_valid() {
        return Err(ContentError::InvalidIdentity {
            content: id.clone(),
        });
    }
    let limit = query.limit.unwrap_or(max_entries);
    if !(1..=max_entries).contains(&limit) {
        return Err(ContentError::CollectionLimit { limit });
    }
    let step = "collection/header.sql";
    let mut header = conn
        .prepare_cached(include_str!("sql/collection/header.sql"))
        .at(step)?;
    let mut headers = header.query([id.as_str()]).at(step)?;
    let Some(row) = headers.next().at(step)? else {
        return Ok(None);
    };
    let reference = CollectionRef {
        source: ContentRef {
            id: id.clone(),
            bytes: row.get(0).at(step)?,
            lines: row.get(1).at(step)?,
        },
        count: row.get(2).at(step)?,
    };
    let records = page(conn, &reference, query.offset, limit)?;
    Ok(Some(CollectionRange {
        source: reference.source,
        start: query.offset,
        end: query.offset + records.len() as u64,
        total: reference.count,
        records,
    }))
}

fn page<T: DeserializeOwned>(
    conn: &Connection,
    reference: &CollectionRef,
    offset: u64,
    limit: u32,
) -> Result<Vec<T>> {
    let id = &reference.source.id;
    let bytes = reference.source.bytes;
    let total = reference.count;
    if offset > total {
        return Err(ContentError::RecordOffsetPastEnd {
            content: id.clone(),
            offset,
            total,
        });
    }
    let mut select = conn
        .prepare_cached(include_str!("sql/collection/records.sql"))
        .at("collection/records.sql")?;
    let mut rows = select
        .query(params![id.as_str(), offset, limit])
        .at("collection/records.sql")?;
    let mut spans = Vec::with_capacity(to_usize(total - offset).min(limit as usize));
    let mut loaded_bytes = 0usize;
    let mut byte_limited = false;
    while let Some(row) = rows.next().at("collection/records.sql")? {
        let ordinal: u64 = row.get(0).at("collection/records.sql")?;
        let start: u64 = row.get(1).at("collection/records.sql")?;
        let end: u64 = row.get(2).at("collection/records.sql")?;
        if !(ordinal == offset + spans.len() as u64 && end >= start && end <= bytes) {
            return Err(damaged(id, Damage::RecordIndex));
        }
        let size = to_usize(end - start);
        if size > forge_content::INLINE_COLLECTION_BYTES
            || size > artisan_api::CONTENT_RANGE_BYTES as usize
        {
            return Err(damaged(id, Damage::OversizedRecord));
        }
        if loaded_bytes + size > artisan_api::COLLECTION_RANGE_BYTES {
            byte_limited = true;
            break;
        }
        spans.push(start..end);
        loaded_bytes += size;
    }
    if offset != total && spans.is_empty() {
        return Err(damaged(id, Damage::RecordIndex));
    }
    let page_end = offset + spans.len() as u64;
    if !byte_limited && page_end != offset.saturating_add(u64::from(limit)).min(total) {
        return Err(damaged(id, Damage::MissingTrailingRecord));
    }
    read_records(conn, id, bytes, &spans)
}

fn read_records<T: DeserializeOwned>(
    conn: &Connection,
    id: &ContentId,
    bytes: u64,
    spans: &[Range<u64>],
) -> Result<Vec<T>> {
    let mut records = Vec::with_capacity(spans.len());
    for mut run in spans.chunk_by(|a, b| b.start == a.end.saturating_add(1)) {
        while let Some((first, tail)) = run.split_first() {
            let start = first.start;
            let max_end = start.saturating_add(u64::from(artisan_api::CONTENT_RANGE_BYTES));
            let count = tail.partition_point(|span| span.end <= max_end);
            let end = run[count].end;
            let (batch, rest) = run.split_at(count + 1);
            run = rest;
            let size =
                u32::try_from(end - start).expect("invariant: a batch fits in one content range");
            let source = crate::content::read_range(conn, id, bytes, start, size.max(4))?;
            if !(source.start == start && source.end >= end) {
                return Err(damaged(id, Damage::IncompleteRecord));
            }
            for span in batch {
                let record = source
                    .text
                    .get(to_usize(span.start - start)..to_usize(span.end - start))
                    .ok_or_else(|| damaged(id, Damage::IncompleteRecord))?;
                records.push(crate::read::from_body::<T>(record)?);
            }
        }
    }
    Ok(records)
}

fn validate_answer(
    conn: &Connection,
    question: &artisan_api::Question,
    answer: Option<&artisan_api::QuestionAnswer>,
) -> Result<()> {
    let artisan_api::Collection::Stored(reference) = &question.options else {
        return Ok(question
            .validate_answer(answer)
            .map_err(AnswerRefused::Invalid)?);
    };
    question
        .validate_answer_structure(answer)
        .map_err(AnswerRefused::Invalid)?;
    if let Some(artisan_api::QuestionAnswer::Choices { ids }) = answer {
        let ids = ids.inline().ok_or(AnswerRefused::StoredChoices)?;
        metrics(conn, reference)?;
        validate_choices(conn, &reference.source.id, ids)?;
    }
    Ok(())
}

fn validate_choices(conn: &Connection, content: &ContentId, ids: &[String]) -> Result<()> {
    let check = |known| {
        if known {
            Ok(())
        } else {
            Err(AnswerRefused::UnknownChoice)
        }
    };
    if ids.len() < 8 {
        let step = "collection/key_exists.sql";
        let mut lookup = conn
            .prepare_cached(include_str!("sql/collection/key_exists.sql"))
            .at(step)?;
        for id in ids {
            check(
                lookup
                    .query_row(params![content.as_str(), id], |row| row.get(0))
                    .at(step)?,
            )?;
        }
    } else {
        let step = "collection/keys_exist.sql";
        let mut lookup = conn
            .prepare_cached(include_str!("sql/collection/keys_exist.sql"))
            .at(step)?;
        for batch in ids.chunks(artisan_api::COLLECTION_RANGE_ENTRIES as usize) {
            let keys = crate::read::to_body(&batch)?;
            check(
                lookup
                    .query_row(params![content.as_str(), keys], |row| row.get(0))
                    .at(step)?,
            )?;
        }
    }
    Ok(())
}

pub(crate) fn answer_text(
    conn: &Connection,
    question: &artisan_api::Question,
    answer: &artisan_api::QuestionAnswer,
) -> Result<String> {
    let artisan_api::Collection::Stored(reference) = &question.options else {
        return Ok(question
            .answer_text(answer)
            .map_err(AnswerRefused::Invalid)?);
    };
    let ids = match answer {
        artisan_api::QuestionAnswer::Choices { ids } => ids,
        artisan_api::QuestionAnswer::Text { text } => return Ok(text.clone()),
    };
    metrics(conn, reference)?;
    let loaded;
    let ids = match ids {
        artisan_api::Collection::Inline(ids) => ids.as_slice(),
        artisan_api::Collection::Stored(_) => {
            loaded = resolve::<String>(conn, ids)?;
            loaded.as_slice()
        }
    };
    let mut labels = String::new();
    let mut append = |index: u64, label: String, duplicate: bool| {
        if !labels.is_empty() {
            labels.push_str(", ");
        }
        labels.push_str(&label);
        if duplicate {
            written(write!(
                labels,
                " (option {} of {})",
                index + 1,
                reference.count
            ));
        }
        if labels.len() as u64 > MAX_COLLECTION_BYTES {
            return Err(ContentError::AnswerDisplayTooLarge);
        }
        Ok(())
    };
    let source = reference.source.id.as_str();
    if ids.len() < 8 {
        let step = "collection/record_by_key.sql";
        let mut option = conn
            .prepare_cached(include_str!("sql/collection/record_by_key.sql"))
            .at(step)?;
        for id in ids {
            let (index, label, duplicate) = option
                .query_row(params![source, id], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?))
                })
                .optional()
                .at(step)?
                .ok_or(AnswerRefused::UnknownChoice)?;
            append(index, label, duplicate)?;
        }
    } else {
        let step = "collection/records_by_key.sql";
        let mut options = conn
            .prepare_cached(include_str!("sql/collection/records_by_key.sql"))
            .at(step)?;
        for batch in ids.chunks(artisan_api::COLLECTION_RANGE_ENTRIES as usize) {
            let keys = crate::read::to_body(&batch)?;
            let mut rows = options.query(params![source, keys]).at(step)?;
            while let Some(row) = rows.next().at(step)? {
                let index = row
                    .get::<_, Option<u64>>(0)
                    .at(step)?
                    .ok_or(AnswerRefused::UnknownChoice)?;
                append(index, row.get(1).at(step)?, row.get(2).at(step)?)?;
            }
        }
    }
    Ok(labels)
}

pub(crate) fn append_display_answer(
    text: &mut String,
    count: u64,
    index: usize,
    answer: Option<&str>,
) -> Result<()> {
    if !text.is_empty() {
        text.push_str("\n\n");
    }
    if count > 1 {
        written(write!(text, "Question {}: ", index + 1));
    }
    text.push_str(answer.unwrap_or("You skipped this question."));
    if text.len() as u64 > MAX_COLLECTION_BYTES {
        return Err(ContentError::AnswerDisplayTooLarge);
    }
    Ok(())
}

pub(crate) fn derive_answer_text<'a>(
    conn: &Connection,
    kind: &'a mut artisan_api::ItemKind,
    old: Option<&artisan_api::ItemKind>,
) -> Result<Option<&'a mut artisan_api::TextContent>> {
    let artisan_api::ItemKind::Question {
        questions,
        answers: Some(answers),
        answer_text: display,
        ..
    } = kind
    else {
        return Ok(None);
    };
    if display.is_some() {
        return Ok(None);
    }
    if let Some(artisan_api::ItemKind::Question {
        questions: old_questions,
        answers: Some(old_answers),
        answer_text: Some(text),
        ..
    }) = old
        && *questions == *old_questions
        && *answers == *old_answers
    {
        return Ok(Some(display.insert(text.clone())));
    }
    if answers.len() != questions.len() {
        return Err(ContentError::SavedAnswerCount {
            questions: questions.len(),
            answers: answers.len(),
        });
    }
    let mut cached: Option<CollectionRange<Option<artisan_api::QuestionAnswer>>> = None;
    let mut text = String::new();
    visit_questions(conn, questions, |index, question| {
        let index64 = index as u64;
        let answer = match answers {
            artisan_api::Collection::Inline(answers) => &answers[index],
            artisan_api::Collection::Stored(reference) => {
                if cached
                    .as_ref()
                    .is_none_or(|page| index64 < page.start || index64 >= page.end)
                {
                    cached = Some(
                        read_range(
                            conn,
                            &reference.source.id,
                            CollectionQuery {
                                offset: index64,
                                limit: None,
                            },
                            BATCH_ENTRIES,
                        )?
                        .ok_or_else(|| missing(&reference.source.id))?,
                    );
                }
                let page = cached
                    .as_ref()
                    .expect("invariant: the saved answer page was just loaded");
                &page.records[to_usize(index64 - page.start)]
            }
        };
        let rendered = answer
            .as_ref()
            .map(|answer| answer_text(conn, question, answer))
            .transpose()?;
        append_display_answer(&mut text, questions.len(), index, rendered.as_deref())
    })?;
    Ok(Some(display.insert(text.into())))
}

#[derive(Default, Clone, Copy)]
pub(crate) struct Metrics {
    pub authored: u64,
    pub structural: u64,
}

fn metrics(conn: &Connection, reference: &CollectionRef) -> Result<Metrics> {
    with_metrics(conn, &reference.source, Some(reference.count), Ok)
}

pub(crate) fn source_metrics(conn: &Connection, source: &ContentRef) -> Result<Metrics> {
    with_metrics(conn, source, None, Ok)
}

fn with_metrics<T>(
    conn: &Connection,
    source: &ContentRef,
    expected_count: Option<u64>,
    read: impl FnOnce(Metrics) -> Result<T>,
) -> Result<T> {
    if !source.id.is_valid() {
        if expected_count.is_none() {
            conn.query_row(RECORD_COUNT, [source.id.as_str()], |row| {
                row.get::<_, u64>(0)
            })
            .optional()
            .at("collection/count.sql")?
            .ok_or_else(|| missing(&source.id))?;
        }
        return Err(ContentError::InvalidIdentity {
            content: source.id.clone(),
        });
    }
    let step = "collection/metrics.sql";
    let mut query = conn
        .prepare_cached(include_str!("sql/collection/metrics.sql"))
        .at(step)?;
    let mut rows = query.query([source.id.as_str()]).at(step)?;
    let row = rows.next().at(step)?.ok_or_else(|| missing(&source.id))?;
    let count: u64 = row.get(0).at(step)?;
    let bytes: u64 = row.get(1).at(step)?;
    let lines: u64 = row.get(2).at(step)?;
    let totals = Metrics {
        authored: row.get(3).at(step)?,
        structural: row.get(4).at(step)?,
    };
    if expected_count.is_some_and(|expected| expected != count)
        || source.bytes != bytes
        || source.lines != lines
    {
        return Err(ContentError::UnknownReference {
            content: source.id.clone(),
        });
    }
    read(totals)
}

fn dependency(text: &artisan_api::TextContent, ids: &mut BTreeSet<ContentId>) -> u64 {
    if let artisan_api::TextContent::Stored(source) = text {
        ids.insert(source.id.clone());
    }
    text.byte_len()
}

pub(crate) struct CheckedCollections<'c> {
    conn: crate::content::Stamped<'c>,
    sizes: HashMap<ContentRef, (u64, Metrics)>,
}

impl CheckedCollections<'_> {
    fn check(&mut self, reference: &CollectionRef) -> Result<Metrics> {
        if let Some(&(count, totals)) = self.sizes.get(&reference.source)
            && count == reference.count
        {
            return Ok(totals);
        }
        let totals = metrics(&self.conn, reference)?;
        if self.sizes.len() < 2 * forge_content::INLINE_COLLECTION_ENTRIES {
            self.sizes
                .insert(reference.source.clone(), (reference.count, totals));
        }
        Ok(totals)
    }

    pub(crate) fn totals(&self, source: &ContentRef) -> Result<Metrics> {
        match self.sizes.get(source) {
            Some(&(_, totals)) => Ok(totals),
            None => source_metrics(&self.conn, source),
        }
    }
}

fn normalize<T: Serialize>(
    checked: &mut CheckedCollections<'_>,
    collection: &mut artisan_api::Collection<T>,
    mut record_metrics: impl FnMut(
        &mut CheckedCollections<'_>,
        &mut T,
        &mut BTreeSet<ContentId>,
    ) -> Result<Metrics>,
) -> Result<Metrics> {
    let records = match collection {
        artisan_api::Collection::Inline(records) => records,
        artisan_api::Collection::Stored(reference) => return checked.check(reference),
    };
    let mut total = Metrics::default();
    let mut dependencies = BTreeSet::new();
    let mut encoded_bytes = 0u64;
    for record in records.iter_mut() {
        let record_total = record_metrics(checked, record, &mut dependencies)?;
        total.authored = total.authored.saturating_add(record_total.authored);
        total.structural = total.structural.saturating_add(record_total.structural);
        let encoded = encode(record)?;
        crate::content::validate_metadata(&crate::read::from_body(&encoded)?, "")?;
        encoded_bytes = encoded_bytes.saturating_add(encoded.len() as u64 + 1);
        let bytes = total
            .authored
            .saturating_add(total.structural)
            .saturating_add(encoded_bytes);
        if bytes > MAX_COLLECTION_BYTES {
            return Err(ContentError::CollectionTooLarge { bytes });
        }
    }
    if records.len() > forge_content::INLINE_COLLECTION_ENTRIES
        || encoded_bytes.saturating_add(1) > forge_content::INLINE_COLLECTION_BYTES as u64
    {
        let reference = store(
            &checked.conn,
            records,
            &dependencies,
            total.authored,
            total.structural,
        )?;
        total.structural = total.structural.saturating_add(reference.source.bytes);
        *collection = artisan_api::Collection::Stored(reference);
    }
    Ok(total)
}
fn normalize_options(
    checked: &mut CheckedCollections<'_>,
    options: &mut artisan_api::Collection<artisan_api::QuestionOption>,
) -> Result<Metrics> {
    normalize(checked, options, |_, option, ids| {
        Ok(Metrics {
            authored: option
                .description
                .as_ref()
                .map_or(0, |text| dependency(text, ids)),
            structural: 0,
        })
    })
}
pub(crate) fn normalize_item<'c>(
    conn: &crate::content::Stamped<'c>,
    kind: &mut artisan_api::ItemKind,
) -> Result<CheckedCollections<'c>> {
    use artisan_api::{ItemKind, ToolKind};
    let mut checked = CheckedCollections {
        conn: *conn,
        sizes: HashMap::new(),
    };
    match kind {
        ItemKind::Plan { steps, .. } => {
            normalize(&mut checked, steps, |_, step, ids| {
                Ok(Metrics {
                    authored: dependency(&step.text, ids),
                    structural: 0,
                })
            })?;
        }
        ItemKind::Tool {
            tool: ToolKind::Edit { changes },
            ..
        } => {
            normalize(&mut checked, changes, |_, change, ids| {
                Ok(Metrics {
                    authored: crate::content::stored_diff(change)
                        .map_or(0, |text| dependency(text, ids)),
                    structural: 0,
                })
            })?;
        }
        ItemKind::Question {
            questions, answers, ..
        } => {
            normalize(&mut checked, questions, |checked, question, ids| {
                let options = normalize_options(checked, &mut question.options)?;
                if let Some(reference) = question.options.stored() {
                    ids.insert(reference.source.id.clone());
                } else if let Some(options) = question.options.inline() {
                    for option in options {
                        if let Some(text) = &option.description {
                            dependency(text, ids);
                        }
                    }
                }
                Ok(Metrics {
                    authored: dependency(&question.text, ids).saturating_add(options.authored),
                    structural: options.structural,
                })
            })?;
            if let Some(answers) = answers {
                normalize(&mut checked, answers, |checked, answer, ids| match answer {
                    Some(artisan_api::QuestionAnswer::Choices { ids: choices }) => {
                        let totals = normalize(checked, choices, |_, _, _| Ok(Metrics::default()))?;
                        if let Some(reference) = choices.stored() {
                            ids.insert(reference.source.id.clone());
                        }
                        Ok(totals)
                    }
                    Some(artisan_api::QuestionAnswer::Text { text }) => Ok(Metrics {
                        authored: text.len() as u64,
                        structural: 0,
                    }),
                    None => Ok(Metrics::default()),
                })?;
            }
        }
        ItemKind::UserMessage { .. }
        | ItemKind::AssistantMessage { .. }
        | ItemKind::Tool { .. }
        | ItemKind::Agent { .. }
        | ItemKind::Image { .. }
        | ItemKind::Compaction { .. }
        | ItemKind::Notice { .. }
        | ItemKind::Error { .. } => {}
    }
    Ok(checked)
}

fn visit_pages<T: DeserializeOwned>(
    conn: &Connection,
    reference: &CollectionRef,
    limit: u32,
    mut visit: impl FnMut(Vec<T>) -> Result<ControlFlow<()>>,
) -> Result<()> {
    with_metrics(conn, &reference.source, Some(reference.count), |_| {
        let mut offset = 0;
        while offset < reference.count {
            let records = page(conn, reference, offset, limit)?;
            offset += records.len() as u64;
            if visit(records)?.is_break() {
                break;
            }
        }
        Ok(())
    })
}

pub(crate) fn resolve<T: DeserializeOwned>(
    conn: &Connection,
    collection: &artisan_api::Collection<T>,
) -> Result<Vec<T>> {
    let reference = collection
        .stored()
        .expect("invariant: only stored collections are resolved");
    let mut records = Vec::new();
    visit_pages(conn, reference, BATCH_ENTRIES, |page: Vec<T>| {
        if records.is_empty() {
            records = page;
        } else {
            records.extend(page);
        }
        Ok(ControlFlow::Continue(()))
    })?;
    Ok(records)
}

pub(crate) fn visit_until<T: DeserializeOwned>(
    conn: &Connection,
    collection: &artisan_api::Collection<T>,
    mut visit: impl FnMut(&T) -> Result<ControlFlow<()>>,
) -> Result<()> {
    match collection {
        artisan_api::Collection::Inline(records) => {
            for record in records {
                if visit(record)?.is_break() {
                    return Ok(());
                }
            }
        }
        artisan_api::Collection::Stored(reference) => {
            visit_pages(
                conn,
                reference,
                artisan_api::COLLECTION_RANGE_ENTRIES,
                |records: Vec<T>| {
                    for record in &records {
                        if visit(record)?.is_break() {
                            return Ok(ControlFlow::Break(()));
                        }
                    }
                    Ok(ControlFlow::Continue(()))
                },
            )?;
        }
    }
    Ok(())
}

fn visit_questions(
    conn: &Connection,
    questions: &artisan_api::Collection<artisan_api::Question>,
    mut visit: impl FnMut(usize, &artisan_api::Question) -> Result<()>,
) -> Result<()> {
    let mut index = 0;
    visit_until(conn, questions, |question| {
        visit(index, question)?;
        index += 1;
        Ok(ControlFlow::Continue(()))
    })
}
fn visit_validated_answers(
    conn: &Connection,
    questions: &artisan_api::Collection<artisan_api::Question>,
    answers: &[Option<artisan_api::QuestionAnswer>],
    mut visit: impl FnMut(usize, &artisan_api::Question),
) -> Result<()> {
    if questions.len() != answers.len() as u64 {
        return Err(AnswerRefused::CountMismatch.into());
    }
    visit_questions(conn, questions, |index, question| {
        validate_answer(conn, question, answers[index].as_ref())?;
        visit(index, question);
        Ok(())
    })
}

pub(crate) fn validate_answers(
    conn: &Connection,
    questions: &artisan_api::Collection<artisan_api::Question>,
    answers: &[Option<artisan_api::QuestionAnswer>],
) -> Result<()> {
    visit_validated_answers(conn, questions, answers, |_, _| {})
}

pub(crate) fn render_answers(
    conn: &Connection,
    questions: &artisan_api::Collection<artisan_api::Question>,
    answers: &[Option<artisan_api::QuestionAnswer>],
    mut render: impl FnMut(usize, &artisan_api::Question) -> Result<()>,
) -> Result<()> {
    if questions.inline().is_some() {
        validate_answers(conn, questions, answers)?;
        return visit_questions(conn, questions, render);
    }
    let mut rendered = Ok(());
    visit_validated_answers(conn, questions, answers, |index, question| {
        if rendered.is_ok() {
            rendered = render(index, question);
        }
    })?;
    rendered
}

pub(crate) fn answers_equal(
    conn: &Connection,
    saved: Option<&artisan_api::Collection<Option<artisan_api::QuestionAnswer>>>,
    answers: &[Option<artisan_api::QuestionAnswer>],
) -> Result<bool> {
    let Some(saved) = saved else { return Ok(false) };
    if saved.len() != answers.len() as u64 {
        return Ok(false);
    }
    let mut submitted = answers.iter();
    let mut equal = true;
    visit_until(conn, saved, |answer| {
        let current = submitted
            .next()
            .expect("invariant: saved and submitted answer counts match");
        if let Some(artisan_api::QuestionAnswer::Choices { ids }) = answer
            && ids.stored().is_some()
        {
            let choices = match current {
                Some(artisan_api::QuestionAnswer::Choices { ids }) => ids.inline(),
                Some(artisan_api::QuestionAnswer::Text { .. }) | None => None,
            };
            equal &= choices.is_some_and(|choices| choices.len() as u64 == ids.len());
            let mut selected = choices.into_iter().flatten();
            visit_until(conn, ids, |id| {
                equal &= selected.next() == Some(id);
                Ok(ControlFlow::Continue(()))
            })?;
        } else {
            equal &= current == answer;
        }
        Ok(ControlFlow::Continue(()))
    })?;
    Ok(equal)
}

pub(crate) fn hydrate_item(conn: &Connection, kind: &mut artisan_api::ItemKind) -> Result<()> {
    use artisan_api::{Collection, ItemKind, ToolKind};
    fn hydrate<T: DeserializeOwned>(conn: &Connection, value: &mut Collection<T>) -> Result<()> {
        if let Collection::Stored(_) = value {
            *value = Collection::Inline(resolve(conn, value)?);
        }
        Ok(())
    }
    match kind {
        ItemKind::Plan { steps, .. } => hydrate(conn, steps)?,
        ItemKind::Tool {
            tool: ToolKind::Edit { changes },
            ..
        } => hydrate(conn, changes)?,
        ItemKind::Question {
            questions, answers, ..
        } => {
            hydrate(conn, questions)?;
            let Collection::Inline(questions) = questions else {
                unreachable!("successful hydration produces inline records")
            };
            for question in questions {
                hydrate(conn, &mut question.options)?;
            }
            if let Some(answers) = answers {
                hydrate(conn, answers)?;
                let Collection::Inline(answers) = answers else {
                    unreachable!("successful hydration produces inline records")
                };
                for answer in answers.iter_mut().flatten() {
                    if let artisan_api::QuestionAnswer::Choices { ids } = answer {
                        hydrate(conn, ids)?;
                    }
                }
            }
        }
        ItemKind::UserMessage { .. }
        | ItemKind::AssistantMessage { .. }
        | ItemKind::Tool { .. }
        | ItemKind::Agent { .. }
        | ItemKind::Image { .. }
        | ItemKind::Compaction { .. }
        | ItemKind::Notice { .. }
        | ItemKind::Error { .. } => {}
    }
    Ok(())
}

#[cfg(test)]
#[path = "../tests/collection/unit.rs"]
mod tests;
