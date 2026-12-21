use super::presenter::{PresenterError, ProjectedGeometry, ProjectedTextLeaf, SelectionPlace};
use super::reveal::PreparedReveal;
use super::visual::{
    BodyContext, BodyTone, LeafKind, LeafSource, interactive_leaf, prepare_inline, raw_leaf,
};
use super::{
    Block, BlockShape, CodeFence, IndexedLeafContent, LeafContext, LeafSpacing, MarkdownEngine,
    MarkdownIndex, MarkdownIndexError, MessageMarks, TableAlignment, TableCell,
};
use crate::ui::theme::{ArtisanTheme, ProseTypography};
use aqua_core::Insets;
use aqua_text::document::{SelectionDocumentId, SelectionSource, SelectionSourceId};
use aqua_text::{FontFamily, FontWeight, TextStyle};
use aqua_ui::collection_runtime::{SelectionBatchOwner, SelectionSourceBatch};
use aqua_ui::element::{Element, ui};
use aqua_ui::style::{Length, Style};
use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

type RichFenceView<'a> = dyn Fn(usize, &CodeFence) -> Result<Element, PresenterError> + 'a;
type OrdinaryFence<'a> = dyn Fn(
        usize,
        &super::fence::Fence,
        &[SelectionSource],
        Option<&editor_core::Problem>,
    ) -> Result<Element, PresenterError>
    + 'a;

#[derive(Clone, Copy)]
pub(super) struct LeafRender<'a> {
    pub(super) body: BodyContext<'a>,
    pub(super) place: SelectionPlace<'a>,
    pub(super) reveal: Option<&'a PreparedReveal>,
    pub(super) batch_owner: SelectionBatchOwner,
    pub(super) rich: Option<&'a RichFenceView<'a>>,
    pub(super) ordinary: Option<&'a OrdinaryFence<'a>>,
}

#[derive(Clone, Copy)]
pub(super) struct LeafSlots<'a> {
    pub(super) sources: &'a [SelectionSource],
    pub(super) start: usize,
    pub(super) last: bool,
}

#[derive(Clone, Copy)]
struct CellLeaves<'a> {
    document: SelectionDocumentId,
    order: &'a [u64],
    ids: &'a [SelectionSourceId],
    text_key: &'a dyn Fn(SelectionSourceId) -> String,
    opacity: &'a [Vec<aqua_core::scene::TextOpacityRange>],
}
type ProjectedRender = (
    Element,
    Arc<[SelectionSource]>,
    Arc<SelectionSourceBatch>,
    ProjectedGeometry,
);

struct Leaf {
    range: Range<usize>,
    signature: u64,
    context: LeafContext,
    content: Option<IndexedLeafContent>,
    mentions: Vec<artisan_mentions::MessageMention>,
    table_continues: bool,
    rich_without_source: bool,
    fence: Option<super::fence::Fence>,
    fallback_note: Option<editor_core::Problem>,
    rich_index: Option<usize>,
}

struct LeafView<'a> {
    context: &'a LeafContext,
    content: &'a IndexedLeafContent,
    table_continues: bool,
    fence: Option<&'a super::fence::Fence>,
    fallback_note: Option<&'a editor_core::Problem>,
    rich_index: Option<usize>,
}

impl Leaf {
    fn view(&self) -> Option<LeafView<'_>> {
        Some(LeafView {
            context: &self.context,
            content: self.content.as_ref()?,
            table_continues: self.table_continues,
            fence: self.fence.as_ref(),
            fallback_note: self.fallback_note.as_ref(),
            rich_index: self.rich_index,
        })
    }
}

struct CachedSources {
    document: SelectionDocumentId,
    owner: Option<String>,
    prefix: Vec<u64>,
    sources: Arc<[SelectionSource]>,
    batch: Arc<SelectionSourceBatch>,
    rows: Vec<Range<usize>>,
}

#[derive(Debug)]
pub struct ShapedSource {
    source: String,
    command: Option<String>,
    index: MarkdownIndex,
    signatures: Arc<[u64]>,
}

impl ShapedSource {
    pub fn new(source: &str, command: Option<&str>) -> Result<Self, MarkdownIndexError> {
        let index = MarkdownIndex::build(source)?;
        Self::shaped(index, 0, &[], source.to_owned(), command.map(str::to_owned))
    }

    pub fn extend(self, source: &str, command: Option<&str>) -> Result<Self, MarkdownIndexError> {
        match source.strip_prefix(self.source.as_str()) {
            Some(appended) if self.command.as_deref() == command => self.append(appended),
            Some(_) | None => Self::new(source, command),
        }
    }

    pub fn append(mut self, appended: &str) -> Result<Self, MarkdownIndexError> {
        if appended.is_empty() {
            return Ok(self);
        }
        self.source.push_str(appended);
        let (index, kept) = self.index.append(&self.source)?;
        Self::shaped(
            index,
            kept,
            &self.signatures[..kept],
            self.source,
            self.command,
        )
    }

    fn shaped(
        index: MarkdownIndex,
        kept: usize,
        settled: &[u64],
        source: String,
        command: Option<String>,
    ) -> Result<Self, MarkdownIndexError> {
        let mut signatures = Vec::with_capacity(index.leaves().len());
        signatures.extend_from_slice(settled);
        for ordinal in kept..index.leaves().len() {
            let context = index
                .context(ordinal)
                .ok_or(MarkdownIndexError::InvalidShape)?;
            signatures.push(leaf_signature(
                &source,
                &index.leaves()[ordinal].source_range(),
                context,
                table_continues(&index, ordinal, context),
                command.as_deref().filter(|_| ordinal == 0),
                &[],
            ));
        }
        Ok(Self {
            source,
            command,
            index,
            signatures: signatures.into(),
        })
    }

    pub fn signatures(&self) -> &Arc<[u64]> {
        &self.signatures
    }

    pub fn resident_bytes(&self) -> usize {
        self.source.capacity() + self.index.resident_bytes() + size_of_val(&*self.signatures)
    }
}

fn table_continues(index: &MarkdownIndex, ordinal: usize, context: &LeafContext) -> bool {
    context.table_source.is_some()
        && index
            .context(ordinal + 1)
            .and_then(|next| next.table_source)
            == context.table_source
}

fn leaf_signature(
    source: &str,
    range: &Range<usize>,
    context: &LeafContext,
    table_continues: bool,
    command: Option<&str>,
    mentions: &[artisan_mentions::MessageMention],
) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    range.start.hash(&mut hasher);
    source.get(range.clone()).hash(&mut hasher);
    context.hash(&mut hasher);
    table_continues.hash(&mut hasher);
    command.hash(&mut hasher);
    mentions.hash(&mut hasher);
    hasher.finish()
}

pub(super) struct ProjectedDocument {
    pub(super) streaming: bool,
    index: MarkdownIndex,
    leaves: Vec<Leaf>,
    cached_sources: RefCell<Option<Rc<CachedSources>>>,
}

impl ProjectedDocument {
    pub(super) fn new(
        engine: &MarkdownEngine,
        source: &str,
        marks: Option<&MessageMarks>,
        streaming: bool,
        memo: &mut dyn super::FenceTokenMemo,
    ) -> Result<Self, MarkdownIndexError> {
        let index = MarkdownIndex::build(source)?;
        Self::projected(index, Vec::new(), engine, source, marks, streaming, memo)
    }

    pub(super) fn append(
        self,
        engine: &MarkdownEngine,
        source: &str,
        marks: Option<&MessageMarks>,
        memo: &mut dyn super::FenceTokenMemo,
    ) -> Result<(Self, usize), MarkdownIndexError> {
        let (index, kept) = self.index.append(source)?;
        let mut leaves = self.leaves;
        let kept = if self.streaming {
            kept.min(leaves.len().saturating_sub(1))
        } else {
            kept
        };
        leaves.truncate(kept);
        Ok((
            Self::projected(index, leaves, engine, source, marks, self.streaming, memo)?,
            kept,
        ))
    }

    fn projected(
        index: MarkdownIndex,
        mut leaves: Vec<Leaf>,
        engine: &MarkdownEngine,
        source: &str,
        marks: Option<&MessageMarks>,
        streaming: bool,
        memo: &mut dyn super::FenceTokenMemo,
    ) -> Result<Self, MarkdownIndexError> {
        leaves.reserve(index.leaves().len().saturating_sub(leaves.len()));
        for ordinal in leaves.len()..index.leaves().len() {
            leaves.push(Self::leaf(
                &index,
                ordinal,
                engine,
                source,
                marks,
                streaming && ordinal + 1 == index.leaves().len(),
                memo,
            )?);
        }
        Ok(Self {
            streaming,
            index,
            leaves,
            cached_sources: RefCell::new(None),
        })
    }

    fn leaf(
        index: &MarkdownIndex,
        ordinal: usize,
        engine: &MarkdownEngine,
        source: &str,
        marks: Option<&MessageMarks>,
        streaming: bool,
        memo: &mut dyn super::FenceTokenMemo,
    ) -> Result<Leaf, MarkdownIndexError> {
        let leaf_context = index
            .context(ordinal)
            .cloned()
            .ok_or(MarkdownIndexError::InvalidShape)?;
        let table_continues = table_continues(index, ordinal, &leaf_context);
        let range = index.leaves()[ordinal].source_range();
        let (content, applied) = match marks {
            Some(marks) => {
                let mut leaf = index.normalize_message_leaf(
                    ordinal,
                    source,
                    engine,
                    memo,
                    marks.vocabulary(),
                    marks.images(),
                )?;
                marks.mark_command(ordinal, &mut leaf.content);
                (Some(leaf.content), leaf.mentions)
            }
            None => (
                index.normalize_leaf(ordinal, streaming, source, engine, memo)?,
                Vec::new(),
            ),
        };
        let rich = match &content {
            Some(IndexedLeafContent::Block(Block::Code(code))) => {
                crate::ui::rich::prepare(code.language.as_deref(), &code.source, code.closed)
            }
            Some(IndexedLeafContent::Block(_) | IndexedLeafContent::TableRow { .. }) | None => None,
        };
        let rich_without_source = matches!(
            &rich,
            Some(crate::ui::rich::RichFence::Ready(_) | crate::ui::rich::RichFence::Pending { .. })
        ) || matches!(
            &content,
            Some(IndexedLeafContent::Block(Block::Code(code))) if code.diagram.is_some()
        );
        let fallback_note = match rich {
            Some(crate::ui::rich::RichFence::Invalid { note }) => Some(note),
            _ => None,
        };
        let fence = match &content {
            Some(IndexedLeafContent::Block(Block::Code(code)))
                if !rich_without_source && code.diagram.is_none() =>
            {
                Some(super::fence::Fence::new(code))
            }
            Some(IndexedLeafContent::Block(_) | IndexedLeafContent::TableRow { .. }) | None => None,
        };
        let signature = leaf_signature(
            source,
            &range,
            &leaf_context,
            table_continues,
            marks.and_then(|marks| marks.command(ordinal)),
            &applied,
        );
        Ok(Leaf {
            range,
            signature,
            context: leaf_context,
            content,
            mentions: applied,
            table_continues,
            rich_without_source,
            fence,
            fallback_note,
            rich_index: None,
        })
    }
    pub(super) fn len(&self) -> usize {
        self.leaves.len()
    }

    pub(super) fn mentions_differ(
        &self,
        source: &str,
        vocabulary: &artisan_mentions::MessageVocabulary,
        images: usize,
    ) -> Result<bool, MarkdownIndexError> {
        for (ordinal, leaf) in self.leaves.iter().enumerate() {
            if self
                .index
                .leaf_mentions(ordinal, source, vocabulary, images)?
                != leaf.mentions
            {
                return Ok(true);
            }
        }
        Ok(false)
    }
    pub(super) fn signature(&self, row: usize) -> Option<u64> {
        Some(self.leaves.get(row)?.signature)
    }
    pub(super) fn quotes(&self, row: usize) -> Option<usize> {
        Some(self.leaves.get(row)?.context.quote_depth)
    }
    pub(super) fn depth(&self, row: usize) -> Option<usize> {
        Some(self.leaves.get(row)?.context.lists.len())
    }
    pub(super) fn range(&self, row: usize) -> Option<Range<usize>> {
        Some(self.leaves.get(row)?.range.clone())
    }

    pub(super) fn paragraph(&self, row: usize) -> Option<&[super::Span]> {
        if let IndexedLeafContent::Block(Block::Paragraph { spans, .. }) =
            self.leaves.get(row)?.content.as_ref()?
        {
            Some(spans)
        } else {
            None
        }
    }

    pub(super) fn code_fences(&self) -> impl Iterator<Item = &CodeFence> {
        self.leaves
            .iter()
            .filter_map(|leaf| match leaf.content.as_ref()? {
                IndexedLeafContent::Block(Block::Code(fence)) => Some(fence),
                IndexedLeafContent::Block(_) | IndexedLeafContent::TableRow { .. } => None,
            })
    }

    pub(super) fn code_fences_before(&self, row: usize) -> usize {
        self.leaves[..row]
            .iter()
            .filter(|leaf| {
                matches!(
                    &leaf.content,
                    Some(IndexedLeafContent::Block(Block::Code(_)))
                )
            })
            .count()
    }

    pub(super) fn bind_rich(&mut self, bound: impl Fn(usize) -> bool) {
        let mut fence = 0;
        for leaf in &mut self.leaves {
            if let Some(IndexedLeafContent::Block(Block::Code(_))) = &leaf.content {
                leaf.rich_index = bound(fence).then_some(fence);
                fence += 1;
            }
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one pass building every projected row's selection sources and the shared batch"
    )]
    fn selection_sources(
        &self,
        render: LeafRender<'_>,
        owner: Option<&str>,
        revision: &Cell<u64>,
        source_id: &mut dyn FnMut(usize) -> SelectionSourceId,
    ) -> Result<Rc<CachedSources>, PresenterError> {
        let theme = render.body.theme;
        let SelectionPlace {
            document,
            order: prefix,
        } = render.place;
        let batch_owner = render.batch_owner;
        if let Some(cached) = self.cached_sources.borrow().as_ref()
            && cached.document == document
            && cached.owner.as_deref() == owner
            && cached.prefix == prefix
        {
            return Ok(Rc::clone(cached));
        }
        let mut sources = Vec::new();
        let mut rows = Vec::with_capacity(self.leaves.len());
        for (ordinal, leaf) in self.leaves.iter().enumerate() {
            let source_start = sources.len();
            let mut order = prefix.to_vec();
            order.push(ordinal as u64);
            let Some(content) = &leaf.content else {
                rows.push(source_start..source_start);
                continue;
            };
            match content {
                IndexedLeafContent::Block(
                    Block::Paragraph { spans, .. } | Block::Heading { spans, .. },
                ) => {
                    let id = source_id(sources.len());
                    sources.push(
                        prepare_inline(
                            spans,
                            theme,
                            id,
                            order,
                            if leaf.context.lists.is_empty() {
                                "\n\n"
                            } else {
                                "\n"
                            },
                        )
                        .source,
                    );
                }
                IndexedLeafContent::Block(Block::Html { source }) => {
                    let id = source_id(sources.len());
                    sources.push(SelectionSource {
                        id,
                        order,
                        text: Arc::from(source.as_str()),
                        separator: Arc::from("\n"),
                        copies: Vec::new(),
                    });
                }
                IndexedLeafContent::Block(Block::Code(_)) => {
                    if let Some(fence) = &leaf.fence {
                        let offset = sources.len();
                        sources.extend(fence.sources(&order, source_id, offset));
                    } else if !leaf.rich_without_source {
                        return Err(PresenterError::Unavailable("projected code selection"));
                    }
                }
                IndexedLeafContent::TableRow {
                    cells, alignments, ..
                } => {
                    for (column, cell) in cells.iter().take(alignments.len()).enumerate() {
                        let id = source_id(sources.len());
                        let mut order = order.clone();
                        order.push(column as u64);
                        sources.push(
                            prepare_inline(
                                &cell.spans,
                                theme,
                                id,
                                order,
                                if column == 0 { "\n" } else { "\t" },
                            )
                            .source,
                        );
                    }
                }
                IndexedLeafContent::Block(Block::List { .. } | Block::Table(_)) => {
                    return Err(PresenterError::Unavailable("projected nested flow"));
                }
            }
            rows.push(source_start..sources.len());
        }
        let next_revision = revision
            .get()
            .checked_add(1)
            .ok_or(PresenterError::Unavailable(
                "selection batch revision exhausted",
            ))?;
        revision.set(next_revision);
        let sources: Arc<[SelectionSource]> = sources.into();
        let batch = Arc::new(SelectionSourceBatch::new(
            document,
            batch_owner,
            next_revision,
            Arc::clone(&sources),
        ));
        let cached = Rc::new(CachedSources {
            document,
            owner: owner.map(str::to_owned),
            prefix: prefix.to_vec(),
            sources,
            batch,
            rows,
        });
        *self.cached_sources.borrow_mut() = Some(Rc::clone(&cached));
        Ok(cached)
    }

    pub(super) fn render(
        &self,
        row: usize,
        render: LeafRender<'_>,
        owner: Option<&str>,
        revision: &Cell<u64>,
        source_id: &mut dyn FnMut(usize) -> SelectionSourceId,
    ) -> Result<ProjectedRender, PresenterError> {
        let target = self
            .leaves
            .get(row)
            .ok_or(PresenterError::Unavailable("projected row"))?;
        let cached = self.selection_sources(render, owner, revision, source_id)?;
        let slots = LeafSlots {
            sources: &cached.sources[cached.rows[row].clone()],
            start: cached.rows[row].start,
            last: row + 1 == self.leaves.len(),
        };
        let (element, geometry) = if let Some(view) = target.view() {
            render_leaf(&view, row, slots, render)?
        } else {
            let frame_key = format!("markdown-reveal-frame-{:?}-{row}", render.batch_owner);
            (
                ui::Container::column()
                    .height(0.0)
                    .build()
                    .with_key(frame_key.clone()),
                ProjectedGeometry {
                    frame_key,
                    text: Vec::new(),
                    tail: None,
                    block_entrance: false,
                },
            )
        };
        Ok((
            element,
            Arc::clone(&cached.sources),
            Arc::clone(&cached.batch),
            geometry,
        ))
    }
}

const PROSE_MEASURE_PX: f32 = 672.0;

pub fn content_width(width: f32, lists: usize, quotes: usize) -> f32 {
    width.min(PROSE_MEASURE_PX) - inset(lists, quotes)
}

fn inset(lists: usize, quotes: usize) -> f32 {
    use crate::ui::rich::charts::scale::f32_of_count;
    f32_of_count(lists).mul_add(
        ProseTypography::LIST_INDENT_PX,
        f32_of_count(quotes) * ProseTypography::QUOTE_INDENT_PX,
    )
}

fn prose_measure(is_code_block: bool) -> Length {
    if is_code_block {
        Length::Auto
    } else {
        Length::Px(PROSE_MEASURE_PX)
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "one projected leaf render: reveal fades, content per leaf kind, list markers and frame"
)]
fn render_leaf(
    target: &LeafView<'_>,
    row: usize,
    slots: LeafSlots<'_>,
    render: LeafRender<'_>,
) -> Result<(Element, ProjectedGeometry), PresenterError> {
    let LeafSlots {
        sources: target_sources,
        start: slot_start,
        last: final_row,
    } = slots;
    let LeafRender {
        body,
        place: SelectionPlace {
            document,
            order: prefix,
        },
        reveal,
        batch_owner,
        rich,
        ordinary,
    } = render;
    let theme = body.theme;
    let quote_depth = target.context.quote_depth;
    let body = if quote_depth > 0 {
        body.with_tone(BodyTone::Muted)
    } else {
        body
    };
    let target_ids: Vec<_> = target_sources.iter().map(|source| source.id).collect();
    let text_key = |id: SelectionSourceId| format!("markdown-reveal-{batch_owner:?}-{}", id.0);
    let text_slots = matches!(
        target.content,
        IndexedLeafContent::Block(Block::Paragraph { .. } | Block::Heading { .. })
            | IndexedLeafContent::TableRow { .. }
    );
    let text: Vec<_> = if text_slots {
        target_sources
            .iter()
            .enumerate()
            .map(|(index, source)| ProjectedTextLeaf {
                key: text_key(source.id),
                slot: slot_start + index,
                text: Arc::clone(&source.text),
            })
            .collect()
    } else {
        Vec::new()
    };
    let tail = if final_row {
        text.last().map(|leaf| leaf.slot)
    } else {
        None
    };
    let opacity: Vec<Vec<aqua_core::scene::TextOpacityRange>> = if let Some(reveal) = reveal {
        reveal.set_tail(tail);
        text.iter()
            .map(|leaf| {
                reveal
                    .fades(leaf.slot, &leaf.text)
                    .into_iter()
                    .map(|fade| aqua_core::scene::TextOpacityRange {
                        bytes: fade.range,
                        opacity: fade.opacity,
                    })
                    .collect()
            })
            .collect()
    } else {
        (0..text.len()).map(|_| Vec::new()).collect()
    };
    let frame_key = format!("markdown-reveal-frame-{batch_owner:?}-{row}");
    let block_entrance = matches!(
        target.content,
        IndexedLeafContent::Block(Block::Code(_) | Block::Html { .. })
    );
    let mut row_order = prefix.to_vec();
    row_order.push(row as u64);
    let separator = if target.context.lists.is_empty() {
        "\n\n"
    } else {
        "\n"
    };
    let content = match target.content {
        IndexedLeafContent::Block(Block::Paragraph { spans, .. }) => interactive_leaf(
            spans,
            body,
            LeafSource {
                document,
                id: target_ids[0],
                order: row_order,
                separator,
            },
            LeafKind::Prose,
            opacity[0].clone(),
        )
        .map_err(PresenterError::Inline)?
        .element
        .with_key(text_key(target_ids[0])),
        IndexedLeafContent::Block(Block::Heading { level, spans, .. }) => interactive_leaf(
            spans,
            body.with_tone(BodyTone::Foreground),
            LeafSource {
                document,
                id: target_ids[0],
                order: row_order,
                separator,
            },
            LeafKind::Heading(*level),
            opacity[0].clone(),
        )
        .map_err(PresenterError::Inline)?
        .element
        .with_key(text_key(target_ids[0])),
        IndexedLeafContent::Block(Block::Html { source }) => {
            raw_leaf(
                source,
                theme,
                body.tone,
                document,
                target_ids[0],
                row_order,
                "\n",
            )
            .element
        }
        IndexedLeafContent::TableRow {
            header,
            alignments,
            cells,
        } => table_row(
            body,
            CellLeaves {
                document,
                order: &row_order,
                ids: &target_ids,
                text_key: &text_key,
                opacity: &opacity,
            },
            *header,
            target.table_continues,
            alignments,
            cells,
        )?,
        IndexedLeafContent::Block(Block::Code(fence)) => {
            if let Some(code) = target.fence {
                if code.has_colors() && body.on_color.is_none() {
                    return Err(PresenterError::Unavailable("code color actions"));
                }
                ordinary.ok_or(PresenterError::Unavailable("code copy services"))?(
                    row,
                    code,
                    target_sources,
                    target.fallback_note,
                )?
            } else {
                rich.ok_or(PresenterError::Unavailable("projected rich or code block"))?(
                    target
                        .rich_index
                        .or_else(|| fence.diagram.as_ref().map(|_| row))
                        .ok_or(PresenterError::Unavailable("nested rich block"))?,
                    fence,
                )?
            }
        }
        IndexedLeafContent::Block(_) => {
            return Err(PresenterError::Unavailable("projected nested flow"));
        }
    };
    let gap: f32 = target
        .context
        .spacing
        .iter()
        .copied()
        .map(indexed_gap)
        .sum();
    let indent = target.context.lists.len();
    let quote_inset = crate::ui::rich::charts::scale::f32_of_count(quote_depth)
        * ProseTypography::QUOTE_INDENT_PX;
    let measure = prose_measure(matches!(
        target.content,
        IndexedLeafContent::Block(Block::Code(_))
    ));
    let mut frame = ui::Container::column()
        .width(Length::Pct(100.0))
        .style(
            Style::new()
                .min_width(Length::Px(0.0))
                .max_width(measure)
                .padding_insets(Insets {
                    left: inset(indent, quote_depth),
                    top: gap,
                    ..Insets::default()
                }),
        )
        .child(content);
    for depth in 0..quote_depth {
        frame = frame.child(
            ui::Container::new()
                .style(
                    Style::new()
                        .absolute_at(
                            Some(
                                crate::ui::rich::charts::scale::f32_of_count(depth)
                                    * ProseTypography::QUOTE_INDENT_PX,
                            ),
                            Some(gap + ProseTypography::QUOTE_BAR_INSET_PX),
                            None,
                            Some(ProseTypography::QUOTE_BAR_INSET_PX),
                        )
                        .width(Length::Px(ProseTypography::QUOTE_BAR_PX))
                        .radius(Length::Px(ProseTypography::QUOTE_BAR_PX / 2.0))
                        .background(theme.colors.text_faint.to_paint()),
                )
                .build()
                .aria_hidden(),
        );
    }
    for (depth, level) in target
        .context
        .lists
        .iter()
        .enumerate()
        .filter(|(_, level)| level.first)
    {
        let marker = match level.task {
            Some(true) => "☑".to_owned(),
            Some(false) => "☐".to_owned(),
            None => level
                .number
                .map_or_else(|| "•".to_owned(), |number| format!("{number}.")),
        };
        let style = TextStyle {
            families: vec![FontFamily::Named(theme.typography.sans.family.to_owned())],
            size_px: theme.typography.size(ProseTypography::BODY_SIZE_PX),
            line_height_px: theme.typography.size(ProseTypography::BODY_LINE_PX),
            weight: if level.number.is_some() {
                FontWeight::NORMAL
            } else {
                ProseTypography::BODY_WEIGHT
            },
            letter_spacing_em: Some(theme.typography.tracking_em),
            ..TextStyle::default()
        };
        let mut marker = ui::Text::new(marker)
            .text_style(style)
            .hsl_color(theme.colors.text_muted.to_reference_text_color())
            .wrap(false)
            .build();
        if level.task.is_some() {
            marker = marker.aria_hidden();
        }
        frame = frame.child(
            ui::Container::new()
                .style(
                    Style::new().absolute_at(
                        Some(
                            crate::ui::rich::charts::scale::f32_of_count(depth)
                                .mul_add(ProseTypography::LIST_INDENT_PX, quote_inset),
                        ),
                        Some(gap),
                        None,
                        None,
                    ),
                )
                .child(marker)
                .build(),
        );
    }
    let mut frame = frame.build().with_key(frame_key.clone());
    if let Some(item) = target.context.lists.last().filter(|level| level.first) {
        frame = frame
            .role(aqua_core::Role::ListItem)
            .aria_level(target.context.lists.len());
        if let Some(checked) = item.task {
            frame = frame.aria_checked(checked);
        }
    }
    Ok((
        frame,
        ProjectedGeometry {
            frame_key,
            text,
            tail,
            block_entrance,
        },
    ))
}

pub(super) fn stored_leaf_sources(
    leaf: &super::stored::StoredLeaf,
    row: usize,
    theme: &ArtisanTheme,
    prefix: &[u64],
    source_id: &mut dyn FnMut(usize) -> SelectionSourceId,
    fence: Option<&super::fence::Fence>,
    rich_without_source: bool,
) -> Result<(Arc<[SelectionSource]>, usize), PresenterError> {
    let mut sources = Vec::new();
    let mut bytes = fence.map_or(0, super::fence::Fence::resident_bytes);
    let mut order = prefix.to_vec();
    order.push(row as u64);
    match &leaf.content {
        IndexedLeafContent::Block(
            Block::Paragraph { spans, .. } | Block::Heading { spans, .. },
        ) => {
            let prepared = prepare_inline(
                spans,
                theme,
                source_id(0),
                order,
                if leaf.context.lists.is_empty() {
                    "\n\n"
                } else {
                    "\n"
                },
            );
            bytes = bytes.saturating_add(prepared.resident_bytes());
            sources.push(prepared.source);
        }
        IndexedLeafContent::Block(Block::Html { source }) => sources.push(SelectionSource {
            id: source_id(0),
            order,
            text: Arc::from(source.as_str()),
            separator: Arc::from("\n"),
            copies: Vec::new(),
        }),
        IndexedLeafContent::Block(Block::Code(_)) => {
            if let Some(fence) = fence {
                sources.extend(fence.sources(&order, source_id, 0));
            } else if !rich_without_source {
                return Err(PresenterError::Unavailable("projected code selection"));
            }
        }
        IndexedLeafContent::TableRow {
            cells, alignments, ..
        } => {
            for (column, cell) in cells.iter().take(alignments.len()).enumerate() {
                let mut cell_order = order.clone();
                cell_order.push(column as u64);
                let prepared = prepare_inline(
                    &cell.spans,
                    theme,
                    source_id(column),
                    cell_order,
                    if column == 0 { "\n" } else { "\t" },
                );
                bytes = bytes.saturating_add(prepared.resident_bytes());
                sources.push(prepared.source);
            }
        }
        IndexedLeafContent::Block(Block::List { .. } | Block::Table(_)) => {
            return Err(PresenterError::Unavailable("projected nested flow"));
        }
    }
    Ok((sources.into(), bytes))
}

pub(super) fn render_stored_leaf(
    leaf: &super::stored::StoredLeaf,
    row: usize,
    slots: LeafSlots<'_>,
    fence: Option<&super::fence::Fence>,
    fallback_note: Option<&editor_core::Problem>,
    render: LeafRender<'_>,
) -> Result<(Element, ProjectedGeometry), PresenterError> {
    let target = LeafView {
        context: &leaf.context,
        content: &leaf.content,
        table_continues: leaf.table_continues,
        fence,
        fallback_note,
        rich_index: Some(row),
    };
    render_leaf(&target, row, slots, render)
}

fn margins(shape: BlockShape, item: bool) -> (f32, f32) {
    match shape {
        BlockShape::Heading(level) => {
            let h = ProseTypography::heading(level);
            (h.margin_top_px, h.margin_bottom_px)
        }
        BlockShape::Paragraph => {
            let v = if item {
                ProseTypography::ITEM_PARAGRAPH_MARGIN_PX
            } else {
                ProseTypography::PARAGRAPH_MARGIN_PX
            };
            (v, v)
        }
        BlockShape::Html => (
            ProseTypography::PARAGRAPH_MARGIN_PX,
            ProseTypography::PARAGRAPH_MARGIN_PX,
        ),
        BlockShape::Code => (
            ProseTypography::FENCE_MARGIN_PX,
            ProseTypography::FENCE_MARGIN_PX,
        ),
        BlockShape::List => {
            let v = if item {
                ProseTypography::NESTED_LIST_MARGIN_PX
            } else {
                ProseTypography::LIST_MARGIN_PX
            };
            (v, v)
        }
        BlockShape::Table => (
            ProseTypography::TABLE_MARGIN_PX,
            ProseTypography::TABLE_MARGIN_PX,
        ),
    }
}
fn indexed_gap(spacing: LeafSpacing) -> f32 {
    match spacing {
        LeafSpacing::Item => ProseTypography::ITEM_GAP_PX,
        LeafSpacing::Sibling { previous: None, .. } => 0.0,
        LeafSpacing::Sibling {
            previous: Some(previous),
            current,
            in_item,
        } => {
            let bottom = margins(previous, in_item).1;
            if matches!(previous, BlockShape::Heading(2..=4)) {
                bottom
            } else {
                bottom.max(margins(current, in_item).0)
            }
        }
    }
}

fn table_row(
    body: BodyContext<'_>,
    leaves: CellLeaves<'_>,
    header: bool,
    continues: bool,
    alignments: &[TableAlignment],
    cells: &[TableCell],
) -> Result<Element, PresenterError> {
    let theme = body.theme;
    let CellLeaves {
        document,
        order,
        ids,
        text_key,
        opacity,
    } = leaves;
    let count = alignments.len();
    if count == 0 {
        return Ok(ui::Container::new().build());
    }
    #[expect(
        clippy::cast_precision_loss,
        reason = "the preview bounds table columns"
    )]
    let width = 100.0 / count as f32;
    let mut grid = ui::Container::row().width(Length::Pct(100.0));
    for (column, alignment) in alignments.iter().enumerate() {
        let align = match alignment {
            TableAlignment::Unset | TableAlignment::Left => aqua_ui::AlignItems::START,
            TableAlignment::Center => aqua_ui::AlignItems::CENTER,
            TableAlignment::Right => aqua_ui::AlignItems::END,
        };
        let mut style = Style::new()
            .width(Length::Pct(width))
            .min_width(Length::Px(0.0))
            .align(align)
            .padding_insets(Insets {
                left: if column > 0 { 8.0 } else { 0.0 },
                right: if column + 1 < count { 8.0 } else { 0.0 },
                top: if header { 0.0 } else { 8.0 },
                bottom: 8.0,
            });
        if header {
            style = style.justify(aqua_ui::JustifyContent::END);
        }
        if continues {
            style = style.hsla_border(
                Insets {
                    bottom: 1.0,
                    ..Insets::default()
                },
                theme.colors.line.to_reference_paint(),
                false,
            );
        }
        let mut cell = ui::Container::column().style(style);
        if let (Some(value), Some(id)) = (cells.get(column), ids.get(column)) {
            let mut order = order.to_vec();
            order.push(column as u64);
            cell = cell.child(
                interactive_leaf(
                    &value.spans,
                    body,
                    LeafSource {
                        document,
                        id: *id,
                        order,
                        separator: if column == 0 { "\n" } else { "\t" },
                    },
                    LeafKind::TableCell { header },
                    opacity.get(column).cloned().unwrap_or_default(),
                )
                .map_err(PresenterError::Inline)?
                .element
                .with_key(text_key(*id)),
            );
        }
        let role = if header {
            aqua_core::Role::ColumnHeader
        } else {
            aqua_core::Role::Cell
        };
        grid = grid.child(cell.build().role(role).collection_semantics(
            aqua_core::CollectionSemantics {
                column_index: Some(column),
                ..aqua_core::CollectionSemantics::default()
            },
        ));
    }
    Ok(grid.build().role(aqua_core::Role::Row))
}

#[cfg(test)]
#[path = "../../../tests/markdown/projected.rs"]
mod tests;
