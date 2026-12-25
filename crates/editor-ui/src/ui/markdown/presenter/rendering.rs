use super::super::diagram::{Diagram, Shown, view};
use super::super::leaf::{LeafBody, RichBlock, fence_key};
use super::super::visual::{BodyContext, BodyTone, LeafKind, Sources, interactive_leaf, raw_leaf};
use super::super::worker::Services;
use super::super::{Block, Span};
use super::{
    BodyServices, MarkdownPresenter, PreparationProof, PresenterError, RenderedMarkdown, RichCall,
    SelectionPlace, code_card,
};
use crate::ui::kit::TextRole;
use crate::ui::rich::charts::{self};
use crate::ui::rich::{Prepared, RichFence};
use crate::ui::theme::{ArtisanTheme, ProseTypography};
use aqua_core::Insets;
use aqua_text::document::{SelectionDocumentId, SelectionSource, SelectionSourceId};
use aqua_ui::element::{Element, ui};
use aqua_ui::style::{Length, Style};
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use std::sync::Arc;

type RichQueues<'a> = HashMap<u64, VecDeque<&'a RichBlock>>;

#[derive(Clone, Copy)]
struct Flow<'a> {
    id: &'a str,
    body: BodyContext<'a>,
    order: &'a [u64],
    services: BodyServices<'a>,
}

struct Spacing {
    top: f32,
    bottom: f32,
}

impl Spacing {
    const fn even(margin: f32) -> Self {
        Self {
            top: margin,
            bottom: margin,
        }
    }
}

impl MarkdownPresenter {
    pub fn render(
        &self,
        id: &str,
        body: BodyContext<'_>,
        place: SelectionPlace<'_>,
        mut source_id: impl FnMut(usize) -> SelectionSourceId,
        services: BodyServices<'_>,
    ) -> Result<RenderedMarkdown, PresenterError> {
        let document = self
            .document
            .as_ref()
            .ok_or(PresenterError::Unavailable("unprepared"))?;
        let flow = Flow {
            id,
            body,
            order: place.order,
            services,
        };
        let mut column = ui::Container::column().width(Length::Pct(100.0));
        let mut collected = Vec::new();
        let mut sources = Sources {
            document: place.document,
            next_id: &mut source_id,
            collected: &mut collected,
        };
        let mut previous_bottom: f32 = 0.0;
        let mut previous_zeroes_follower = false;
        let mut rich_fences: RichQueues<'_> = HashMap::new();
        for leaf in &document.leaves {
            if let LeafBody::Rich(rich) = &leaf.body {
                rich_fences
                    .entry(rich.identity.fence)
                    .or_default()
                    .push_back(rich);
            }
        }
        for (index, block) in document.document.blocks().iter().enumerate() {
            let (spacing, element) =
                self.render_block(flow, index, block, &mut sources, &mut rich_fences)?;
            let gap = if index == 0 {
                0.0
            } else if previous_zeroes_follower {
                previous_bottom
            } else {
                previous_bottom.max(spacing.top)
            };
            column = column.child(
                ui::Container::column()
                    .width(Length::Pct(100.0))
                    .style(Style::new().padding_insets(Insets {
                        top: gap,
                        ..Insets::default()
                    }))
                    .child(element)
                    .build(),
            );
            previous_bottom = spacing.bottom;
            previous_zeroes_follower = matches!(block, Block::Heading { level: 2..=4, .. });
        }
        Ok(RenderedMarkdown {
            element: column.build(),
            selection_sources: collected,
            proof: PreparationProof(Arc::clone(&self.proof)),
        })
    }

    fn render_block(
        &self,
        flow: Flow<'_>,
        index: usize,
        block: &Block,
        sources: &mut Sources<'_>,
        rich_fences: &mut RichQueues<'_>,
    ) -> Result<(Spacing, Element), PresenterError> {
        let mut order = flow.order.to_vec();
        order.push(index as u64);
        let mut text = |spans: &[Span], body: BodyContext<'_>, kind: LeafKind| {
            let prepared = sources.inline(spans, body.theme, order.clone(), "\n\n");
            interactive_leaf(prepared, body, sources.document, kind, Vec::new())
                .map_err(PresenterError::Inline)
        };
        Ok(match block {
            Block::Paragraph { spans, .. } => {
                let element = text(spans, flow.body, LeafKind::Prose)?;
                (
                    Spacing::even(ProseTypography::PARAGRAPH_MARGIN_PX),
                    self.linked_media(
                        flow.id,
                        index,
                        Some(spans),
                        element,
                        flow.body.theme,
                        flow.services,
                    )?,
                )
            }
            Block::Code(fence) => {
                let Some(entry) = rich_fences
                    .get_mut(&fence_key(fence))
                    .and_then(VecDeque::pop_front)
                else {
                    return Err(PresenterError::Unavailable("code fence or rich fallback"));
                };
                (
                    Spacing::even(ProseTypography::FENCE_MARGIN_PX),
                    self.render_rich(entry, flow.id, flow.body, flow.services)?,
                )
            }
            Block::Heading { level, spans, .. } => {
                let element = text(
                    spans,
                    flow.body.with_tone(BodyTone::Foreground),
                    LeafKind::Heading(*level),
                )?;
                let heading = ProseTypography::heading(*level);
                (
                    Spacing {
                        top: heading.margin_top_px,
                        bottom: heading.margin_bottom_px,
                    },
                    element,
                )
            }
            Block::Html { source } => {
                let source = sources.raw(source, order, "\n");
                (
                    Spacing::even(ProseTypography::PARAGRAPH_MARGIN_PX),
                    raw_leaf(&source, flow.body.theme, flow.body.tone, sources.document),
                )
            }
            Block::List {
                ordered,
                start,
                items,
                ..
            } => (
                Spacing::even(ProseTypography::LIST_MARGIN_PX),
                super::super::list::render(*ordered, *start, items, flow.body, &order, sources)?,
            ),
            Block::Table(table) => (
                Spacing::even(ProseTypography::TABLE_MARGIN_PX),
                super::super::table_view::render(table, flow.body, &order, sources)?,
            ),
        })
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "a block leaf needs its place, its sources and both the drawing and the worker services"
    )]
    pub(super) fn render_block_leaf(
        &self,
        leaf: &LeafBody,
        (id, row): (&str, usize),
        body: BodyContext<'_>,
        document: SelectionDocumentId,
        sources: &[SelectionSource],
        services: BodyServices<'_>,
        worker: Services<'_>,
    ) -> Result<Element, PresenterError> {
        let code = |fence, note| {
            code_card(
                fence,
                &format!("{id}-code-{row}"),
                body,
                document,
                sources,
                services.code,
                note,
            )
        };
        match leaf {
            LeafBody::Code { fence, note } => code(fence, note.as_ref()),
            LeafBody::Rich(rich) => self.render_rich(rich, id, body, services),
            LeafBody::Diagram { diagram, .. } => match leaf.fence() {
                Some(fence) => code(fence, None),
                None => Ok(self.render_diagram(
                    (id, row),
                    diagram,
                    body.theme,
                    services.invalidate,
                    worker,
                )),
            },
            LeafBody::Flow => Err(PresenterError::Unavailable("projected rich or code block")),
        }
    }

    fn render_diagram(
        &self,
        (id, row): (&str, usize),
        diagram: &Diagram,
        theme: &ArtisanTheme,
        invalidate: &Rc<dyn Fn()>,
        worker: Services<'_>,
    ) -> Element {
        let block_id = format!("{id}-diagram-{row}");
        let state = Rc::clone(
            self.diagrams
                .borrow_mut()
                .entry((id.to_owned(), row))
                .or_insert_with(|| Rc::new(RefCell::new(view::DiagramState::new()))),
        );
        match diagram.show(theme, worker) {
            Shown::Ready { drawing, ink } => {
                view::view(theme, &block_id, drawing, ink, &state, invalidate)
            }
            Shown::Pending | Shown::Failed => view::pending(theme, &block_id, diagram.source()),
        }
    }

    pub(super) fn render_rich(
        &self,
        entry: &RichBlock,
        id: &str,
        body: BodyContext<'_>,
        services: BodyServices<'_>,
    ) -> Result<Element, PresenterError> {
        let theme = body.theme;
        let envelope = match &entry.prepared {
            RichFence::Ready(envelope) => envelope,
            RichFence::Pending { kind } => {
                return Ok(ui::Container::new()
                    .width(Length::Pct(100.0))
                    .child(crate::ui::rich::kit::text(
                        theme,
                        &format!("Drawing {kind}\u{2026}"),
                        TextRole::Label,
                        theme.colors.text_muted,
                    ))
                    .build());
            }
            RichFence::Invalid { .. } => {
                return Err(PresenterError::Unavailable("code fence or rich fallback"));
            }
        };
        if matches!(
            &envelope.block,
            Prepared::Model(_) | Prepared::Audio(_) | Prepared::ImageCompare(_)
        ) {
            self.media_invalidations
                .borrow_mut()
                .insert(id.to_owned(), Rc::clone(services.invalidate));
        }
        let call = RichCall {
            entry: &entry.identity,
            envelope,
            id,
            theme,
            glyph: services.glyph,
            invalidate: services.invalidate,
            heatmap: services.charts,
        };
        let element = match &envelope.block {
            Prepared::Model(model) => self.render_model(model, call)?,
            Prepared::Audio(block) => self.render_audio(block, call)?,
            Prepared::ImageCompare(model) => self.render_image_compare(model, call)?,
            Prepared::Stats(stats) => self.render_stats(stats, call),
            Prepared::Chart(charts::Prepared::Heatmap(spec)) => {
                self.render_heatmap_chart(spec, call)?
            }
            Prepared::Chart(charts::Prepared::Spans(layout)) => {
                self.render_spans_chart(layout, call)?
            }
            Prepared::Chart(charts::Prepared::Hierarchy(spec)) => {
                self.render_hierarchy_chart(spec, call)?
            }
            Prepared::Chart(charts::Prepared::Chart(style, model)) => {
                self.render_line_chart(style, model, call)?
            }
        };
        Ok(element)
    }
}
