use super::super::status;
use super::{
    ConfigureRowsError, RealizedRow, RevealResources, RowFactory, RowServices, RowSource,
    SnapshotRow, SnapshotRows, WorkResources,
};
use crate::conversation::fold::{RowKey, Slot};
use crate::conversation::presentation::{LoadedBody, MarkdownOwners, PresentationScope};
use aqua_text::document::SelectionSourceId;
use editor_ui::markdown::visual::LinkAction;
use editor_ui::rich::actions::ShowCopyMenu;
use editor_ui::theme::ArtisanTheme;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use web_time::Instant;

impl RowFactory {
    #[expect(
        clippy::too_many_arguments,
        reason = "the row factory constructor receives every service the transcript owner hands it"
    )]
    pub fn new(
        rows: Vec<RealizedRow>,
        scope: PresentationScope,
        markdown: Rc<RefCell<MarkdownOwners>>,
        statuses: Rc<RefCell<status::StatusShimmers>>,
        theme: &ArtisanTheme,
        reduced_motion: bool,
        now: Instant,
        allocate: Rc<dyn Fn() -> SelectionSourceId>,
        invalidate: Rc<dyn Fn()>,
        on_link: Rc<dyn Fn(LinkAction)>,
        on_color: Rc<dyn Fn(ShowCopyMenu)>,
        on_code: Rc<dyn Fn(editor_ui::code_copy::CopyEffect)>,
        dispatch: super::super::Dispatch,
        work: WorkResources,
        services: RowServices,
    ) -> Self {
        statuses.borrow_mut().set_scope(&scope);
        {
            let mut motion = work.motion.borrow_mut();
            motion.rebind_scope(&scope);
            motion.begin_frame();
        }
        let mut row_cache = super::super::row_cache::RowCache::default();
        row_cache.rebind(Some(scope.clone()));
        Self {
            rows: RowSource::Realized(rows),
            scope,
            markdown,
            statuses,
            theme: *theme,
            reduced_motion,
            now,
            allocate,
            invalidate,
            on_link,
            on_color,
            on_code,
            dispatch,
            copy: None,
            work,
            engine: Rc::new(RefCell::new(None)),
            projection_versions: HashMap::new(),
            loaded: HashMap::new(),
            arrivals: HashMap::new(),
            pending_projections: RefCell::new(Vec::new()),
            pending_live: RefCell::new(Vec::new()),
            observations: None,
            admission: None,
            reveals: None,
            media: None,
            blob_images: services.images,
            source_resources: services.sources,
            stored: services.stored,
            row_cache: Rc::new(RefCell::new(row_cache)),
            realized_owners: RefCell::new(HashMap::new()),
            active: Rc::new(Cell::new(true)),
            live: Cell::new(true),
            settled: Rc::default(),
            style_epoch: 0,
            mention_epochs: HashMap::new(),
            leaf_mention_epochs: HashMap::new(),
            fingerprints: RefCell::default(),
            live_texts: RefCell::default(),
            inline_texts: RefCell::default(),
            preparation: Cell::default(),
            content_keyed: Cell::new(false),
        }
    }

    #[must_use]
    pub fn with_active(mut self, active: Rc<Cell<bool>>) -> Self {
        self.active = active;
        self
    }

    #[must_use]
    pub fn with_settled(
        mut self,
        settled: Rc<RefCell<HashMap<RowKey, u64>>>,
        style_epoch: u64,
    ) -> Self {
        self.settled = settled;
        self.style_epoch = style_epoch;
        self.fingerprints.get_mut().clear();
        self
    }

    #[must_use]
    pub fn with_row_cache(mut self, cache: Rc<RefCell<super::super::row_cache::RowCache>>) -> Self {
        cache.borrow_mut().rebind(Some(self.scope.clone()));
        self.row_cache = cache;
        self
    }

    #[must_use]
    pub fn with_copy(mut self, copy: Rc<dyn Fn(super::super::source_actions::CopySource)>) -> Self {
        self.copy = Some(copy);
        self
    }

    #[must_use]
    pub fn with_admission(
        mut self,
        admission: Rc<RefCell<crate::conversation::admission::RevealQueue>>,
    ) -> Self {
        self.admission = Some(admission);
        self
    }

    pub fn with_reveals(
        mut self,
        conversation: &crate::conversation::controller::Conversation,
        core: &editor_core::Core,
        owners: Rc<RefCell<super::super::reveal::MountedReveals>>,
        swift: bool,
    ) -> Result<Self, ConfigureRowsError> {
        if !self.scope.current(conversation, core) {
            return Err(ConfigureRowsError::StaleScope);
        }
        owners.borrow_mut().rebind(Some(self.scope.clone()));
        let mut live = HashMap::new();
        for target in conversation.view.iter().flat_map(|view| view.live.keys()) {
            if let artisan_api::LiveTarget::Text { item_id: id } = target
                && let Some(binding) =
                    crate::conversation::live::LiveBinding::capture(conversation, core, id)
            {
                live.entry(id.clone()).or_insert(binding);
            }
        }
        self.admission = Some(Rc::clone(&conversation.reveal));
        self.reveals = Some(RevealResources {
            owners,
            arrivals: Rc::clone(&conversation.arrivals),
            live,
            swift,
            immediate: conversation.is_landing()
                || conversation
                    .view
                    .as_ref()
                    .is_some_and(|view| !view.viewport.state().is_following()),
        });
        Ok(self)
    }

    pub fn with_lazy_rows(
        mut self,
        conversation: &crate::conversation::controller::Conversation,
        core: &editor_core::Core,
        composer_height: Option<f32>,
    ) -> Result<Self, ConfigureRowsError> {
        if !self.scope.current(conversation, core) {
            return Err(ConfigureRowsError::StaleScope);
        }
        let snapshots =
            crate::conversation::adapter::RowSnapshots::capture(conversation, composer_height)
                .ok_or(ConfigureRowsError::NoSnapshot)?;
        if let Some(host) = core.host_if_instance(&self.scope.host, self.scope.instance) {
            self.markdown
                .borrow_mut()
                .sync_mentions(host, &self.scope.thread, self.now);
        }
        let sources = Rc::clone(self.markdown.borrow().mention_sources());
        let mut stored = self.stored.owner.borrow_mut();
        stored.set_mentions(&sources, self.now);
        self.leaf_mention_epochs = stored
            .mention_epochs()
            .map(|(key, epoch)| (key.clone(), epoch))
            .collect();
        self.arrivals = stored
            .arrivals()
            .chain(self.markdown.borrow().arrivals())
            .collect();
        drop(stored);
        self.mention_epochs = self.markdown.borrow().mention_epochs();
        let frontier = conversation
            .reveal_frontier
            .as_ref()
            .and_then(|frontier| conversation.row_position(frontier));
        let rows = if frontier.is_none() && !conversation.disclosures.has_row_disclosures() {
            SnapshotRows::Still
        } else {
            let cache = self.row_cache.borrow();
            SnapshotRows::Animated(
                conversation
                    .rows
                    .iter()
                    .enumerate()
                    .map(|(index, (row, _))| SnapshotRow {
                        disclosure: conversation.disclosures.row_disclosure(row),
                        held: crate::conversation::admission::behind_reveal(index, row, frontier)
                            && cache
                                .get(&row.key())
                                .is_none_or(|owner| !owner.admitted.get()),
                    })
                    .collect(),
            )
        };
        self.projection_versions
            .clone_from(conversation.body_versions());
        self.loaded = self
            .projection_versions
            .keys()
            .filter_map(|key| {
                let shape = conversation.body_shape(key)?;
                let streaming = key.slot == Slot::Prose
                    && conversation
                        .view
                        .as_ref()
                        .and_then(|view| view.item(&key.item))
                        .is_some_and(|item| item.status == artisan_api::Status::Running);
                Some((
                    key.clone(),
                    LoadedBody {
                        source: Arc::clone(shape),
                        streaming,
                    },
                ))
            })
            .collect();
        self.rows = RowSource::Snapshots {
            snapshots: Box::new(snapshots),
            rows,
        };
        self.fingerprints.get_mut().clear();
        Ok(self)
    }

    #[must_use]
    pub fn with_media(mut self, media: super::MediaLookup) -> Self {
        self.media = Some(media);
        self
    }

    #[must_use]
    pub fn with_observations(
        mut self,
        observations: super::super::transcript::TranscriptObservations,
    ) -> Self {
        self.observations = Some(observations);
        self
    }

    #[must_use]
    pub fn with_engine(
        mut self,
        engine: Rc<RefCell<Option<editor_ui::markdown::MarkdownEngine>>>,
    ) -> Self {
        self.engine = engine;
        self
    }
}

#[cfg(test)]
#[path = "../../../../tests/conversation/view/factory/builder.rs"]
mod tests;
