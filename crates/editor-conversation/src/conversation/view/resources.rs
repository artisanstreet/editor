use crate::conversation::content::SourceField;
use crate::conversation::presentation::PresentationScope;
use aqua_text::document::SelectionSource;
use aqua_text::document::{SelectionDocumentId, SelectionSourceId};
use aqua_ui::collection::{BatchedCollectionRow, SelectionBatchOwner, SelectionSourceBatch};
use std::collections::HashMap;
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ResourceKey {
    Source(artisan_api::ItemId, SourceField),
    Questions(artisan_api::ItemId),
    QuestionDetail(artisan_api::ItemId),
}

#[derive(Debug, thiserror::Error)]
pub enum BatchRowError {
    #[error("the conversation presentation belongs to another thread or host")]
    StaleScope,
    #[error("the selection document of {key:?} changed without releasing its owner")]
    DocumentChanged { key: ResourceKey },
}

struct ResourceBatch {
    source: Option<SelectionSource>,
    batch: Arc<SelectionSourceBatch>,
}

#[derive(Default)]
pub struct ResourceBatches {
    scope: Option<PresentationScope>,
    entries: HashMap<ResourceKey, ResourceBatch>,
}

impl std::fmt::Debug for ResourceBatches {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResourceBatches").finish_non_exhaustive()
    }
}

pub(crate) fn batch_sources(
    batch: &SelectionSourceBatch,
) -> impl Iterator<Item = (SelectionDocumentId, SelectionSourceId)> {
    batch
        .sources()
        .iter()
        .map(|source| (batch.document(), source.id))
}

pub(crate) fn order_in<'a>(
    batches: impl IntoIterator<Item = &'a Arc<SelectionSourceBatch>>,
    source: SelectionSourceId,
) -> Option<Vec<u64>> {
    batches
        .into_iter()
        .flat_map(|batch| batch.sources())
        .find(|known| known.id == source)
        .map(|known| known.order.clone())
}

pub(crate) fn release_sources(
    app: &mut aqua::UiApp,
    sources: impl IntoIterator<Item = (SelectionDocumentId, SelectionSourceId)>,
) {
    let mut sources: Vec<_> = sources.into_iter().collect();
    sources.sort_unstable_by_key(|(document, _)| document.0);
    for shared in sources.chunk_by(|(left, _), (right, _)| left == right) {
        if let [(document, _), ..] = shared {
            app.unregister_selection_sources_in(
                *document,
                shared.iter().map(|(_, source)| *source),
            );
        }
    }
}

pub(crate) fn release_batches(app: &mut aqua::UiApp, batches: &[Arc<SelectionSourceBatch>]) {
    for batch in batches {
        app.release_selection_batch_owner(batch.document(), batch.owner());
    }
    release_sources(app, batches.iter().flat_map(|batch| batch_sources(batch)));
}

fn same_source(left: Option<&SelectionSource>, right: Option<&SelectionSource>) -> bool {
    match (left, right) {
        (Some(a), Some(b)) => {
            a.id == b.id
                && a.order == b.order
                && a.text == b.text
                && a.separator == b.separator
                && a.copies == b.copies
        }
        (None, None) => true,
        _ => false,
    }
}

impl ResourceBatches {
    pub(crate) fn set_scope(&mut self, scope: &PresentationScope) -> bool {
        if self.scope.as_ref().is_some_and(|current| current != scope) {
            return false;
        }
        self.scope = Some(scope.clone());
        true
    }

    pub(crate) fn take_releases(&mut self) -> Vec<Arc<SelectionSourceBatch>> {
        self.scope = None;
        self.entries.drain().map(|(_, entry)| entry.batch).collect()
    }

    pub(super) fn selection_order(&self, source: SelectionSourceId) -> Option<Vec<u64>> {
        order_in(self.entries.values().map(|entry| &entry.batch), source)
    }

    pub(crate) fn retain_deferred(
        &mut self,
        keep: &std::collections::HashSet<ResourceKey>,
    ) -> Vec<Arc<SelectionSourceBatch>> {
        let (released, kept): (HashMap<_, _>, HashMap<_, _>) = std::mem::take(&mut self.entries)
            .into_iter()
            .partition(|(key, _)| !keep.contains(key));
        self.entries = kept;
        released.into_values().map(|entry| entry.batch).collect()
    }

    pub fn rebind(&mut self, app: &mut aqua::UiApp, scope: Option<PresentationScope>) {
        if self.scope != scope {
            self.clear(app);
            self.scope = scope;
        }
    }

    pub fn row(
        &mut self,
        scope: &PresentationScope,
        key: ResourceKey,
        document: SelectionDocumentId,
        view: editor_sources::ContentView,
    ) -> Result<BatchedCollectionRow, BatchRowError> {
        if self.scope.as_ref() != Some(scope) {
            return Err(BatchRowError::StaleScope);
        }
        if self
            .entries
            .get(&key)
            .is_some_and(|entry| entry.batch.document() != document)
        {
            return Err(BatchRowError::DocumentChanged { key });
        }
        let source = view.selection;
        let changed = self.entries.get(&key).is_none_or(|entry| {
            entry.batch.document() != document
                || !same_source(entry.source.as_ref(), source.as_ref())
        });
        if changed {
            let (owner, revision) = self.entries.get(&key).map_or_else(
                || (SelectionBatchOwner::new(), 0),
                |entry| (entry.batch.owner(), entry.batch.revision().wrapping_add(1)),
            );
            let sources: Arc<[SelectionSource]> =
                source.clone().into_iter().collect::<Vec<_>>().into();
            let batch = Arc::new(SelectionSourceBatch::new(
                document, owner, revision, sources,
            ));
            self.entries
                .insert(key.clone(), ResourceBatch { source, batch });
        }
        let entry = self
            .entries
            .get(&key)
            .expect("invariant: a source batch is recorded before its row is returned");
        Ok(BatchedCollectionRow {
            element: view.element,
            batches: vec![Arc::clone(&entry.batch)],
        })
    }

    pub fn clear(&mut self, app: &mut aqua::UiApp) {
        release_batches(app, &self.take_releases());
    }
}
