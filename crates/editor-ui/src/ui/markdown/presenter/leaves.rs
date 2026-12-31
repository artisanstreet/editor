use super::super::diagram::Diagram;
use super::super::fence::Fence;
use super::super::leaf::{InlineTexts, Keeper, LeafBody, LeafParts, RichBlock};
use super::super::mentions::MessageMarks;
use super::super::projected::{LeafKey, ProjectedDocument, leaf_order};
use super::super::worker::Services;
use super::super::{CodeFence, IndexedLeafContent, Span};
use super::{MarkdownPresenter, PresenterError, SelectionPlace};
use crate::ui::theme::ArtisanTheme;
use aqua_text::document::{
    SelectionDocument, SelectionDocumentId, SelectionSource, SelectionSourceId,
};
use aqua_ui::collection_runtime::{SelectionBatchOwner, SelectionSourceBatch};
use std::cell::RefCell;
use std::rc::{Rc, Weak};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct LeafStamp {
    key: LeafKey,
    mentions: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CopyStamp {
    leaf: LeafStamp,
    undrawable: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RowProof {
    owner: SelectionBatchOwner,
    stamp: LeafStamp,
}

#[derive(Clone, Debug)]
pub struct CopiedText {
    pub separator: Arc<str>,
    pub text: Arc<str>,
}

pub(super) struct PreparedLeaf {
    pub(super) content: Option<IndexedLeafContent>,
    pub(super) body: LeafBody,
    texts: InlineTexts,
    batch: RefCell<Option<LeafBatch>>,
}

impl PreparedLeaf {
    pub(super) fn paragraph(&self) -> Option<&[Span]> {
        super::paragraph(self.content.as_ref()?)
    }
}

pub struct LeafLease {
    _leaf: Rc<PreparedLeaf>,
}

impl std::fmt::Debug for LeafLease {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LeafLease").finish_non_exhaustive()
    }
}

struct LeafBatch {
    document: SelectionDocumentId,
    prefix: Vec<u64>,
    shows_source: bool,
    batch: Arc<SelectionSourceBatch>,
}

impl LeafBatch {
    fn shows(&self, shows_source: bool, place: SelectionPlace<'_>) -> bool {
        self.shows_source == shows_source
            && self.document == place.document
            && self.prefix == place.order
    }
}

pub(super) struct LeafSlot {
    stamp: Option<LeafStamp>,
    leaf: Weak<PreparedLeaf>,
    pub(super) owner: SelectionBatchOwner,
    revision: u64,
    rich: Option<Rc<RichBlock>>,
}

impl LeafSlot {
    fn new() -> Self {
        Self {
            stamp: None,
            leaf: Weak::new(),
            owner: SelectionBatchOwner::new(),
            revision: 0,
            rich: None,
        }
    }

    fn key(&self) -> Option<LeafKey> {
        self.stamp.map(|stamp| stamp.key)
    }
}

fn mention_hash(mentions: &[artisan_mentions::MessageMention]) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    mentions.hash(&mut hasher);
    hasher.finish()
}

struct RowKeeper<'a> {
    presenter: &'a MarkdownPresenter,
    document: &'a ProjectedDocument,
    row: usize,
}

impl Keeper for RowKeeper<'_> {
    fn kept(&self, fence: u64) -> Option<Rc<RichBlock>> {
        self.presenter.kept_rich(self.document, self.row, fence)
    }

    fn identity(&self, fence: &CodeFence, ready: bool) -> u64 {
        self.presenter
            .leaves
            .borrow()
            .get(&self.row)
            .and_then(|slot| slot.rich.as_ref())
            .map(|rich| &rich.identity)
            .filter(|rich| rich.language == fence.language && (ready || !rich.ready))
            .map_or_else(|| self.presenter.new_rich_id(), |rich| rich.id)
    }

    fn diagram(&self, source: &Arc<str>) -> Rc<Diagram> {
        self.presenter.kept_diagram(None, self.row, source)
    }

    fn fence(&self, code: &CodeFence) -> Fence {
        self.presenter.kept_fence(None, self.row, code)
    }
}

impl MarkdownPresenter {
    pub(super) fn new_rich_id(&self) -> u64 {
        let id = self.next_rich_id.get();
        self.next_rich_id.set(id.wrapping_add(1));
        id
    }

    pub(super) fn kept_diagram(
        &self,
        owner: Option<&str>,
        row: usize,
        source: &Arc<str>,
    ) -> Rc<Diagram> {
        let mut drawings = self.drawings.borrow_mut();
        let key = (owner.map(str::to_owned), row);
        if let Some(known) = drawings.get(&key).filter(|known| known.source() == source) {
            return Rc::clone(known);
        }
        let diagram = Rc::new(Diagram::new(source));
        drawings.insert(key, Rc::clone(&diagram));
        diagram
    }

    pub(super) fn kept_fence(&self, owner: Option<&str>, row: usize, code: &CodeFence) -> Fence {
        let mut fences = self.fences.borrow_mut();
        let key = (owner.map(str::to_owned), row);
        let services = Services {
            engine: &self.engine,
            wake: &self.waker,
        };
        let fence = Fence::new(code, services, fences.get(&key));
        fences.insert(key, fence.clone());
        fence
    }

    fn kept_rich(
        &self,
        document: &ProjectedDocument,
        row: usize,
        fence: u64,
    ) -> Option<Rc<RichBlock>> {
        let mut leaves = self.leaves.borrow_mut();
        let identical = |rich: &Rc<RichBlock>| rich.identity.fence == fence;
        if let Some(own) = leaves
            .get(&row)
            .and_then(|slot| slot.rich.as_ref())
            .filter(|rich| identical(rich))
        {
            return Some(Rc::clone(own));
        }
        let mut displaced = self.displaced.borrow_mut();
        if let Some(at) = displaced.iter().position(identical) {
            return Some(displaced.swap_remove(at));
        }
        leaves
            .iter_mut()
            .find(|(other, slot)| {
                **other != row
                    && slot.key() != document.key(**other)
                    && slot.rich.as_ref().is_some_and(identical)
            })
            .and_then(|(_, slot)| slot.rich.take())
    }

    pub(super) fn projected_document(&self) -> Result<&ProjectedDocument, PresenterError> {
        self.projected
            .as_ref()
            .ok_or(PresenterError::Unavailable("unprepared"))
    }

    pub(super) fn leaf(&self, row: usize) -> Result<Rc<PreparedLeaf>, PresenterError> {
        let document = self.projected_document()?;
        let key = document
            .key(row)
            .ok_or(PresenterError::Unavailable("projected row"))?;
        if let Some(shown) = self.shown_leaf(row, key) {
            return Ok(shown);
        }
        let normal = document.normalize(row)?;
        let body = LeafBody::prepare(
            normal.content.as_ref(),
            &RowKeeper {
                presenter: self,
                document,
                row,
            },
        );
        let rich = match &body {
            LeafBody::Rich(rich) => Some(Rc::clone(rich)),
            LeafBody::Flow | LeafBody::Code { .. } | LeafBody::Diagram { .. } => None,
        };
        if !matches!(body, LeafBody::Diagram { .. }) {
            self.drawings.borrow_mut().remove(&(None, row));
        }
        if !matches!(body, LeafBody::Code { .. }) {
            self.fences.borrow_mut().remove(&(None, row));
        }
        let leaf = Rc::new(PreparedLeaf {
            content: normal.content,
            body,
            texts: InlineTexts::default(),
            batch: RefCell::default(),
        });
        let stamp = LeafStamp {
            key,
            mentions: mention_hash(&normal.mentions),
        };
        let replaced = {
            let mut leaves = self.leaves.borrow_mut();
            let slot = leaves.entry(row).or_insert_with(LeafSlot::new);
            slot.stamp = Some(stamp);
            slot.leaf = Rc::downgrade(&leaf);
            let kept = rich.as_ref().map(|rich| rich.identity.id);
            std::mem::replace(&mut slot.rich, rich).filter(|rich| kept != Some(rich.identity.id))
        };
        self.displaced.borrow_mut().extend(replaced);
        Ok(leaf)
    }

    fn shown_leaf(&self, row: usize, key: LeafKey) -> Option<Rc<PreparedLeaf>> {
        let leaves = self.leaves.borrow();
        let slot = leaves.get(&row).filter(|slot| slot.key() == Some(key))?;
        slot.leaf.upgrade()
    }

    pub(super) fn lease(leaf: Rc<PreparedLeaf>) -> LeafLease {
        LeafLease { _leaf: leaf }
    }

    pub(super) fn row_proof(&self, row: usize) -> Result<RowProof, PresenterError> {
        let _leaf = self.leaf(row)?;
        self.known_proof(row)
            .ok_or(PresenterError::Unavailable("projected row"))
    }

    pub(super) fn known_proof(&self, row: usize) -> Option<RowProof> {
        let key = self.projected.as_ref()?.key(row)?;
        let leaves = self.leaves.borrow();
        let slot = leaves.get(&row)?;
        Some(RowProof {
            owner: slot.owner,
            stamp: slot.stamp.filter(|stamp| stamp.key == key)?,
        })
    }

    pub fn copy_stamp(&self, row: usize) -> Result<CopyStamp, PresenterError> {
        Ok(CopyStamp {
            leaf: self.leaf_stamp(row)?,
            undrawable: self
                .drawings
                .borrow()
                .get(&(None, row))
                .is_some_and(|drawing| drawing.failed()),
        })
    }

    fn leaf_stamp(&self, row: usize) -> Result<LeafStamp, PresenterError> {
        if let Some(proof) = self.known_proof(row) {
            return Ok(proof.stamp);
        }
        let document = self.projected_document()?;
        let mentions = match &document.marks {
            Some(marks) => document.mentions(row, marks)?,
            None => Vec::new(),
        };
        Ok(LeafStamp {
            key: document
                .key(row)
                .ok_or(PresenterError::Unavailable("projected row"))?,
            mentions: mention_hash(&mentions),
        })
    }

    pub fn leaf_sources(
        &self,
        row: usize,
        theme: &ArtisanTheme,
        place: SelectionPlace<'_>,
        mut source_id: impl FnMut(usize) -> SelectionSourceId,
    ) -> Result<Vec<SelectionSource>, PresenterError> {
        let document = self.projected_document()?;
        let key = document
            .key(row)
            .ok_or(PresenterError::Unavailable("projected row"))?;
        let order = leaf_order(place.order, row);
        if let Some(shown) = self.shown_leaf(row, key) {
            return self.parts(&shown, row).map_or_else(
                || Ok(Vec::new()),
                |parts| parts.selection(theme, &order, &mut source_id),
            );
        }
        let Some(content) = document.normalize(row)?.content else {
            return Ok(Vec::new());
        };
        let view = document
            .shape
            .view(row)
            .ok_or(PresenterError::Unavailable("projected row"))?;
        LeafParts {
            context: view.context,
            table_continues: view.table_continues,
            content: &content,
            body: &LeafBody::unshown(Some(&content), self.drawings.borrow().get(&(None, row))),
            texts: &InlineTexts::default(),
        }
        .selection(theme, &order, &mut source_id)
    }

    pub fn copied_text(
        &self,
        row: usize,
        theme: &ArtisanTheme,
        place: SelectionPlace<'_>,
    ) -> Result<Option<CopiedText>, PresenterError> {
        let mut line = 0;
        let sources = self.leaf_sources(row, theme, place, |_| {
            line += 1;
            SelectionSourceId(line)
        })?;
        let Some(separator) = sources.first().map(|first| Arc::clone(&first.separator)) else {
            return Ok(None);
        };
        let mut leaf = SelectionDocument::new();
        leaf.register_many(sources)
            .map_err(|source| PresenterError::Copy { leaf: row, source })?;
        leaf.select_all();
        Ok(Some(CopiedText {
            separator,
            text: leaf.selected_text().unwrap_or_default().into(),
        }))
    }

    pub(super) fn parts<'a>(&'a self, leaf: &'a PreparedLeaf, row: usize) -> Option<LeafParts<'a>> {
        let view = self.projected.as_ref()?.shape.view(row)?;
        Some(LeafParts {
            context: view.context,
            table_continues: view.table_continues,
            content: leaf.content.as_ref()?,
            body: &leaf.body,
            texts: &leaf.texts,
        })
    }

    pub(super) fn leaf_batch(
        &self,
        row: usize,
        leaf: &PreparedLeaf,
        theme: &ArtisanTheme,
        place: SelectionPlace<'_>,
        source_id: &mut dyn FnMut(usize, usize) -> SelectionSourceId,
    ) -> Result<Arc<SelectionSourceBatch>, PresenterError> {
        let shows_source = leaf.body.fence().is_some();
        if let Some(known) = leaf
            .batch
            .borrow()
            .as_ref()
            .filter(|known| known.shows(shows_source, place))
        {
            return Ok(Arc::clone(&known.batch));
        }
        let sources = match self.parts(leaf, row) {
            Some(parts) => parts.selection(theme, &leaf_order(place.order, row), &mut |index| {
                source_id(row, index)
            })?,
            None => Vec::new(),
        };
        let mut leaves = self.leaves.borrow_mut();
        let slot = leaves
            .get_mut(&row)
            .ok_or(PresenterError::Unavailable("projected row"))?;
        slot.revision = slot
            .revision
            .checked_add(1)
            .ok_or(PresenterError::Unavailable(
                "selection batch revision exhausted",
            ))?;
        let batch = Arc::new(SelectionSourceBatch::new(
            place.document,
            slot.owner,
            slot.revision,
            sources.into(),
        ));
        leaf.batch.replace(Some(LeafBatch {
            document: place.document,
            prefix: place.order.to_vec(),
            shows_source,
            batch: Arc::clone(&batch),
        }));
        Ok(batch)
    }

    pub(super) fn leaf_owner(&self, row: usize) -> Option<SelectionBatchOwner> {
        Some(self.leaves.borrow().get(&row)?.owner)
    }

    pub(super) fn adopt_marks(
        &self,
        document: &ProjectedDocument,
        marks: Option<&MessageMarks>,
    ) -> Result<(), PresenterError> {
        for (row, slot) in &mut *self.leaves.borrow_mut() {
            slot.stamp = match (slot.stamp, marks) {
                (Some(stamp), Some(marks))
                    if *row < document.shape.len()
                        && mention_hash(&document.mentions(*row, marks)?) == stamp.mentions =>
                {
                    Some(stamp)
                }
                (Some(_) | None, Some(_) | None) => None,
            };
        }
        Ok(())
    }

    pub(super) fn retire_rows(&self, count: usize) {
        for unclaimed in self.displaced.take() {
            self.remove_rich(unclaimed.identity.id);
        }
        let retired = self.leaves.borrow_mut().split_off(&count);
        self.displaced
            .borrow_mut()
            .extend(retired.into_values().filter_map(|slot| slot.rich));
        self.drawings
            .borrow_mut()
            .retain(|(owner, row), _| owner.is_some() || *row < count);
        self.fences
            .borrow_mut()
            .retain(|(owner, row), _| owner.is_some() || *row < count);
        self.diagrams
            .borrow_mut()
            .retain(|(_, row), _| *row < count);
    }

    pub(super) fn mentions_differ(&self, marks: &MessageMarks) -> Result<bool, PresenterError> {
        let document = self.projected_document()?;
        for (row, slot) in &*self.leaves.borrow() {
            if let Some(stamp) = slot.stamp
                && mention_hash(&document.mentions(*row, marks)?) != stamp.mentions
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(super) fn rich_blocks(&self) -> Vec<Rc<RichBlock>> {
        self.leaves
            .borrow()
            .values()
            .filter_map(|slot| slot.rich.clone())
            .chain(
                self.stored_leaves
                    .borrow()
                    .values()
                    .filter_map(|entry| entry.rich().cloned()),
            )
            .collect()
    }

    pub fn arrivals(&self) -> Vec<(usize, usize)> {
        self.leaves
            .borrow()
            .iter()
            .filter_map(|(row, slot)| Some((*row, slot.leaf.upgrade()?.body.arrivals())))
            .chain(
                self.stored_leaves
                    .borrow()
                    .iter()
                    .map(|((_, row), entry)| (*row, entry.body.arrivals())),
            )
            .filter(|(_, arrivals)| *arrivals > 0)
            .collect()
    }
}
