use crate::RecallIndex;
use crate::Store;
use crate::error::AtStep as _;
use crate::error::{StorageError, operation_error};
use artisan_api::folded::{self, Folded};
use artisan_api::{
    ItemId, ProjectId, SearchCoverage, Seq, TextHit, TextSearchPage, TextSearchQuery, ThreadId,
    Timestamp,
};
use rusqlite::Connection;
use std::collections::HashMap;
use std::ops::Range;

type Result<T, E = StorageError> = std::result::Result<T, E>;

operation_error!(TextSearchError(StorageError), "search message text for a {query_chars}-character query", query_chars: usize);

const TRIGRAM_CHARS: usize = 3;
const DEFAULT_HITS: u32 = 30;
const MAX_HITS: u32 = 100;
const HITS_PER_THREAD: usize = 3;
const SNIPPET_BEFORE: usize = 24;
const SNIPPET_CHARS: usize = 120;

fn snippet(text: &str, start: usize, end: usize) -> (String, (u32, u32)) {
    let (before, rest) = text.split_at(start);
    let (matched, after) = rest.split_at(end - start);
    let context = SNIPPET_CHARS - matched.chars().take(SNIPPET_CHARS).count();
    let line_start = before.rfind('\n').map_or(0, |at| at + 1);
    let line_end = after.find('\n').map_or(text.len(), |at| end + at);
    let (_, lead_in) = before.split_at(line_start);
    let from = lead_in
        .char_indices()
        .rev()
        .take(context.min(SNIPPET_BEFORE))
        .last()
        .map_or(start, |(at, _)| line_start + at);
    let lead = if from > line_start { "…" } else { "" };
    let (_, shown) = text.split_at(line_end).0.split_at(from);
    let (body, tail) = match shown.char_indices().nth(SNIPPET_CHARS) {
        Some((at, _)) => (shown.split_at(at).0, "…"),
        None => (shown, ""),
    };
    let shown_end = (end - from).min(body.len());
    let narrow = |value: usize| u32::try_from(value).unwrap_or(u32::MAX);
    (
        [lead, body, tail].concat(),
        (
            narrow(lead.len() + start - from),
            narrow(lead.len() + shown_end),
        ),
    )
}

fn indexed_phrase(wanted: &str) -> Option<String> {
    (wanted.chars().count() >= TRIGRAM_CHARS && !wanted.contains('\0'))
        .then(|| format!("folded : \"{}\"", wanted.replace('"', "\"\"")))
}

fn original_match(text: &str, wanted: &str, at: usize) -> Option<Range<usize>> {
    let end = at + wanted.len();
    if text.get(..end).is_some_and(str::is_ascii)
        && text.as_bytes().get(end).is_none_or(u8::is_ascii)
        && text
            .get(at..end)
            .is_some_and(|hit| hit.eq_ignore_ascii_case(wanted))
    {
        return Some(at..end);
    }
    Folded::new(text).find(wanted)
}

pub(crate) fn text_hits(conn: &Connection, query: &TextSearchQuery) -> Result<Vec<TextHit>> {
    let wanted = folded::needle(query.query.trim());
    if wanted.is_empty() {
        return Ok(Vec::new());
    }
    let limit = query.limit.unwrap_or(DEFAULT_HITS).clamp(1, MAX_HITS) as usize;
    let candidate = memchr::memmem::Finder::new(wanted.as_bytes());
    let phrase = indexed_phrase(&wanted);
    let (step, mut rows) = match &phrase {
        Some(_) => (
            "search/messages_indexed.sql",
            conn.prepare_cached(include_str!("sql/search/messages_indexed.sql"))
                .at("search/messages_indexed.sql")?,
        ),
        None => (
            "search/messages_scan.sql",
            conn.prepare_cached(include_str!("sql/search/messages_scan.sql"))
                .at("search/messages_scan.sql")?,
        ),
    };
    let mut per_thread: HashMap<ThreadId, usize> = HashMap::new();
    let mut hits = Vec::new();
    let mut scan = rows.query(rusqlite::params_from_iter(phrase)).at(step)?;
    while let Some(row) = scan.next().at(step)? {
        let thread_id = row
            .get_ref(0)
            .at(step)?
            .as_str()
            .map_err(rusqlite::Error::from)
            .at(step)?;
        if per_thread.get(thread_id).copied().unwrap_or(0) >= HITS_PER_THREAD {
            continue;
        }
        let folded = row
            .get_ref(7)
            .at(step)?
            .as_bytes()
            .map_err(rusqlite::Error::from)
            .at(step)?;
        let Some(at) = candidate.find(folded) else {
            continue;
        };
        let text = row
            .get_ref(6)
            .at(step)?
            .as_str()
            .map_err(rusqlite::Error::from)
            .at(step)?;
        let Some(Range { start, end }) = original_match(text, &wanted, at) else {
            continue;
        };
        let (snippet, matched) = snippet(text, start, end);
        let narrow = |value: usize| u32::try_from(value).unwrap_or(u32::MAX);
        let length = narrow(text.len());
        let thread_id = ThreadId::from(thread_id);
        *per_thread.entry(thread_id.clone()).or_default() += 1;
        hits.push(TextHit {
            thread_title: row.get(4).at(step)?,
            project_id: ProjectId::from(row.get::<_, String>(5).at(step)?),
            thread_id,
            item_id: ItemId::from(row.get::<_, String>(1).at(step)?),
            position: row.get::<_, Seq>(3).at(step)?,
            created_at: row.get::<_, Timestamp>(2).at(step)?,
            snippet,
            matched,
            offset: (narrow(start), narrow(end)),
            length,
        });
        if hits.len() >= limit {
            break;
        }
    }
    Ok(hits)
}

impl Store {
    pub async fn text_search(
        &self,
        query: TextSearchQuery,
    ) -> Result<TextSearchPage, TextSearchError> {
        let index = *self.recall_index().borrow();
        let coverage = match index {
            RecallIndex::Built => SearchCoverage::Complete,
            RecallIndex::Building => SearchCoverage::Indexing,
            RecallIndex::Incomplete => SearchCoverage::Incomplete,
        };
        let query_chars = query.query.chars().count();
        self.scan(move |conn| text_hits(conn, &query))
            .await
            .map(|hits| TextSearchPage { hits, coverage })
            .map_err(|cause| TextSearchError {
                query_chars,
                cause: Box::new(cause),
            })
    }
}
