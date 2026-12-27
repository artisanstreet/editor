use crate::error::{AtStep as _, StorageError};
use crate::read::to_body;
use artisan_api::activity::chain_member;
use artisan_api::{EngineId, Item, ItemKind, RunId, TextContent};
use artisan_markdown_index::{BuildIndexError, MarkdownIndex};
use rusqlite::{Connection, OptionalExtension as _};
use std::borrow::Cow;

pub(crate) const VERSION: i64 = 1;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Projection {
    pub(crate) activity: Option<String>,
    pub(crate) bytes: u64,
    pub(crate) lines: u64,
    pub(crate) leaves: Option<u64>,
    pub(crate) whole: bool,
    pub(crate) entry: String,
}

impl Projection {
    pub(crate) fn of(item: &Item, shown: &ItemKind) -> Result<Self, StorageError> {
        let text = drawn_text(shown);
        Ok(Self {
            activity: chain_member(item)
                .map(|category| to_body(&category))
                .transpose()?,
            bytes: text.map_or(0, TextContent::byte_len),
            lines: text.map_or(0, lines),
            leaves: markdown(shown).and_then(leaves),
            whole: *shown == item.kind,
            entry: to_body(shown)?,
        })
    }
}

pub(crate) fn drawn<'i>(conn: &Connection, item: &'i Item) -> Result<Cow<'i, Item>, StorageError> {
    let mut shown = item.transcript_view();
    if matches!(&shown.kind, ItemKind::AssistantMessage {
        text: TextContent::Inline(text), ..
    } if text.contains("<SYSTEM_MESSAGE>"))
        && let Some(run) = &item.run_id
        && ran_on_antigravity(conn, run)?
        && let ItemKind::AssistantMessage {
            text: TextContent::Inline(text),
            ..
        } = &mut shown.to_mut().kind
    {
        artisan_api::antigravity::clean_saved_reply(text);
    }
    Ok(shown)
}

fn ran_on_antigravity(conn: &Connection, run: &RunId) -> Result<bool, StorageError> {
    let engine: Option<String> = conn
        .prepare_cached(include_str!("../sql/runs/engine.sql"))
        .at("runs/engine.sql")?
        .query_row([run.as_str()], |row| row.get(0))
        .optional()
        .at("runs/engine.sql")?
        .flatten();
    Ok(engine.as_deref() == Some(EngineId::Antigravity.as_str()))
}

const fn drawn_text(kind: &ItemKind) -> Option<&TextContent> {
    match kind {
        ItemKind::UserMessage { text, .. }
        | ItemKind::AssistantMessage { text, .. }
        | ItemKind::Notice { text, .. }
        | ItemKind::Error { message: text, .. } => Some(text),
        ItemKind::Plan { proposal: text, .. } | ItemKind::Image { caption: text, .. } => {
            text.as_ref()
        }
        ItemKind::Tool { .. }
        | ItemKind::Agent { .. }
        | ItemKind::Question { .. }
        | ItemKind::Compaction { .. } => None,
    }
}

const fn markdown(kind: &ItemKind) -> Option<&TextContent> {
    match kind {
        ItemKind::AssistantMessage { text, .. } => Some(text),
        ItemKind::Plan { proposal, .. } => proposal.as_ref(),
        ItemKind::UserMessage { .. }
        | ItemKind::Notice { .. }
        | ItemKind::Error { .. }
        | ItemKind::Image { .. }
        | ItemKind::Tool { .. }
        | ItemKind::Agent { .. }
        | ItemKind::Question { .. }
        | ItemKind::Compaction { .. } => None,
    }
}

fn lines(text: &TextContent) -> u64 {
    match text {
        TextContent::Inline(text) => 1 + memchr::memchr_iter(b'\n', text.as_bytes()).count() as u64,
        TextContent::Stored(source) => source.lines,
    }
}

fn leaves(text: &TextContent) -> Option<u64> {
    let text = text.inline()?;
    let mut leaves = 0;
    match MarkdownIndex::visit_records(
        text,
        |_leaf| {
            leaves += 1;
            Ok(())
        },
        std::convert::identity,
    ) {
        Ok(()) => Some(leaves),
        Err(BuildIndexError::NestingTooDeep) => None,
    }
}
