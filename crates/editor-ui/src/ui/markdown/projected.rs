use super::leaf::{LeafBody, LeafParts};
use super::mentions::MessageMarks;
use super::presenter::{PresenterError, ProjectedGeometry, ProjectedTextLeaf, SelectionPlace};
use super::reveal::PreparedReveal;
use super::source_index::{normalize_leaf, normalize_live_leaf, normalize_message_leaf};
use super::visual::{BodyContext, BodyTone, LeafKind, PreparedInline, interactive_leaf, raw_leaf};
use super::{
    Block, BlockShape, IndexedLeafContent, LeafSpacing, MarkdownIndexError, ShapedSource,
    TableAlignment,
};
use crate::ui::theme::ProseTypography;
use aqua_core::Insets;
use aqua_text::document::{SelectionDocumentId, SelectionSource, SelectionSourceId};
use aqua_text::{FontFamily, FontWeight, TextStyle};
use aqua_ui::collection_runtime::SelectionBatchOwner;
use aqua_ui::element::{Element, ui};
use aqua_ui::style::{Length, Style};
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

type BlockView<'a> = dyn Fn(&LeafBody, &[SelectionSource]) -> Result<Element, PresenterError> + 'a;

#[derive(Clone, Copy)]
pub(super) struct LeafRender<'a> {
    pub(super) body: BodyContext<'a>,
    pub(super) place: SelectionPlace<'a>,
    pub(super) reveal: Option<&'a PreparedReveal>,
    pub(super) batch_owner: SelectionBatchOwner,
    pub(super) block: Option<&'a BlockView<'a>>,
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
    texts: &'a [Rc<PreparedInline>],
    text_key: &'a dyn Fn(SelectionSourceId) -> String,
    opacity: &'a [Vec<aqua_core::scene::TextOpacityRange>],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct LeafKey {
    signature: u64,
    live_tail: Option<u64>,
}

pub(super) struct ProjectedDocument {
    pub(super) shape: Arc<ShapedSource>,
    pub(super) marks: Option<MessageMarks>,
    pub(super) streaming: bool,
}

pub(super) struct NormalLeaf {
    pub(super) content: Option<IndexedLeafContent>,
    pub(super) mentions: Vec<artisan_mentions::MessageMention>,
}

impl ProjectedDocument {
    pub(super) fn len(&self) -> usize {
        self.shape.len()
    }

    fn live(&self, row: usize) -> bool {
        self.streaming && row + 1 == self.shape.len()
    }

    pub(super) fn key(&self, row: usize) -> Option<LeafKey> {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let signature = *self.shape.signatures().get(row)?;
        let live_tail = if self.live(row) {
            let range = self.shape.range(row)?;
            let mut hasher = DefaultHasher::new();
            self.shape
                .text(range.end..self.shape.source_bytes())
                .hash(&mut hasher);
            Some(hasher.finish())
        } else {
            None
        };
        Some(LeafKey {
            signature,
            live_tail,
        })
    }

    pub(super) fn normalize(&self, row: usize) -> Result<NormalLeaf, MarkdownIndexError> {
        let missing = || MarkdownIndexError::MissingLeaf { leaf: row };
        let view = self.shape.view(row).ok_or_else(missing)?;
        let range = view.leaf.source_range();
        let start = range.start;
        if self.live(row) && self.marks.is_none() {
            let tail = self.shape.text(start..self.shape.source_bytes());
            return Ok(NormalLeaf {
                content: normalize_live_leaf(&view, &tail)?,
                mentions: Vec::new(),
            });
        }
        let source = self.shape.text(range);
        let (mut content, mentions) = match &self.marks {
            Some(marks) => {
                let leaf = normalize_message_leaf(
                    &view,
                    start,
                    &source,
                    marks.vocabulary(),
                    marks.images(),
                )?;
                (leaf.content, leaf.mentions)
            }
            None => (normalize_leaf(&view, start, &source)?, Vec::new()),
        };
        if let Some(command) = self.shape.command().filter(|_| row == 0) {
            super::mentions::mark_command(command, &mut content);
        }
        Ok(NormalLeaf {
            content: Some(content),
            mentions,
        })
    }

    pub(super) fn mentions(
        &self,
        row: usize,
        marks: &MessageMarks,
    ) -> Result<Vec<artisan_mentions::MessageMention>, MarkdownIndexError> {
        let view = self
            .shape
            .view(row)
            .ok_or(MarkdownIndexError::MissingLeaf { leaf: row })?;
        let range = view.leaf.source_range();
        super::mentions::leaf_mentions(
            &view,
            range.start,
            &self.shape.text(range),
            marks.vocabulary(),
            marks.images(),
        )
    }

    pub(super) fn quotes(&self, row: usize) -> Option<usize> {
        Some(self.shape.context(row)?.quote_depth)
    }

    pub(super) fn depth(&self, row: usize) -> Option<usize> {
        Some(self.shape.context(row)?.lists.len())
    }

    pub(super) fn range(&self, row: usize) -> Option<Range<usize>> {
        self.shape.range(row)
    }
}

pub(super) fn unsettled_leaf(
    row: usize,
    batch_owner: SelectionBatchOwner,
) -> (Element, ProjectedGeometry) {
    let frame_key = format!("markdown-reveal-frame-{batch_owner:?}-{row}");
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
}

pub(super) fn leaf_order(prefix: &[u64], row: usize) -> Vec<u64> {
    let mut order = prefix.to_vec();
    order.push(row as u64);
    order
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
pub(super) fn render_leaf(
    target: &LeafParts<'_>,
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
        place: SelectionPlace { document, .. },
        reveal,
        batch_owner,
        block,
    } = render;
    let theme = body.theme;
    let quote_depth = target.context.quote_depth;
    let body = if quote_depth > 0 {
        body.with_tone(BodyTone::Muted)
    } else {
        body
    };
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
    let texts = target.texts.themed(target.content, theme, target_sources);
    let whole_text = |body: BodyContext<'_>, kind: LeafKind| {
        let (Some(text), Some(opacity)) = (texts.first(), opacity.first()) else {
            return Err(PresenterError::Unavailable("projected text selection"));
        };
        Ok(
            interactive_leaf(Rc::clone(text), body, document, kind, opacity.clone())
                .map_err(PresenterError::Inline)?
                .with_key(text_key(text.source.id)),
        )
    };
    let content = match target.content {
        IndexedLeafContent::Block(Block::Paragraph { .. }) => whole_text(body, LeafKind::Prose)?,
        IndexedLeafContent::Block(Block::Heading { level, .. }) => whole_text(
            body.with_tone(BodyTone::Foreground),
            LeafKind::Heading(*level),
        )?,
        IndexedLeafContent::Block(Block::Html { .. }) => raw_leaf(
            target_sources
                .first()
                .ok_or(PresenterError::Unavailable("projected HTML selection"))?,
            theme,
            body.tone,
            document,
        ),
        IndexedLeafContent::TableRow {
            header, alignments, ..
        } => table_row(
            body,
            CellLeaves {
                document,
                texts: &texts,
                text_key: &text_key,
                opacity: &opacity,
            },
            *header,
            target.table_continues,
            alignments,
        )?,
        IndexedLeafContent::Block(Block::Code(_)) => {
            if target
                .body
                .fence()
                .is_some_and(super::fence::Fence::has_colors)
                && body.on_color.is_none()
            {
                return Err(PresenterError::Unavailable("code color actions"));
            }
            block.ok_or(PresenterError::Unavailable("projected rich or code block"))?(
                target.body,
                target_sources,
            )?
        }
        IndexedLeafContent::Block(Block::List { .. } | Block::Table(_)) => {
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
) -> Result<Element, PresenterError> {
    let theme = body.theme;
    let CellLeaves {
        document,
        texts,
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
        if let Some(text) = texts.get(column) {
            cell = cell.child(
                interactive_leaf(
                    Rc::clone(text),
                    body,
                    document,
                    LeafKind::TableCell { header },
                    opacity.get(column).cloned().unwrap_or_default(),
                )
                .map_err(PresenterError::Inline)?
                .with_key(text_key(text.source.id)),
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
