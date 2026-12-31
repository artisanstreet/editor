use crate::Store;
use crate::content::ContentError;
use crate::error::AtStep as _;
use crate::item_row::Origin;
use artisan_api::{
    ContentQuery, EngineId, FileOp, Item, ItemId, ItemKind, ProjectId, Status, TextContent,
    ThreadId, Timestamp, ToolKind,
};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::VecDeque;
use std::ops::ControlFlow;
use std::ops::Range;

pub(crate) mod build;
mod rank;

pub(crate) use build::{Builder, INDEX_VERSION, IndexState, index_state, prepare_index};
pub use build::{Pacing, PrepareIndexError, RecallIndex, RetryPace};
use rank::{Position, Statistics};

type Result<T, E = ContentError> = std::result::Result<T, E>;

#[derive(Debug, thiserror::Error)]
pub enum GrepFailure {
    #[error("That pattern doesn't compile")]
    Pattern(#[source] regex::Error),
    #[error(transparent)]
    Content(#[from] ContentError),
}

#[derive(Debug, thiserror::Error)]
pub enum SearchFailure {
    #[error("The cursor {cursor} belongs to another query; search again without a cursor")]
    CursorOfAnotherQuery { cursor: SearchCursor },
    #[error(transparent)]
    Content(#[from] ContentError),
}

impl From<crate::StorageError> for SearchFailure {
    fn from(error: crate::StorageError) -> Self {
        Self::Content(error.into())
    }
}

crate::error::operation_error!(RecallSearchError(SearchFailure), "search recall for a {query_chars}-character query", query_chars: usize);
crate::error::operation_error!(RecallGrepError(GrepFailure), "grep recall for a {pattern_chars}-character pattern", pattern_chars: usize);
crate::error::operation_error!(RecallTouchingError(ContentError), "find the items touching {path:?}", path: String);

impl From<crate::StorageError> for GrepFailure {
    fn from(error: crate::StorageError) -> Self {
        Self::Content(error.into())
    }
}

const FIELD_BYTES: usize = 64 * 1024;
const FIELD_RANGE: u32 = 64 * 1024;
const GREP_SCAN_ROWS: usize = 20_000;
const PREVIEW_CHARS: usize = 400;
const PREVIEW_LEAD: usize = 100;

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Searchable {
    text: String,
    output: String,
    paths: String,
}

impl Searchable {
    const fn is_empty(&self) -> bool {
        self.text.is_empty() && self.output.is_empty() && self.paths.is_empty()
    }
}

fn full(field: &str) -> ControlFlow<()> {
    if field.len() >= FIELD_BYTES {
        ControlFlow::Break(())
    } else {
        ControlFlow::Continue(())
    }
}

fn push(field: &mut String, text: &str) {
    let text = text.trim();
    if text.is_empty() || field.len() >= FIELD_BYTES {
        return;
    }
    if !field.is_empty() {
        field.push('\n');
    }
    let (kept, _) = text.split_at(text.floor_char_boundary(FIELD_BYTES - field.len()));
    field.push_str(kept);
}

fn text_of<'a>(conn: &Connection, text: &'a TextContent) -> Result<Cow<'a, str>> {
    match text {
        TextContent::Inline(text) => Ok(Cow::Borrowed(text)),
        TextContent::Stored(source) => Ok(Cow::Owned(
            crate::content::range(
                conn,
                &source.id,
                &ContentQuery {
                    offset: 0,
                    limit: Some(FIELD_RANGE),
                },
            )?
            .map_or_default(|range| range.text),
        )),
    }
}

fn searchable(conn: &Connection, item: &Item) -> Result<Searchable> {
    let mut found = Searchable::default();
    if artisan_call(item) {
        return Ok(found);
    }
    let text = &mut found.text;
    match &item.kind {
        ItemKind::UserMessage { text: body, .. }
        | ItemKind::AssistantMessage { text: body, .. } => {
            push(text, &text_of(conn, body)?);
        }
        ItemKind::Tool {
            tool,
            title,
            output,
            exit_code,
            ..
        } => {
            push(text, title.as_deref().unwrap_or_default());
            push_tool(conn, item, tool, text, &mut found.paths)?;
            if let Some(output) = output.as_ref().filter(|_| item.status.is_terminal()) {
                let output = text_of(conn, output.text.require_full(&item.id)?)?;
                if exit_code.is_some_and(|code| code != 0) || item.status == Status::Failed {
                    push(text, &output);
                }
                push(&mut found.output, &output);
            }
        }
        ItemKind::Agent {
            label,
            description,
            prompt,
            result,
            ..
        } => {
            push(text, label.as_deref().unwrap_or_default());
            push(text, &text_of(conn, description)?);
            if let Some(prompt) = prompt {
                push(text, &text_of(conn, prompt)?);
            }
            if let Some(result) = result {
                push(text, &text_of(conn, result)?);
            }
        }
        ItemKind::Question {
            questions,
            answer_text,
            ..
        } => {
            crate::collection::visit_until(conn, questions, |question| {
                push(text, &text_of(conn, &question.text)?);
                Ok(full(text))
            })?;
            if let Some(answer) = answer_text {
                push(text, &text_of(conn, answer)?);
            }
        }
        ItemKind::Plan {
            steps, proposal, ..
        } => {
            if let Some(proposal) = proposal {
                push(text, &text_of(conn, proposal)?);
            }
            crate::collection::visit_until(conn, steps, |step| {
                push(text, &text_of(conn, &step.text)?);
                Ok(full(text))
            })?;
        }
        ItemKind::Image { caption, .. } => {
            if let Some(caption) = caption {
                push(text, &text_of(conn, caption)?);
            }
        }
        ItemKind::Notice { text: body, .. } => push(text, &text_of(conn, body)?),
        ItemKind::Error { message, .. } => push(text, &text_of(conn, message)?),
        ItemKind::Compaction { summary, .. } => {
            if let Some(summary) = summary {
                push(text, &text_of(conn, summary)?);
            }
        }
    }
    Ok(found)
}

fn push_tool(
    conn: &Connection,
    item: &Item,
    tool: &ToolKind,
    text: &mut String,
    paths: &mut String,
) -> Result<()> {
    match tool {
        ToolKind::AgentMessage { text: body, .. } => push(text, &text_of(conn, body)?),
        ToolKind::Agents { .. } => {}
        ToolKind::Shell { command, .. } => {
            push(text, &text_of(conn, command.require_full(&item.id)?)?);
        }
        ToolKind::Read { path, .. } | ToolKind::ViewImage { path } => {
            push(paths, &format!("read\t{path}"));
        }
        ToolKind::Edit { changes } => {
            crate::collection::visit_until(conn, changes, |change| {
                let op = match change.op {
                    FileOp::Add => "create",
                    FileOp::Delete => "delete",
                    FileOp::Modify | FileOp::Move { .. } => "edit",
                };
                push(paths, &format!("{op}\t{}", change.path));
                Ok(full(paths))
            })?;
        }
        ToolKind::Search { pattern, path, .. } => {
            push(text, pattern);
            if let Some(path) = path {
                push(paths, &format!("search\t{path}"));
            }
        }
        ToolKind::WebFetch { url } => push(text, url),
        ToolKind::WebSearch { query } => push(text, query),
        ToolKind::Mcp {
            server,
            tool,
            input,
        } => {
            push(text, &format!("{server} {tool}"));
            if let Some(input) = input {
                push(text, &text_of(conn, input.require_full(&item.id)?)?);
            }
        }
        ToolKind::Workflow { name, input, .. } => {
            push(text, name.as_deref().unwrap_or("Workflow"));
            if let Some(input) = input {
                push(text, &text_of(conn, input.require_full(&item.id)?)?);
            }
        }
        ToolKind::Other { name, input } => {
            push(text, name);
            if let Some(input) = input {
                push(text, &text_of(conn, input.require_full(&item.id)?)?);
            }
        }
    }
    Ok(())
}

fn artisan_call(item: &Item) -> bool {
    matches!(&item.kind, ItemKind::Tool { tool: ToolKind::Mcp { server, .. }, .. } if server == "artisan")
}

struct Row {
    kind: RecallKind,
    text: String,
    paths: String,
    folded: String,
}

impl Row {
    fn new(kind: RecallKind, text: String, paths: String) -> Self {
        let folded = if kind.is_message() {
            artisan_api::folded::text(&text)
        } else {
            String::new()
        };
        Self {
            kind,
            text,
            paths,
            folded,
        }
    }

    fn terms(&self) -> (&str, &str) {
        (&self.text, &self.paths)
    }
}

enum Saved {
    Missing,
    Unchanged,
    Changed(Row),
}

fn saved(conn: &Connection, rowid: i64, kind: RecallKind, next: &Searchable) -> Result<Saved> {
    let step = "recall/indexed.sql";
    let mut query = conn
        .prepare_cached(include_str!("sql/recall/indexed.sql"))
        .at(step)?;
    let mut rows = query.query([rowid]).at(step)?;
    let Some(row) = rows.next().at(step)? else {
        return Ok(Saved::Missing);
    };
    let field = |column: usize| -> rusqlite::Result<&str> { Ok(row.get_ref(column)?.as_str()?) };
    let previous = row.get::<_, RecallKind>(0).at(step)?;
    let text = field(1).at(step)?;
    let output = field(2).at(step)?;
    let paths = field(3).at(step)?;
    let folded = field(4).at(step)?;
    if previous == kind && text == next.text && output == next.output && paths == next.paths {
        return Ok(Saved::Unchanged);
    }
    Ok(Saved::Changed(Row {
        kind: previous,
        text: text.to_owned(),
        paths: paths.to_owned(),
        folded: folded.to_owned(),
    }))
}

pub(crate) fn index(conn: &Connection, item: &Item, rowid: i64, origin: Origin) -> Result<()> {
    let kind = RecallKind::of(&item.kind);
    let searchable = searchable(conn, item)?;
    let before = match origin {
        Origin::Inserted => Saved::Missing,
        Origin::Existing => saved(conn, rowid, kind, &searchable)?,
    };
    let old = match before {
        Saved::Missing => None,
        Saved::Unchanged => return Ok(()),
        Saved::Changed(row) => Some(row),
    };
    let new = (!searchable.is_empty()).then(|| Row::new(kind, searchable.text, searchable.paths));
    let terms_changed = old.as_ref().map(Row::terms) != new.as_ref().map(Row::terms);
    let folded_changed = old.as_ref().map(|old| &old.folded) != new.as_ref().map(|new| &new.folded);
    if let Some(old) = &old {
        if terms_changed {
            conn.prepare_cached(include_str!("sql/recall/unindex.sql"))
                .at("recall/unindex.sql")?
                .execute(params![rowid, old.text, old.paths])
                .at("recall/unindex.sql")?;
        }
        if folded_changed {
            conn.prepare_cached(include_str!("sql/search/unindex.sql"))
                .at("search/unindex.sql")?
                .execute(params![rowid, old.folded])
                .at("search/unindex.sql")?;
        }
    }
    save_row(
        conn,
        rowid,
        item,
        old.as_ref(),
        new.as_ref().map(|row| (row, searchable.output.as_str())),
    )?;
    if let Some(new) = &new {
        if terms_changed {
            conn.prepare_cached(include_str!("sql/recall/index.sql"))
                .at("recall/index.sql")?
                .execute(params![rowid, new.text, new.paths])
                .at("recall/index.sql")?;
        }
        if folded_changed {
            conn.prepare_cached(include_str!("sql/search/index.sql"))
                .at("search/index.sql")?
                .execute(params![rowid, new.folded])
                .at("search/index.sql")?;
        }
    }
    Ok(())
}

fn save_row(
    conn: &Connection,
    rowid: i64,
    item: &Item,
    old: Option<&Row>,
    new: Option<(&Row, &str)>,
) -> Result<()> {
    match (old, new) {
        (None, None) => {}
        (Some(_), None) => {
            conn.prepare_cached(include_str!("sql/recall/delete_text.sql"))
                .at("recall/delete_text.sql")?
                .execute([rowid])
                .at("recall/delete_text.sql")?;
        }
        (None, Some((new, output))) => {
            conn.prepare_cached(include_str!("sql/recall/insert_text.sql"))
                .at("recall/insert_text.sql")?
                .execute(params![
                    rowid,
                    item.thread_id.as_str(),
                    item.id.as_str(),
                    new.kind.name(),
                    item.created_at,
                    new.text,
                    output,
                    new.paths,
                    new.folded,
                ])
                .at("recall/insert_text.sql")?;
        }
        (Some(old), Some((new, output))) if old.kind == new.kind && old.terms() == new.terms() => {
            conn.prepare_cached(include_str!("sql/recall/update_output.sql"))
                .at("recall/update_output.sql")?
                .execute(params![rowid, output])
                .at("recall/update_output.sql")?;
        }
        (Some(_), Some((new, output))) => {
            conn.prepare_cached(include_str!("sql/recall/update_text.sql"))
                .at("recall/update_text.sql")?
                .execute(params![
                    rowid,
                    new.kind.name(),
                    new.text,
                    output,
                    new.paths,
                    new.folded,
                ])
                .at("recall/update_text.sql")?;
        }
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecallKind {
    User,
    Assistant,
    Tool,
    Agent,
    Question,
    Plan,
    Image,
    Compaction,
    Notice,
    Error,
}

impl RecallKind {
    const fn of(kind: &ItemKind) -> Self {
        match kind {
            ItemKind::UserMessage { .. } => Self::User,
            ItemKind::AssistantMessage { .. } => Self::Assistant,
            ItemKind::Tool { .. } => Self::Tool,
            ItemKind::Agent { .. } => Self::Agent,
            ItemKind::Question { .. } => Self::Question,
            ItemKind::Plan { .. } => Self::Plan,
            ItemKind::Image { .. } => Self::Image,
            ItemKind::Compaction { .. } => Self::Compaction,
            ItemKind::Notice { .. } => Self::Notice,
            ItemKind::Error { .. } => Self::Error,
        }
    }

    const fn name(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Assistant => "assistant",
            Self::Tool => "tool",
            Self::Agent => "agent",
            Self::Question => "question",
            Self::Plan => "plan",
            Self::Image => "image",
            Self::Compaction => "compaction",
            Self::Notice => "notice",
            Self::Error => "error",
        }
    }

    const fn is_message(self) -> bool {
        match self {
            Self::User | Self::Assistant => true,
            Self::Tool
            | Self::Agent
            | Self::Question
            | Self::Plan
            | Self::Image
            | Self::Compaction
            | Self::Notice
            | Self::Error => false,
        }
    }

    const ALL: [Self; 10] = [
        Self::User,
        Self::Assistant,
        Self::Tool,
        Self::Agent,
        Self::Question,
        Self::Plan,
        Self::Image,
        Self::Compaction,
        Self::Notice,
        Self::Error,
    ];
}

impl rusqlite::types::FromSql for RecallKind {
    fn column_result(value: rusqlite::types::ValueRef<'_>) -> rusqlite::types::FromSqlResult<Self> {
        let name = value.as_str()?;
        Self::ALL
            .into_iter()
            .find(|kind| kind.name() == name)
            .ok_or_else(|| {
                rusqlite::types::FromSqlError::Other(format!("unknown recall kind {name:?}").into())
            })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecallScope {
    pub thread: Option<ThreadId>,
    pub project: Option<ProjectId>,
    pub engine: Option<EngineId>,
    #[serde(default)]
    pub kinds: Vec<RecallKind>,
    pub since: Option<Timestamp>,
    pub until: Option<Timestamp>,
    #[serde(default)]
    pub skip_archived: bool,
}

impl RecallScope {
    fn sql(&self, first: usize) -> (String, Vec<rusqlite::types::Value>) {
        use rusqlite::types::Value;
        let mut clauses = Vec::new();
        let mut values: Vec<Value> = Vec::new();
        let mut add = |clause: &str, value: Value| {
            clauses.push(
                clause
                    .trim_end()
                    .replace('?', &format!("?{}", first + values.len())),
            );
            values.push(value);
        };
        if let Some(thread) = &self.thread {
            add(
                include_str!("sql/recall/scope/thread.sql"),
                Value::Text(thread.as_str().to_owned()),
            );
        }
        if let Some(project) = &self.project {
            add(
                include_str!("sql/recall/scope/project.sql"),
                Value::Text(project.as_str().to_owned()),
            );
        }
        if let Some(engine) = self.engine {
            add(
                include_str!("sql/recall/scope/engine.sql"),
                Value::Text(engine.as_str().to_owned()),
            );
        }
        if let Some(since) = self.since {
            add(
                include_str!("sql/recall/scope/since.sql"),
                Value::Integer(since),
            );
        }
        if let Some(until) = self.until {
            add(
                include_str!("sql/recall/scope/until.sql"),
                Value::Integer(until),
            );
        }
        if !self.kinds.is_empty() {
            let list =
                serde_json::to_string(&self.kinds).expect("invariant: kind names always encode");
            add(
                include_str!("sql/recall/scope/kinds.sql"),
                Value::Text(list),
            );
        }
        if self.skip_archived {
            clauses.push(
                include_str!("sql/recall/scope/unarchived.sql")
                    .trim_end()
                    .to_owned(),
            );
        }
        let sql = if clauses.is_empty() {
            String::new()
        } else {
            format!(" AND {}", clauses.join(" AND "))
        };
        (sql, values)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchHit {
    pub thread_id: ThreadId,
    pub thread_title: Option<String>,
    pub item_id: ItemId,
    pub kind: RecallKind,
    pub created_at: Timestamp,
    pub snippet: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(into = "String", try_from = "String")]
pub enum SearchCursor {
    Text(TextCursor),
    OutputBefore { row: i64 },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TextCursor {
    Ranked {
        after: Position,
        statistics: Statistics,
    },
    Before {
        row: i64,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum SearchCursorError {
    #[error("{cursor:?} is not a search cursor from a previous page")]
    Shape { cursor: String },
    #[error("search cursor {cursor:?} has a row or count that is not a number")]
    Number {
        cursor: String,
        #[source]
        cause: std::num::ParseIntError,
    },
    #[error("search cursor {cursor:?} has a score that is not a number")]
    Score {
        cursor: String,
        #[source]
        cause: std::num::ParseFloatError,
    },
}

impl std::fmt::Display for SearchCursor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Text(TextCursor::Ranked {
                after:
                    Position {
                        whole_query,
                        score,
                        row,
                    },
                statistics,
            }) => {
                let matched = if *whole_query { "query" } else { "words" };
                write!(f, "ranked:{matched}:{score:e}:{row}:{statistics}")
            }
            Self::Text(TextCursor::Before { row }) => write!(f, "text-before:{row}"),
            Self::OutputBefore { row } => write!(f, "output-before:{row}"),
        }
    }
}

impl std::str::FromStr for SearchCursor {
    type Err = SearchCursorError;

    fn from_str(cursor: &str) -> Result<Self, Self::Err> {
        let refused = || SearchCursorError::Shape {
            cursor: cursor.to_owned(),
        };
        let number = |cause| SearchCursorError::Number {
            cursor: cursor.to_owned(),
            cause,
        };
        let parts: Vec<&str> = cursor.split(':').collect();
        match parts.as_slice() {
            ["ranked", matched, score, row, rows, tokens, words @ ..] if !words.is_empty() => {
                let whole_query = match *matched {
                    "query" => true,
                    "words" => false,
                    _ => return Err(refused()),
                };
                let score: f64 = score.parse().map_err(|cause| SearchCursorError::Score {
                    cursor: cursor.to_owned(),
                    cause,
                })?;
                if !score.is_finite() {
                    return Err(refused());
                }
                let rows_with_word = words
                    .iter()
                    .map(|rows| rows.parse())
                    .collect::<Result<Vec<u64>, _>>()
                    .map_err(number)?;
                Ok(Self::Text(TextCursor::Ranked {
                    after: Position {
                        whole_query,
                        score,
                        row: row.parse().map_err(number)?,
                    },
                    statistics: Statistics::new(
                        rows.parse().map_err(number)?,
                        tokens.parse().map_err(number)?,
                        rows_with_word,
                    )
                    .ok_or_else(refused)?,
                }))
            }
            ["text-before", row] => Ok(Self::Text(TextCursor::Before {
                row: row.parse().map_err(number)?,
            })),
            ["output-before", row] => Ok(Self::OutputBefore {
                row: row.parse().map_err(number)?,
            }),
            _ => Err(refused()),
        }
    }
}

impl From<SearchCursor> for String {
    fn from(cursor: SearchCursor) -> Self {
        cursor.to_string()
    }
}

impl TryFrom<String> for SearchCursor {
    type Error = SearchCursorError;

    fn try_from(cursor: String) -> Result<Self, Self::Error> {
        cursor.parse()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchPage {
    pub hits: Vec<SearchHit>,
    pub next: Option<SearchCursor>,
}

fn indexed_words(query: &str) -> Vec<&str> {
    query
        .split_whitespace()
        .filter(|word| word.chars().count() >= 3)
        .collect()
}

fn phrase(word: &str) -> String {
    format!("\"{}\"", word.replace('"', "\"\""))
}

fn fts_query(query: &str) -> Option<String> {
    let words: Vec<String> = indexed_words(query).into_iter().map(phrase).collect();
    (!words.is_empty()).then(|| words.join(" AND "))
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GrepMatch {
    pub thread_id: ThreadId,
    pub thread_title: Option<String>,
    pub item_id: ItemId,
    pub kind: RecallKind,
    pub created_at: Timestamp,
    pub field: GrepField,
    pub line: u32,
    pub before: Vec<String>,
    pub text: String,
    pub after: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GrepField {
    Text,
    Output,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(into = "String", try_from = "String")]
pub enum GrepCursor {
    Before {
        row: i64,
    },
    At {
        row: i64,
        field: GrepField,
        line: u32,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum GrepCursorError {
    #[error("{cursor:?} is not a grep cursor from a previous page")]
    Shape { cursor: String },
    #[error("grep cursor {cursor:?} has no row or line number")]
    Number {
        cursor: String,
        #[source]
        cause: std::num::ParseIntError,
    },
    #[error("grep cursor {cursor:?} points before the first row")]
    Row { cursor: String },
}

impl GrepCursor {
    const fn last_row(self) -> i64 {
        match self {
            Self::Before { row } => row.saturating_sub(1),
            Self::At { row, .. } => row,
        }
    }

    fn skips(self, row: i64, field: GrepField, line: u32) -> bool {
        match self {
            Self::Before { .. } => false,
            Self::At {
                row: at,
                field: from,
                line: first,
            } => row == at && field.cmp(&from).then(line.cmp(&first)).is_lt(),
        }
    }
}

impl std::fmt::Display for GrepCursor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Before { row } => write!(f, "{row}"),
            Self::At {
                row,
                field: GrepField::Text,
                line,
            } => write!(f, "{row}:text:{line}"),
            Self::At {
                row,
                field: GrepField::Output,
                line,
            } => write!(f, "{row}:output:{line}"),
        }
    }
}

impl std::str::FromStr for GrepCursor {
    type Err = GrepCursorError;

    fn from_str(cursor: &str) -> Result<Self, Self::Err> {
        let refused = || GrepCursorError::Shape {
            cursor: cursor.to_owned(),
        };
        let number = |cause| GrepCursorError::Number {
            cursor: cursor.to_owned(),
            cause,
        };
        let mut parts = cursor.split(':');
        let row = parts.next().ok_or_else(refused)?.parse().map_err(number)?;
        match (parts.next(), parts.next(), parts.next()) {
            (None, None, None) if row == i64::MIN => Err(GrepCursorError::Row {
                cursor: cursor.to_owned(),
            }),
            (None, None, None) => Ok(Self::Before { row }),
            (Some(field), Some(line), None) => Ok(Self::At {
                row,
                field: match field {
                    "text" => GrepField::Text,
                    "output" => GrepField::Output,
                    _ => return Err(refused()),
                },
                line: line.parse().map_err(number)?,
            }),
            _ => Err(refused()),
        }
    }
}

impl From<GrepCursor> for String {
    fn from(cursor: GrepCursor) -> Self {
        cursor.to_string()
    }
}

impl TryFrom<String> for GrepCursor {
    type Error = GrepCursorError;

    fn try_from(cursor: String) -> Result<Self, Self::Error> {
        cursor.parse()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GrepPage {
    pub matches: Vec<GrepMatch>,
    pub next: Option<GrepCursor>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GrepQuery {
    pub pattern: String,
    #[serde(default)]
    pub ignore_case: bool,
    #[serde(default)]
    pub output: bool,
    #[serde(default)]
    pub context: u32,
    pub max_matches: Option<u32>,
    pub cursor: Option<GrepCursor>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Touch {
    pub thread_id: ThreadId,
    pub thread_title: Option<String>,
    pub item_id: ItemId,
    pub op: String,
    pub path: String,
    pub created_at: Timestamp,
}

fn preview(line: &str, found: Option<Range<usize>>) -> String {
    let start = found.map_or(0, |found| {
        let (before, _) = line.split_at(line.floor_char_boundary(found.start));
        before
            .char_indices()
            .rev()
            .take(PREVIEW_LEAD)
            .last()
            .map_or(before.len(), |(at, _)| at)
    });
    let (_, shown) = line.split_at(start);
    let body: String = shown.chars().take(PREVIEW_CHARS).collect();
    format!(
        "{}{body}{}",
        if start > 0 { "…" } else { "" },
        if body.len() < shown.len() { "…" } else { "" }
    )
}

fn grep_sql(scope: &RecallScope, filter: &str, output: bool) -> (&'static str, String) {
    let output = if output { "t.output" } else { "''" };
    let (step, source) = if scope.skip_archived && scope.thread.is_none() {
        (
            "recall/grep/active.sql",
            include_str!("sql/recall/grep/active.sql"),
        )
    } else {
        ("recall/grep.sql", include_str!("sql/recall/grep.sql"))
    };
    let sql = source
        .replace("__OUTPUT__", output)
        .replace("__SCOPE__", filter)
        .replace("__LIMIT__", &(GREP_SCAN_ROWS + 1).to_string());
    (step, sql)
}

fn grep_rows(
    conn: &Connection,
    scope: &RecallScope,
    query: &GrepQuery,
) -> Result<GrepPage, GrepFailure> {
    let regex = regex::RegexBuilder::new(&query.pattern)
        .case_insensitive(query.ignore_case)
        .size_limit(1 << 20)
        .build()
        .map_err(GrepFailure::Pattern)?;
    let max = query.max_matches.unwrap_or(50).clamp(1, 500) as usize;
    let context = query.context.min(10) as usize;
    let (filter, mut values) = scope.sql(2);
    let resume = query.cursor.unwrap_or(GrepCursor::Before { row: i64::MAX });
    values.insert(0, rusqlite::types::Value::Integer(resume.last_row()));
    let (step, sql) = grep_sql(scope, &filter, query.output);
    let mut statement = conn.prepare(&sql).at(step)?;
    let mut rows = statement
        .query(rusqlite::params_from_iter(values))
        .at(step)?;
    let mut matches = Vec::new();
    let mut scanned = 0;
    let mut last = None;
    while let Some(row) = rows.next().at(step)? {
        scanned += 1;
        if scanned > GREP_SCAN_ROWS {
            return Ok(GrepPage {
                matches,
                next: last.map(|row| GrepCursor::Before { row }),
            });
        }
        let rowid: i64 = row.get(0).at(step)?;
        last = Some(rowid);
        for (field, column) in [(GrepField::Text, 5), (GrepField::Output, 6)] {
            let body = row
                .get_ref(column)
                .at(step)?
                .as_str()
                .map_err(rusqlite::Error::from)
                .at(step)?;
            if !regex.is_match(body) {
                continue;
            }
            let thread_id = ThreadId::from(row.get::<_, String>(1).at(step)?);
            let thread_title: Option<String> = row.get(2).at(step)?;
            let item_id = ItemId::from(row.get::<_, String>(3).at(step)?);
            let kind: RecallKind = row.get(4).at(step)?;
            let created_at: Timestamp = row.get(7).at(step)?;
            let mut lines = body.lines();
            let mut window = VecDeque::with_capacity(2 * context + 1);
            window.extend(lines.by_ref().take(context));
            for index in 0.. {
                if index > context {
                    window.pop_front();
                }
                if let Some(next) = lines.next() {
                    window.push_back(next);
                }
                let current = index.min(context);
                let Some(&line) = window.get(current) else {
                    break;
                };
                let number = u32::try_from(index + 1).unwrap_or(u32::MAX);
                if resume.skips(rowid, field, number) {
                    continue;
                }
                let Some(found) = regex.find(line) else {
                    continue;
                };
                let around = |line: &&str| preview(line, None);
                matches.push(GrepMatch {
                    thread_id: thread_id.clone(),
                    thread_title: thread_title.clone(),
                    item_id: item_id.clone(),
                    kind,
                    created_at,
                    field,
                    line: number,
                    before: window.range(..current).map(around).collect(),
                    text: preview(line, Some(found.range())),
                    after: window.range(current + 1..).map(around).collect(),
                });
                if matches.len() >= max {
                    return Ok(GrepPage {
                        matches,
                        next: Some(GrepCursor::At {
                            row: rowid,
                            field,
                            line: number.saturating_add(1),
                        }),
                    });
                }
            }
        }
    }
    Ok(GrepPage {
        matches,
        next: None,
    })
}

struct TextMatch {
    condition: &'static str,
    needle: String,
}

impl TextMatch {
    fn of(query: &str) -> Self {
        match fts_query(query) {
            Some(fts) => Self {
                condition: include_str!("sql/recall/match/indexed.sql").trim_end(),
                needle: fts,
            },
            None => Self {
                condition: include_str!("sql/recall/match/text.sql").trim_end(),
                needle: query.trim().to_owned(),
            },
        }
    }
}

struct SearchWindow {
    limit: usize,
    hits: Vec<SearchHit>,
    last: Option<SearchCursor>,
}

impl SearchWindow {
    const fn wanted(&self) -> usize {
        self.limit + 1 - self.hits.len()
    }

    fn push(&mut self, hit: SearchHit, cursor: impl FnOnce() -> SearchCursor) {
        self.hits.push(hit);
        if self.hits.len() == self.limit {
            self.last = Some(cursor());
        }
    }
}

const fn rows_before(row: Option<i64>) -> i64 {
    match row {
        Some(row) => row.saturating_sub(1),
        None => i64::MAX,
    }
}

fn text_hits(
    conn: &Connection,
    scope: &RecallScope,
    query: &str,
    page: &mut SearchWindow,
    cursor: Option<TextCursor>,
) -> Result<bool, SearchFailure> {
    let words = indexed_words(query);
    let (after, statistics) = match (cursor, words.is_empty()) {
        (None, true) => return Ok(newest_text_hits(conn, scope, query, page, None)?),
        (Some(TextCursor::Before { row }), true) => {
            return Ok(newest_text_hits(conn, scope, query, page, Some(row))?);
        }
        (None, false) => match Statistics::measure(conn, &words)? {
            Some(statistics) => (None, statistics),
            None => return Ok(false),
        },
        (Some(TextCursor::Ranked { after, statistics }), false) if statistics.describes(&words) => {
            (Some(after), statistics)
        }
        (Some(cursor @ TextCursor::Ranked { .. }), _)
        | (Some(cursor @ TextCursor::Before { .. }), false) => {
            return Err(SearchFailure::CursorOfAnotherQuery {
                cursor: SearchCursor::Text(cursor),
            });
        }
    };
    let best = rank::best(
        conn,
        scope,
        query,
        &words,
        &statistics,
        after,
        page.wanted(),
    )?;
    Ok(ranked_hits(conn, &words, statistics, best, page)?)
}

fn ranked_hits(
    conn: &Connection,
    words: &[&str],
    statistics: Statistics,
    mut best: Vec<Position>,
    page: &mut SearchWindow,
) -> Result<bool> {
    if best.is_empty() {
        return Ok(false);
    }
    let more = best.len() > page.limit;
    best.truncate(page.limit);
    if best.len() == page.limit {
        let after = best[page.limit - 1];
        page.last = Some(SearchCursor::Text(TextCursor::Ranked { after, statistics }));
    }
    let phrases: Vec<String> = words.iter().map(|word| phrase(word)).collect();
    let phrases = phrases.join(" AND ");
    page.hits.reserve_exact(best.len());
    if let Some((first, last)) = snippet_range(words, &best) {
        let step = "recall/ranked_hits.sql";
        let ids: Vec<_> = best.iter().map(|position| position.row).collect();
        let mut statement = conn
            .prepare_cached(include_str!("sql/recall/ranked_hits.sql"))
            .at(step)?;
        let mut rows = statement
            .query(params![phrases, crate::read::to_body(&ids)?, first, last])
            .at(step)?;
        for _ in best {
            let row = rows
                .next()
                .at(step)?
                .ok_or(rusqlite::Error::QueryReturnedNoRows)
                .at(step)?;
            page.hits.push(search_hit(row).at(step)?);
        }
    } else {
        let step = "recall/ranked_hit.sql";
        let mut statement = conn
            .prepare_cached(include_str!("sql/recall/ranked_hit.sql"))
            .at(step)?;
        for position in best {
            let hit = statement
                .query_row(params![phrases, position.row], search_hit)
                .at(step)?;
            page.hits.push(hit);
        }
    }
    Ok(more)
}

fn snippet_range(words: &[&str], best: &[Position]) -> Option<(i64, i64)> {
    const MIN_HITS: usize = 8;
    const ROWS_PER_HIT: i64 = 16;
    if best.len() < MIN_HITS || matches!(words, [word] if word.chars().count() == 3) {
        return None;
    }
    let first = best.iter().map(|position| position.row).min()?;
    let last = best.iter().map(|position| position.row).max()?;
    (last.saturating_sub(first) < ROWS_PER_HIT * sql_limit(best.len())).then_some((first, last))
}

fn newest_text_hits(
    conn: &Connection,
    scope: &RecallScope,
    query: &str,
    page: &mut SearchWindow,
    before: Option<i64>,
) -> Result<bool> {
    use rusqlite::types::Value;
    let (filter, scope_values) = scope.sql(4);
    let mut values = vec![
        Value::Text(query.to_owned()),
        Value::Integer(sql_limit(page.wanted())),
        Value::Integer(rows_before(before)),
    ];
    values.extend(scope_values);
    let sql = include_str!("sql/recall/text_scan.sql").replace("__SCOPE__", &filter);
    read_hits(page, conn, "recall/text_scan.sql", &sql, &values, |row| {
        SearchCursor::Text(TextCursor::Before { row })
    })
}

fn output_hits(
    conn: &Connection,
    scope: &RecallScope,
    query: &str,
    page: &mut SearchWindow,
    before: Option<i64>,
) -> Result<bool> {
    use rusqlite::types::Value;
    let text = TextMatch::of(query);
    let (filter, scope_values) = scope.sql(5);
    let mut values = vec![
        Value::Text(text.needle),
        Value::Integer(sql_limit(page.wanted())),
        Value::Integer(rows_before(before)),
        Value::Text(query.to_owned()),
    ];
    values.extend(scope_values);
    let sql = include_str!("sql/recall/output.sql")
        .replace("__TEXT__", text.condition)
        .replace("__SCOPE__", &filter);
    read_hits(page, conn, "recall/output.sql", &sql, &values, |row| {
        SearchCursor::OutputBefore { row }
    })
}

fn search_rows(
    conn: &Connection,
    scope: &RecallScope,
    query: &str,
    output: bool,
    limit: u32,
    cursor: Option<SearchCursor>,
) -> Result<SearchPage, SearchFailure> {
    let snapshot = conn.unchecked_transaction().at("begin a read snapshot")?;
    let query = query.trim();
    let limit = limit.clamp(1, 100) as usize;
    let mut page = SearchWindow {
        limit,
        hits: Vec::new(),
        last: None,
    };
    let text_from = |cursor, page: &mut SearchWindow| -> Result<bool, SearchFailure> {
        let more = text_hits(&snapshot, scope, query, page, cursor)?;
        Ok(more || (output && output_hits(&snapshot, scope, query, page, None)?))
    };
    let more = match cursor {
        None => text_from(None, &mut page)?,
        Some(SearchCursor::Text(cursor)) => text_from(Some(cursor), &mut page)?,
        Some(SearchCursor::OutputBefore { row }) => {
            output_hits(&snapshot, scope, query, &mut page, Some(row))?
        }
    };
    Ok(SearchPage {
        hits: page.hits,
        next: more.then(|| {
            page.last
                .expect("invariant: a full search page has a cursor for its last hit")
        }),
    })
}

fn search_hit(row: &rusqlite::Row<'_>) -> rusqlite::Result<SearchHit> {
    Ok(SearchHit {
        thread_id: ThreadId::from(row.get::<_, String>(0)?),
        thread_title: row.get(1)?,
        item_id: ItemId::from(row.get::<_, String>(2)?),
        kind: row.get(3)?,
        created_at: row.get(4)?,
        snippet: row.get(5)?,
    })
}

fn sql_limit(limit: usize) -> i64 {
    i64::try_from(limit).expect("invariant: a page limit fits in i64")
}

fn read_hits(
    page: &mut SearchWindow,
    conn: &Connection,
    step: &'static str,
    sql: &str,
    values: &[rusqlite::types::Value],
    cursor: impl Fn(i64) -> SearchCursor,
) -> Result<bool> {
    let mut statement = conn.prepare(sql).at(step)?;
    let mut rows = statement
        .query(rusqlite::params_from_iter(values))
        .at(step)?;
    while let Some(row) = rows.next().at(step)? {
        if page.hits.len() == page.limit {
            return Ok(true);
        }
        let hit = search_hit(row).at(step)?;
        let row_id = row.get(6).at(step)?;
        page.push(hit, || cursor(row_id));
    }
    Ok(false)
}

fn path_repeats_in_recent_items(
    conn: &Connection,
    path: &str,
    limit: usize,
) -> Result<bool, crate::StorageError> {
    let step = "recall/touching/repeated.sql";
    conn.prepare_cached(include_str!("sql/recall/touching/repeated.sql"))
        .at(step)?
        .query_row((path, sql_limit(limit.max(2))), |row| row.get(0))
        .at(step)
}

fn touching_rows(
    conn: &Connection,
    scope: &RecallScope,
    path: &str,
    limit: u32,
) -> Result<Vec<Touch>> {
    let limit = limit.clamp(1, 200) as usize;
    let (filter, scope_values) = scope.sql(2);
    let path = path.trim();
    let indexed = !indexed_words(path).is_empty();
    let (condition, needle) = if indexed {
        (
            include_str!("sql/recall/match/indexed.sql"),
            format!("paths : {}", phrase(path)),
        )
    } else {
        (include_str!("sql/recall/match/paths.sql"), path.to_owned())
    };
    let (step, sql) =
        if indexed && scope.thread.is_none() && path_repeats_in_recent_items(conn, path, limit)? {
            (
                "recall/touching/newest.sql",
                include_str!("sql/recall/touching/newest.sql").replace("__SCOPE__", &filter),
            )
        } else {
            (
                "recall/touching.sql",
                include_str!("sql/recall/touching.sql")
                    .replace("__PATHS__", condition.trim_end())
                    .replace("__SCOPE__", &filter),
            )
        };
    let mut values = vec![rusqlite::types::Value::Text(needle)];
    values.extend(scope_values);
    let mut statement = conn.prepare_cached(&sql).at(step)?;
    let mut rows = statement
        .query(rusqlite::params_from_iter(values))
        .at(step)?;
    let mut touches = Vec::new();
    while let Some(row) = rows.next().at(step)? {
        let paths = row
            .get_ref(3)
            .at(step)?
            .as_str()
            .map_err(rusqlite::Error::from)
            .at(step)?;
        for (op, file) in paths.lines().filter_map(|line| line.split_once('\t')) {
            if !file.contains(path) {
                continue;
            }
            touches.push(Touch {
                thread_id: ThreadId::from(row.get::<_, String>(0).at(step)?),
                thread_title: row.get(1).at(step)?,
                item_id: ItemId::from(row.get::<_, String>(2).at(step)?),
                op: op.to_owned(),
                path: file.to_owned(),
                created_at: row.get(4).at(step)?,
            });
            if touches.len() >= limit {
                return Ok(touches);
            }
        }
    }
    Ok(touches)
}

impl Store {
    pub async fn recall_search(
        &self,
        scope: RecallScope,
        query: String,
        output: bool,
        limit: u32,
        cursor: Option<SearchCursor>,
    ) -> Result<SearchPage, RecallSearchError> {
        let query_chars = query.chars().count();
        self.scan(move |conn| search_rows(conn, &scope, &query, output, limit, cursor))
            .await
            .map_err(|cause| RecallSearchError {
                query_chars,
                cause: Box::new(cause),
            })
    }

    pub async fn recall_grep(
        &self,
        scope: RecallScope,
        query: GrepQuery,
    ) -> Result<GrepPage, RecallGrepError> {
        let pattern_chars = query.pattern.chars().count();
        self.scan(move |conn| grep_rows(conn, &scope, &query))
            .await
            .map_err(|cause| RecallGrepError {
                pattern_chars,
                cause: Box::new(cause),
            })
    }

    pub async fn recall_touching(
        &self,
        scope: RecallScope,
        path: String,
        limit: u32,
    ) -> Result<Vec<Touch>, RecallTouchingError> {
        let touched = path.clone();
        self.scan(move |conn| touching_rows(conn, &scope, &path, limit))
            .await
            .map_err(|cause| RecallTouchingError {
                path: touched,
                cause: Box::new(cause),
            })
    }
}
