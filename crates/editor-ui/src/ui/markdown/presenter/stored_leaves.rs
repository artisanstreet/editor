use super::super::projected::{LeafRender, LeafSlots};
use super::super::visual::BodyContext;
use super::super::{Block, CodeFence};
use super::{
    BodyServices, MarkdownPresenter, PreparationProof, PresenterError, RetainedRich, RevealSlot,
    SelectionPlace, StoredProjectedLeaf, StoredProjectedMarkdown, code_card,
};
use crate::ui::rich::{self, RichFence};
use crate::ui::theme::ArtisanTheme;
use aqua_text::document::{SelectionDocumentId, SelectionSource, SelectionSourceId};
use aqua_ui::collection_runtime::{SelectionBatchOwner, SelectionSourceBatch};
use std::rc::Rc;
use std::sync::Arc;

impl MarkdownPresenter {
    pub(super) fn leaf_is_current(&self, row: usize, proof: &PreparationProof) -> bool {
        self.projected.is_some()
            && self
                .leaf_proofs
                .get(row)
                .is_some_and(|(_, current)| Arc::ptr_eq(current, &proof.0))
    }

    pub fn release_stored_leaf(&self, id: &str, ordinal: usize) {
        self.release_links(id, ordinal);
        let removed = self
            .stored_leaves
            .borrow_mut()
            .remove(&(id.to_owned(), ordinal));
        if let Some(rich) = removed.and_then(|entry| entry.rich) {
            self.remove_rich(rich.id);
        }
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "preparing a stored leaf needs its owner, ordinal, leaf, theme and selection placement"
    )]
    pub fn prepare_stored_leaf(
        &mut self,
        owner: &super::super::stored::StoredOwner,
        id: &str,
        ordinal: usize,
        leaf: Rc<super::super::stored::StoredLeaf>,
        theme: &ArtisanTheme,
        document: SelectionDocumentId,
        prefix: &[u64],
        mut source_id: impl FnMut(usize) -> SelectionSourceId,
    ) -> Result<(), PresenterError> {
        if leaf.proof().owner() != id
            || usize::try_from(leaf.descriptor.ordinal).ok() != Some(ordinal)
            || !owner.leaf_is_current(leaf.proof())
        {
            return Err(PresenterError::Unavailable("stale stored leaf"));
        }
        let key = (id.to_owned(), ordinal);
        let cached = self
            .stored_leaves
            .get_mut()
            .get(&key)
            .filter(|entry| entry.selection_batch.document() == document);
        if cached.is_some_and(|entry| Rc::ptr_eq(&entry.leaf, &leaf) && entry.prefix == prefix) {
            return Ok(());
        }
        let (selection_owner, revision) =
            match cached.filter(|entry| entry.leaf.source() == leaf.source()) {
                Some(entry) => {
                    let batch = &entry.selection_batch;
                    let revision = batch.revision().checked_add(1).unwrap_or_else(|| {
                        unreachable!(
                            "invariant: selection revisions fit in u64 for {id} leaf {ordinal}"
                        )
                    });
                    (batch.owner(), revision)
                }
                None => (SelectionBatchOwner::new(), 1),
            };
        let mut rich = None;
        let mut fallback_note = None;
        let mut rich_without_source = false;
        let mut fence = None;
        if let super::super::IndexedLeafContent::Block(Block::Code(code)) = &leaf.content {
            if let Some(prepared) =
                rich::prepare(code.language.as_deref(), &code.source, code.closed)
            {
                rich_without_source =
                    matches!(prepared, RichFence::Ready(_) | RichFence::Pending { .. });
                if let RichFence::Invalid { note } = &prepared {
                    fallback_note = Some(note.clone());
                }
                let id = self.next_rich_id;
                self.next_rich_id = self.next_rich_id.wrapping_add(1);
                rich = Some(RetainedRich {
                    id,
                    source: code.clone(),
                    prepared,
                });
            }
            rich_without_source |= code.diagram.is_some();
            if !rich_without_source {
                fence = Some(super::super::fence::Fence::new(code));
            }
        }
        let (sources, bytes) = super::super::projected::stored_leaf_sources(
            &leaf,
            ordinal,
            theme,
            prefix,
            &mut source_id,
            fence.as_ref(),
            rich_without_source,
        )?;
        let bytes = bytes.saturating_add(rich.as_ref().map_or(0, |rich| {
            size_of::<RetainedRich>()
                + rich.source.source.capacity()
                + rich.source.language.as_ref().map_or(0, String::capacity)
                + rich.prepared.resident_bytes()
        }));
        if bytes > super::super::stored::PREPARED_BYTES / 2 {
            return Err(PresenterError::Unavailable(
                "Markdown leaf exceeds its normalized-memory budget; open the full source",
            ));
        }
        let selection_batch = Arc::new(SelectionSourceBatch::new(
            document,
            selection_owner,
            revision,
            sources,
        ));
        let previous = self.stored_leaves.get_mut().insert(
            key,
            StoredProjectedLeaf {
                leaf,
                prefix: prefix.to_vec(),
                selection_batch,
                fence,
                rich,
                fallback_note,
            },
        );
        if let Some(previous) = previous.and_then(|entry| entry.rich) {
            self.remove_rich(previous.id);
        }
        Ok(())
    }

    pub fn render_stored_leaf(
        &self,
        owner: &super::super::stored::StoredOwner,
        id: &str,
        ordinal: usize,
        slot: RevealSlot,
        body: BodyContext<'_>,
        services: BodyServices<'_>,
    ) -> Result<StoredProjectedMarkdown, PresenterError> {
        let entries = self.stored_leaves.borrow();
        let entry = entries
            .get(&(id.to_owned(), ordinal))
            .ok_or(PresenterError::Unavailable("unprepared stored leaf"))?;
        if !owner.leaf_is_current(entry.leaf.proof()) {
            return Err(PresenterError::Unavailable("stale stored leaf"));
        }
        let rich = |index: usize, fence: &CodeFence| {
            if fence.diagram.is_some() {
                return Ok(self.render_diagram(
                    id,
                    index,
                    fence,
                    body.theme,
                    services.invalidate,
                    services.code,
                ));
            }
            self.render_rich(
                entry
                    .rich
                    .as_ref()
                    .ok_or(PresenterError::Unavailable("nested rich block"))?,
                id,
                body,
                services,
            )
        };
        let ordinary = |row: usize,
                        fence: &super::super::fence::Fence,
                        sources: &[SelectionSource],
                        note: Option<&editor_core::Problem>| {
            code_card(
                fence,
                &format!("{id}-code-{row}"),
                body,
                entry.selection_batch.document(),
                sources,
                services.code,
                note,
            )
        };
        let reveal = self
            .reveals
            .borrow()
            .get(id)
            .and_then(|rows| rows.get(&ordinal))
            .cloned();
        let (element, geometry) = super::super::projected::render_stored_leaf(
            &entry.leaf,
            ordinal,
            LeafSlots {
                sources: entry.selection_batch.sources(),
                start: slot.start,
                last: slot.last,
            },
            entry.fence.as_ref(),
            entry.fallback_note.as_ref(),
            LeafRender {
                body,
                place: SelectionPlace {
                    document: entry.selection_batch.document(),
                    order: &entry.prefix,
                },
                reveal: reveal.as_deref(),
                batch_owner: entry.selection_batch.owner(),
                rich: Some(&rich),
                ordinary: Some(&ordinary),
            },
        )?;
        let spans =
            if let super::super::IndexedLeafContent::Block(Block::Paragraph { spans, .. }) =
                &entry.leaf.content
            {
                Some(spans.as_slice())
            } else {
                None
            };
        let element = self.linked_media(id, ordinal, spans, element, body.theme, services)?;
        Ok(StoredProjectedMarkdown {
            element,
            selection_batch: Arc::clone(&entry.selection_batch),
            geometry,
            proof: entry.leaf.proof().clone(),
        })
    }
}
