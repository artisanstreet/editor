use super::super::mentions::MessageMarks;
use super::super::projected::ProjectedDocument;
use super::super::{DocumentBuilder, MarkdownEngine, ShapedSource};
use super::{MarkdownPresenter, PreparationProof, PresenterError, WholeDocument};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MentionRevision {
    Unchanged,
    Remarked,
}

impl MarkdownPresenter {
    pub fn prepare(
        &mut self,
        engine: &MarkdownEngine,
        source: &str,
    ) -> Result<PreparationProof, PresenterError> {
        let shape = self.shaped(source, None)?;
        self.prepare_with(engine, shape, None, false)
    }

    pub fn prepare_streaming(
        &mut self,
        engine: &MarkdownEngine,
        source: &str,
    ) -> Result<PreparationProof, PresenterError> {
        let shape = self.shaped(source, None)?;
        self.prepare_with(engine, shape, None, true)
    }

    pub fn prepare_shaped(
        &mut self,
        engine: &MarkdownEngine,
        shape: &Arc<ShapedSource>,
        streaming: bool,
    ) -> Result<PreparationProof, PresenterError> {
        self.prepare_with(engine, Arc::clone(shape), None, streaming)
    }

    pub fn prepare_message(
        &mut self,
        engine: &MarkdownEngine,
        source: &str,
        vocabulary: &Arc<artisan_mentions::MessageVocabulary>,
        images: usize,
    ) -> Result<PreparationProof, PresenterError> {
        let command = artisan_mentions::leading_command(source).and_then(|range| source.get(range));
        let shape = self.shaped(source, command)?;
        self.prepare_shaped_message(engine, &shape, vocabulary, images)
    }

    pub fn prepare_shaped_message(
        &mut self,
        engine: &MarkdownEngine,
        shape: &Arc<ShapedSource>,
        vocabulary: &Arc<artisan_mentions::MessageVocabulary>,
        images: usize,
    ) -> Result<PreparationProof, PresenterError> {
        let marks = MessageMarks::new(Arc::clone(vocabulary), images);
        self.prepare_with(engine, Arc::clone(shape), Some(marks), false)
    }

    pub fn reshape(
        &mut self,
        shape: &Arc<ShapedSource>,
        streaming: bool,
    ) -> Result<PreparationProof, PresenterError> {
        let marks = self.projected_document()?.marks.clone();
        let engine = self.engine.clone();
        self.prepare_with(&engine, Arc::clone(shape), marks, streaming)
    }

    #[must_use]
    pub fn streaming(&self) -> bool {
        self.projected
            .as_ref()
            .is_some_and(|document| document.streaming)
    }

    pub fn revise_mentions(
        &mut self,
        vocabulary: &Arc<artisan_mentions::MessageVocabulary>,
    ) -> Result<MentionRevision, PresenterError> {
        let Some(images) = self
            .projected
            .as_ref()
            .and_then(|document| Some(document.marks.as_ref()?.images()))
        else {
            return Ok(MentionRevision::Unchanged);
        };
        let marks = MessageMarks::new(Arc::clone(vocabulary), images);
        if self.mentions_differ(&marks)? {
            return Ok(MentionRevision::Remarked);
        }
        if let Some(document) = &mut self.projected {
            document.marks = Some(marks);
        }
        Ok(MentionRevision::Unchanged)
    }

    fn shaped(
        &self,
        source: &str,
        command: Option<&str>,
    ) -> Result<Arc<ShapedSource>, PresenterError> {
        Ok(match self.projected.as_ref().map(|known| &known.shape) {
            Some(shape) if shape.command() == command && shape.reads(source) => Arc::clone(shape),
            Some(shape) => Arc::new(shape.extend(source, command)?),
            None => Arc::new(ShapedSource::new(source, command)?),
        })
    }

    fn prepare_with(
        &mut self,
        engine: &MarkdownEngine,
        shape: Arc<ShapedSource>,
        marks: Option<MessageMarks>,
        streaming: bool,
    ) -> Result<PreparationProof, PresenterError> {
        self.engine = engine.clone();
        if let Some(known) = &self.projected {
            if known.marks != marks {
                self.adopt_marks(known, marks.as_ref())?;
            } else if known.streaming == streaming && Arc::ptr_eq(&known.shape, &shape) {
                return Ok(PreparationProof(Arc::clone(&self.proof)));
            }
        }
        self.retire_rows(shape.len());
        self.proof = Arc::new(());
        self.document = None;
        self.projected = Some(ProjectedDocument {
            shape,
            marks,
            streaming,
        });
        Ok(PreparationProof(Arc::clone(&self.proof)))
    }

    pub fn prepare_document(&mut self) -> Result<(), PresenterError> {
        if self.document.is_some() {
            return Ok(());
        }
        let projected = self.projected_document()?;
        let leaves = (0..projected.shape.len())
            .map(|row| self.leaf(row))
            .collect::<Result<Vec<_>, _>>()?;
        let mut document = DocumentBuilder::default().build(&projected.shape.source())?;
        Self::group_document_images(projected, &leaves, &mut document);
        self.document = Some(WholeDocument { document, leaves });
        Ok(())
    }

    pub(super) fn remove_rich(&self, rich_id: u64) {
        let remove = |ids: &RefCell<BTreeMap<String, BTreeSet<String>>>,
                      suffix: &str,
                      remove: &dyn Fn(&str)| {
            for (owner, keys) in ids.borrow_mut().iter_mut() {
                let key = format!("{owner}-rich-{rich_id}-{suffix}");
                if keys.remove(&key) {
                    remove(&key);
                }
            }
        };
        remove(&self.model_ids, "model", &|key| {
            self.models.release(key);
        });
        remove(&self.image_comparison_ids, "image-compare", &|key| {
            self.image_comparisons.borrow_mut().remove(key);
        });
        remove(&self.stats_ids, "stats", &|key| self.stats.remove(key));
        remove(&self.heatmap_ids, "heatmap", &|key| {
            self.heatmaps.remove(key);
        });
        remove(&self.spans_ids, "spans", &|key| self.spans.remove(key));
        remove(&self.hierarchy_ids, "hierarchy", &|key| {
            self.hierarchies.remove(key);
        });
        remove(&self.chart_ids, "chart", &|key| self.charts.remove(key));
    }
}
