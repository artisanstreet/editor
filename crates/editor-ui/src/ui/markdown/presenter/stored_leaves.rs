use super::super::diagram::Diagram;
use super::super::fence::Fence;
use super::super::leaf::{InlineTexts, Keeper, LeafBody, LeafParts, RichBlock};
use super::super::projected::{LeafRender, LeafSlots, leaf_order, render_leaf};
use super::super::visual::BodyContext;
use super::super::worker::Services;
use super::super::{CodeFence, stored};
use super::{
    BodyServices, MarkdownPresenter, PresenterError, RevealSlot, SelectionPlace,
    StoredProjectedLeaf, StoredProjectedMarkdown,
};
use crate::ui::theme::ArtisanTheme;
use aqua_text::document::{SelectionSource, SelectionSourceId};
use aqua_ui::collection_runtime::{SelectionBatchOwner, SelectionSourceBatch};
use std::rc::Rc;
use std::sync::Arc;

struct StoredKeeper<'a> {
    presenter: &'a MarkdownPresenter,
    owner: &'a str,
    row: usize,
    previous: Option<&'a Rc<RichBlock>>,
}

impl Keeper for StoredKeeper<'_> {
    fn kept(&self, fence: u64) -> Option<Rc<RichBlock>> {
        self.previous
            .filter(|known| known.identity.fence == fence)
            .map(Rc::clone)
    }

    fn identity(&self, _fence: &CodeFence, _ready: bool) -> u64 {
        self.presenter.new_rich_id()
    }

    fn diagram(&self, source: &Arc<str>) -> Rc<Diagram> {
        self.presenter
            .kept_diagram(Some(self.owner), self.row, source)
    }

    fn fence(&self, code: &CodeFence) -> Fence {
        self.presenter.kept_fence(Some(self.owner), self.row, code)
    }
}

impl MarkdownPresenter {
    pub fn release_stored_leaf(&self, id: &str, ordinal: usize) {
        self.release_links(id, ordinal);
        let removed = self
            .stored_leaves
            .borrow_mut()
            .remove(&(id.to_owned(), ordinal));
        if let Some(rich) = removed.as_ref().and_then(StoredProjectedLeaf::rich) {
            self.remove_rich(rich.identity.id);
        }
    }

    pub fn retire_stored_leaf(&self, id: &str, ordinal: usize) {
        self.release_stored_leaf(id, ordinal);
        self.diagrams.borrow_mut().remove(&(id.to_owned(), ordinal));
        let key = (Some(id.to_owned()), ordinal);
        self.drawings.borrow_mut().remove(&key);
        self.fences.borrow_mut().remove(&key);
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "preparing a stored leaf needs its owner, ordinal, leaf, theme and selection placement"
    )]
    pub fn prepare_stored_leaf(
        &mut self,
        owner: &stored::StoredOwner,
        id: &str,
        ordinal: usize,
        leaf: Rc<stored::StoredLeaf>,
        theme: &ArtisanTheme,
        place: SelectionPlace<'_>,
        mut source_id: impl FnMut(usize) -> SelectionSourceId,
    ) -> Result<(), PresenterError> {
        if leaf.proof().owner() != id
            || usize::try_from(leaf.descriptor.ordinal).ok() != Some(ordinal)
            || !owner.leaf_is_current(leaf.proof())
        {
            return Err(PresenterError::Unavailable("stale stored leaf"));
        }
        self.engine = owner.engine().clone();
        let key = (id.to_owned(), ordinal);
        let previous = self.stored_leaves.get_mut().remove(&key);
        let reusable = previous.filter(|entry| entry.selection_batch.document() == place.document);
        let entry = match reusable {
            Some(entry) if Rc::ptr_eq(&entry.leaf, &leaf) && entry.prefix == place.order => {
                if entry.shows_source == entry.body.fence().is_some() {
                    self.stored_leaves.get_mut().insert(key, entry);
                    return Ok(());
                }
                Some(entry)
            }
            reusable => reusable,
        };
        let known = entry.as_ref();
        let body = LeafBody::prepare(
            Some(&leaf.content),
            &StoredKeeper {
                presenter: self,
                owner: id,
                row: ordinal,
                previous: known.and_then(StoredProjectedLeaf::rich),
            },
        );
        let (batch_owner, revision) = match known
            .filter(|entry| entry.leaf.source() == leaf.source())
            .map(|entry| &entry.selection_batch)
        {
            Some(batch) => (
                batch.owner(),
                batch.revision().checked_add(1).unwrap_or_else(|| {
                    unreachable!(
                        "invariant: selection revisions fit in u64 for {id} leaf {ordinal}"
                    )
                }),
            ),
            None => (SelectionBatchOwner::new(), 1),
        };
        let texts = InlineTexts::default();
        let sources = LeafParts {
            context: &leaf.context,
            table_continues: leaf.table_continues,
            content: &leaf.content,
            body: &body,
            texts: &texts,
        }
        .selection(theme, &leaf_order(place.order, ordinal), &mut source_id)?;
        let next = StoredProjectedLeaf {
            leaf,
            prefix: place.order.to_vec(),
            shows_source: body.fence().is_some(),
            selection_batch: Arc::new(SelectionSourceBatch::new(
                place.document,
                batch_owner,
                revision,
                sources.into(),
            )),
            body,
            texts,
        };
        let replaced = known
            .and_then(StoredProjectedLeaf::rich)
            .map(|rich| rich.identity.id)
            .filter(|id| next.rich().is_none_or(|rich| rich.identity.id != *id));
        self.stored_leaves.get_mut().insert(key, next);
        if let Some(replaced) = replaced {
            self.remove_rich(replaced);
        }
        Ok(())
    }

    pub fn render_stored_leaf(
        &self,
        owner: &stored::StoredOwner,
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
        let document = entry.selection_batch.document();
        let block = |leaf: &LeafBody, sources: &[SelectionSource]| {
            self.render_block_leaf(
                leaf,
                (id, ordinal),
                body,
                document,
                sources,
                services,
                Services {
                    engine: &self.engine,
                    wake: &self.waker,
                },
            )
        };
        let reveal = self.reveal(id, ordinal);
        let (element, geometry) = render_leaf(
            &entry.parts(),
            ordinal,
            LeafSlots {
                sources: entry.selection_batch.sources(),
                start: slot.start,
                last: slot.last,
            },
            LeafRender {
                body,
                place: SelectionPlace {
                    document,
                    order: &entry.prefix,
                },
                reveal: reveal.as_deref(),
                batch_owner: entry.selection_batch.owner(),
                block: Some(&block),
            },
        )?;
        let element = self.linked_media(
            id,
            ordinal,
            super::paragraph(&entry.leaf.content),
            element,
            body.theme,
            services,
        )?;
        Ok(StoredProjectedMarkdown {
            element,
            selection_batch: Arc::clone(&entry.selection_batch),
            geometry,
            proof: entry.leaf.proof().clone(),
        })
    }
}
