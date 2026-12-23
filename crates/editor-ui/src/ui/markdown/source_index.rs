mod streaming;

use super::mentions::BalancedEvents;
use super::{Block, DocumentBuilder, TableAlignment, TableCell};
use artisan_markdown_index::LeafView;
pub use artisan_markdown_index::{BlockShape, LeafContext, LeafSpacing, ListLevel};
#[derive(Debug, thiserror::Error)]
pub enum MarkdownIndexError {
    #[error(transparent)]
    Index(#[from] artisan_markdown_index::BuildIndexError),
    #[error(transparent)]
    Replay(#[from] artisan_markdown_index::ReplayLeafError),
    #[error(transparent)]
    Parse(#[from] super::MarkdownError),
    #[error("The indexed Markdown leaf has an unexpected semantic shape")]
    InvalidShape,
    #[error("The Markdown index has no leaf {leaf}")]
    MissingLeaf { leaf: usize },
    #[error("Markdown leaf {leaf:?} closes a tag at {token:?} that it never opened")]
    UnbalancedEvents {
        leaf: std::ops::Range<usize>,
        token: std::ops::Range<usize>,
    },
    #[error("Markdown leaf {leaf:?} leaves {open} tags open")]
    UnclosedEvents {
        leaf: std::ops::Range<usize>,
        open: usize,
    },
}
#[derive(Debug)]
pub enum IndexedLeafContent {
    Block(Block),
    TableRow {
        header: bool,
        alignments: Vec<TableAlignment>,
        cells: Vec<TableCell>,
    },
}

pub(crate) struct MessageLeaf {
    pub(crate) content: IndexedLeafContent,
    pub(crate) mentions: Vec<artisan_mentions::MessageMention>,
}

pub(crate) fn normalize_leaf(
    view: &LeafView<'_>,
    start: usize,
    source: &str,
) -> Result<IndexedLeafContent, MarkdownIndexError> {
    let exact = view.exact_source(start, source)?;
    let events = BalancedEvents::replay(view, start, source)?.into_events();
    shape(
        view,
        DocumentBuilder::default().build_events(exact, events)?,
    )
}

pub(crate) fn normalize_live_leaf(
    view: &LeafView<'_>,
    tail: &str,
) -> Result<Option<IndexedLeafContent>, MarkdownIndexError> {
    let start = view.leaf.source_range().start;
    let exact = view.exact_source(start, tail)?;
    let events = BalancedEvents::replay(view, start, tail)?.into_events();
    let Some(events) = streaming::stable(tail, events) else {
        return Ok(None);
    };
    shape(
        view,
        DocumentBuilder::default().build_events(exact, events)?,
    )
    .map(Some)
}

pub(crate) fn normalize_message_leaf(
    view: &LeafView<'_>,
    start: usize,
    source: &str,
    vocabulary: &artisan_mentions::MessageVocabulary,
    images: usize,
) -> Result<MessageLeaf, MarkdownIndexError> {
    let exact = view.exact_source(start, source)?;
    let events = BalancedEvents::replay(view, start, source)?;
    let mentions = super::mentions::resolve(&events, exact, vocabulary, images);
    let builder = DocumentBuilder {
        mentions: mentions.clone(),
        ..DocumentBuilder::default()
    };
    let content = shape(view, builder.build_events(exact, events.into_events())?)?;
    Ok(MessageLeaf { content, mentions })
}

fn shape(
    view: &LeafView<'_>,
    mut document: super::MarkdownDocument,
) -> Result<IndexedLeafContent, MarkdownIndexError> {
    if document.blocks.len() != 1 {
        return Err(MarkdownIndexError::InvalidShape);
    }
    let Some(block) = document.blocks.pop() else {
        return Err(MarkdownIndexError::InvalidShape);
    };
    match (view.is_table_header(), block) {
        (Some(header), Block::Table(mut table)) => {
            let cells = if header {
                table.header
            } else {
                if table.rows.len() != 1 {
                    return Err(MarkdownIndexError::InvalidShape);
                }
                let Some(row) = table.rows.pop() else {
                    return Err(MarkdownIndexError::InvalidShape);
                };
                row
            };
            Ok(IndexedLeafContent::TableRow {
                header,
                alignments: table.alignments,
                cells,
            })
        }
        (None, block) => Ok(IndexedLeafContent::Block(block)),
        _ => Err(MarkdownIndexError::InvalidShape),
    }
}
