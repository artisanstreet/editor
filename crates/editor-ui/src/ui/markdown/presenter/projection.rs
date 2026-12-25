use super::super::leaf::LeafBody;
use super::super::projected::{LeafRender, LeafSlots, render_leaf, unsettled_leaf};
use super::super::visual::BodyContext;
use super::super::worker::Services;
use super::{
    BodyServices, MarkdownPresenter, PreparedLeaf, PresenterError, ProjectedLeafInfo,
    ProjectedMarkdown, RowProof, SelectionPlace,
};
use aqua_text::document::{SelectionSource, SelectionSourceId};
use aqua_ui::element::Element;
use std::rc::Rc;

struct ProjectedRow<'a> {
    row: usize,
    leaf: Rc<PreparedLeaf>,
    render: LeafRender<'a>,
}

impl MarkdownPresenter {
    pub fn projected_count(&self) -> Option<usize> {
        self.projected
            .as_ref()
            .map(super::super::projected::ProjectedDocument::len)
    }

    fn projected_range(&self, row: usize) -> Option<std::ops::Range<usize>> {
        self.projected.as_ref()?.range(row)
    }

    pub fn projected_leaf_info(&self, row: usize) -> Result<ProjectedLeafInfo, PresenterError> {
        let projected = self.projected_document()?;
        let (Some(source_range), Some(list_depth), Some(quote_depth)) = (
            projected.range(row),
            projected.depth(row),
            projected.quotes(row),
        ) else {
            return Err(PresenterError::Unavailable("projected row"));
        };
        Ok(ProjectedLeafInfo {
            source_range,
            list_depth,
            quote_depth,
            proof: self.row_proof(row)?,
        })
    }

    fn leaf_is_current(&self, row: usize, proof: &RowProof) -> bool {
        self.known_proof(row).as_ref() == Some(proof)
    }

    pub fn projected_leaf_is_current(&self, row: usize, info: &ProjectedLeafInfo) -> bool {
        self.leaf_is_current(row, &info.proof)
            && self.projected.as_ref().is_some_and(|projected| {
                projected.range(row).as_ref() == Some(&info.source_range)
                    && projected.depth(row) == Some(info.list_depth)
                    && projected.quotes(row) == Some(info.quote_depth)
            })
    }

    pub fn projected_is_current(
        &self,
        row: usize,
        source_range: &std::ops::Range<usize>,
        proof: &RowProof,
    ) -> bool {
        self.leaf_is_current(row, proof) && self.projected_range(row).as_ref() == Some(source_range)
    }

    fn projected_row<'a>(
        &self,
        row: usize,
        body: BodyContext<'a>,
        place: SelectionPlace<'a>,
    ) -> Result<ProjectedRow<'a>, PresenterError> {
        let leaf = self.leaf(row)?;
        let batch_owner = self
            .leaf_owner(row)
            .ok_or(PresenterError::Unavailable("projected row"))?;
        Ok(ProjectedRow {
            row,
            leaf,
            render: LeafRender {
                body,
                place,
                reveal: None,
                batch_owner,
                block: None,
            },
        })
    }

    fn finish_projected(
        &self,
        projected: ProjectedRow<'_>,
        source_id: &mut dyn FnMut(usize, usize) -> SelectionSourceId,
        dress: impl FnOnce(&PreparedLeaf, Element) -> Result<Element, PresenterError>,
    ) -> Result<ProjectedMarkdown, PresenterError> {
        let ProjectedRow { row, leaf, render } = projected;
        let LeafRender { body, place, .. } = render;
        let selection_batch = self.leaf_batch(row, &leaf, body.theme, place, source_id)?;
        let last = self.projected_document()?.len() - 1;
        let (element, geometry) = match self.parts(&leaf, row) {
            Some(parts) => render_leaf(
                &parts,
                row,
                LeafSlots {
                    sources: selection_batch.sources(),
                    start: 0,
                    last: row == last,
                },
                render,
            )?,
            None => unsettled_leaf(row, render.batch_owner),
        };
        let element = dress(&leaf, element)?;
        Ok(ProjectedMarkdown {
            element,
            selection_batch,
            geometry,
            source_range: self
                .projected_range(row)
                .ok_or(PresenterError::Unavailable("projected row"))?,
            proof: self
                .known_proof(row)
                .ok_or(PresenterError::Unavailable("projected row"))?,
            lease: Self::lease(leaf),
        })
    }

    pub fn render_projected(
        &self,
        row: usize,
        body: BodyContext<'_>,
        place: SelectionPlace<'_>,
        mut source_id: impl FnMut(usize, usize) -> SelectionSourceId,
    ) -> Result<ProjectedMarkdown, PresenterError> {
        let projected = self.projected_row(row, body, place)?;
        self.finish_projected(projected, &mut source_id, |_, element| Ok(element))
    }

    pub fn render_projected_with_code(
        &self,
        row: usize,
        id: &str,
        body: BodyContext<'_>,
        place: SelectionPlace<'_>,
        mut source_id: impl FnMut(usize, usize) -> SelectionSourceId,
        services: BodyServices<'_>,
    ) -> Result<ProjectedMarkdown, PresenterError> {
        let block = |leaf: &LeafBody, sources: &[SelectionSource]| {
            self.render_block_leaf(
                leaf,
                (id, row),
                body,
                place.document,
                sources,
                services,
                Services {
                    engine: &self.engine,
                    wake: &self.waker,
                },
            )
        };
        let reveal = self.reveal(id, row);
        let mut projected = self.projected_row(row, body, place)?;
        projected.render.reveal = reveal.as_deref();
        projected.render.block = Some(&block);
        self.finish_projected(projected, &mut source_id, |leaf, element| {
            self.linked_media(id, row, leaf.paragraph(), element, body.theme, services)
        })
    }

    pub(super) fn reveal(
        &self,
        id: &str,
        row: usize,
    ) -> Option<Rc<super::super::reveal::PreparedReveal>> {
        self.reveals.borrow().get(id)?.get(&row).cloned()
    }

    pub fn set_projected_reveal(
        &self,
        owner: &str,
        row: usize,
        reveal: Option<Rc<super::super::reveal::PreparedReveal>>,
    ) {
        let mut reveals = self.reveals.borrow_mut();
        if let Some(reveal) = reveal {
            reveals
                .entry(owner.to_owned())
                .or_default()
                .insert(row, reveal);
        } else if let Some(rows) = reveals.get_mut(owner) {
            rows.remove(&row);
            if rows.is_empty() {
                reveals.remove(owner);
            }
        }
    }
}
