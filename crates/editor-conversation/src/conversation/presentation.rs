use super::controller::Conversation;
use super::fold::Slot;
use aqua::ui_app::UiApp;
use aqua_text::document::{SelectionDocumentId, SelectionSource, SelectionSourceId};
use aqua_ui::element::Element;
use artisan_api::{ItemId, ThreadId};
use editor_core::{Core, HostId, HostInstance};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use aqua::mailbox::Mailbox;
use aqua::style::Hsla;
use aqua_ui::collection::{SelectionBatchOwner, SelectionSourceBatch};
use editor_assets::AssetId;
use editor_ui::markdown::presenter::BodyServices;
use editor_ui::markdown::presenter::SelectionPlace;
use editor_ui::markdown::presenter::{
    CodeServices, CopiedText, CopyStamp, HeatmapServices, MarkdownPresenter, MediaServices,
    PreparationProof, PresenterError, RowProof,
};
use editor_ui::markdown::visual::BodyContext;
use editor_ui::markdown::visual::{BodyTone, LinkAction};
use editor_ui::markdown::{MarkdownEngine, ShapedSource};
use editor_ui::theme::ArtisanTheme;

#[derive(Clone, Copy, Debug)]
pub enum BodySource<'a> {
    Text(&'a str),
    Shaped(&'a Arc<ShapedSource>),
}

impl BodySource<'_> {
    pub(crate) fn is_empty(&self) -> bool {
        match self {
            Self::Text(text) => text.is_empty(),
            Self::Shaped(shape) => shape.source_bytes() == 0,
        }
    }

    fn is(&self, known: &Arc<ShapedSource>) -> bool {
        match self {
            Self::Text(text) => known.reads(text),
            Self::Shaped(shape) => Arc::ptr_eq(shape, known),
        }
    }

    fn shape(
        &self,
        known: &ShapedSource,
        slot: Slot,
    ) -> Result<Arc<ShapedSource>, editor_ui::markdown::MarkdownIndexError> {
        match self {
            Self::Shaped(shape) => Ok(Arc::clone(shape)),
            Self::Text(text) => {
                let command = authored_by_user(slot)
                    .then(|| artisan_mentions::leading_command(text))
                    .flatten()
                    .and_then(|range| text.get(range));
                Ok(Arc::new(known.extend(text, command)?))
            }
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub enum BodyText<'a> {
    Streaming(BodySource<'a>),
    Settled(BodySource<'a>),
    Sent { text: BodySource<'a>, images: usize },
}

impl<'a> BodyText<'a> {
    pub(crate) const fn source(&self) -> BodySource<'a> {
        match self {
            Self::Streaming(source) | Self::Settled(source) | Self::Sent { text: source, .. } => {
                *source
            }
        }
    }

    const fn images(&self) -> usize {
        match self {
            Self::Streaming(_) | Self::Settled(_) => 0,
            Self::Sent { images, .. } => *images,
        }
    }
}

const fn authored_by_user(slot: Slot) -> bool {
    matches!(slot, Slot::Text(super::fold::TextSection::User))
}

#[derive(Debug, thiserror::Error)]
pub enum BodyError {
    #[error("the conversation presentation belongs to another thread or host")]
    StaleScope,
    #[error("conversation body {key:?} gave two selection sources one identity")]
    DuplicateSources { key: BodyKey },
    #[error("conversation body {key:?} reused another body's selection source")]
    ForeignSources { key: BodyKey },
    #[error("register the selection sources of conversation body {key:?}")]
    Register {
        key: BodyKey,
        #[source]
        source: aqua_text::document::SelectionSourceError,
    },
    #[error("register the ends and unmounted text of conversation selection {document:?}")]
    RegisterUnmounted {
        document: SelectionDocumentId,
        #[source]
        source: aqua_text::document::SelectionSourceError,
    },
    #[error(
        "the selection in conversation document {document:?} ends in {source_id:?}, which no shown row owns"
    )]
    UnplacedEnd {
        document: SelectionDocumentId,
        source_id: SelectionSourceId,
    },
    #[error("conversation body {key:?} has not been prepared")]
    Unprepared { key: BodyKey },
    #[error("conversation body {key:?} changed while it was rendered")]
    StaleBody { key: BodyKey },
    #[error("present conversation body {key:?}")]
    Present {
        key: BodyKey,
        #[source]
        source: PresenterError,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BodyKey {
    pub item: ItemId,
    pub slot: Slot,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PresentationScope {
    pub host: HostId,
    pub instance: HostInstance,
    pub thread: ThreadId,
    pub agent: Option<ItemId>,
    pub generation: u64,
}

impl PresentationScope {
    pub fn capture(conversation: &Conversation, core: &Core) -> Option<Self> {
        if !conversation.host_is_current(core) {
            return None;
        }
        let (host, thread) = conversation.open.as_ref()?;
        Some(Self {
            host: host.clone(),
            instance: conversation.host_instance()?,
            thread: thread.clone(),
            agent: conversation.agent.clone(),
            generation: conversation.generation(),
        })
    }

    pub fn current(&self, conversation: &Conversation, core: &Core) -> bool {
        Self::capture(conversation, core).as_ref() == Some(self)
    }
}

#[derive(Debug)]
pub struct PreparedElement {
    pub element: Element,
    pub sources: Vec<SelectionSource>,
}

pub(crate) struct PreparedProjectedRow {
    pub row: aqua_ui::collection::BatchedCollectionRow,
    pub lease: editor_ui::markdown::presenter::LeafLease,
    pub geometry: editor_ui::markdown::presenter::ProjectedGeometry,
    pub text: Vec<editor_ui::markdown::presenter::ProjectedRevealText>,
    pub proof: ProjectedProof,
}

#[derive(Debug, Clone)]
pub(crate) struct LoadedBody {
    pub(crate) source: Arc<ShapedSource>,
    pub(crate) streaming: bool,
}

#[derive(Debug, Clone)]
pub struct ProjectedProof {
    key: BodyKey,
    source: Arc<ShapedSource>,
    row: usize,
    range: Range<usize>,
    proof: RowProof,
}

impl ProjectedProof {
    pub(crate) fn matches_row(&self, row: &super::fold::Row) -> bool {
        matches!(row.semantic(), super::fold::Row::Text { id, slot, block, .. }
            if *id == self.key.item && *slot == self.key.slot && *block == self.row)
    }
}

#[derive(Debug)]
pub struct SelectionOwners {
    document: SelectionDocumentId,
    scope: Option<PresentationScope>,
    bodies: BTreeMap<BodyKey, BTreeSet<SelectionSourceId>>,
}

impl SelectionOwners {
    pub fn new(document: SelectionDocumentId) -> Self {
        Self {
            document,
            scope: None,
            bodies: BTreeMap::new(),
        }
    }

    fn document(&self) -> SelectionDocumentId {
        self.document
    }

    pub fn rebind(&mut self, app: &mut UiApp, scope: Option<PresentationScope>) {
        if self.scope == scope {
            return;
        }
        self.clear(app);
        self.scope = scope;
    }

    pub fn mount(
        &mut self,
        app: &mut UiApp,
        scope: &PresentationScope,
        key: BodyKey,
        prepared: PreparedElement,
    ) -> Result<Element, BodyError> {
        if self.scope.as_ref() != Some(scope) {
            return Err(BodyError::StaleScope);
        }
        let ids: BTreeSet<_> = prepared.sources.iter().map(|source| source.id).collect();
        if ids.len() != prepared.sources.len() {
            return Err(BodyError::DuplicateSources { key });
        }
        if !self
            .bodies
            .iter()
            .all(|(other, sources)| *other == key || sources.is_disjoint(&ids))
        {
            return Err(BodyError::ForeignSources { key });
        }
        app.register_selection_sources_in(self.document, prepared.sources)
            .map_err(|source| BodyError::Register {
                key: key.clone(),
                source,
            })?;
        if let Some(previous) = self.bodies.insert(key, ids.clone()) {
            app.unregister_selection_sources_in(self.document, previous.difference(&ids).copied());
        }
        Ok(prepared.element)
    }

    pub fn retain(&mut self, app: &mut UiApp, mut retained: impl FnMut(&BodyKey) -> bool) {
        let mut released = Vec::new();
        self.bodies.retain(|key, sources| {
            let kept = retained(key);
            if !kept {
                released.extend(std::mem::take(sources));
            }
            kept
        });
        app.unregister_selection_sources_in(self.document, released);
    }

    pub fn clear(&mut self, app: &mut UiApp) {
        let released = std::mem::take(&mut self.bodies);
        app.unregister_selection_sources_in(self.document, released.into_values().flatten());
        self.scope = None;
    }
}

fn register(
    app: &mut UiApp,
    document: SelectionDocumentId,
    sources: Vec<SelectionSource>,
) -> Result<(), BodyError> {
    app.register_selection_sources_in(document, sources)
        .map_err(|source| BodyError::RegisterUnmounted { document, source })
}

fn text_source(
    id: SelectionSourceId,
    order: Vec<u64>,
    CopiedText { separator, text }: CopiedText,
) -> SelectionSource {
    SelectionSource {
        id,
        order,
        text,
        separator,
        copies: Vec::new(),
    }
}

fn end_order() -> Vec<u64> {
    vec![u64::MAX]
}

fn no_text() -> CopiedText {
    CopiedText {
        separator: Arc::from(""),
        text: Arc::from(""),
    }
}

struct RegisteredRow {
    owner: SelectionBatchOwner,
    stamp: CopyStamp,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StandIn {
    Silent,
    Copied,
}

type CopiedRow = (CopyStamp, Option<CopiedText>);

#[derive(Default)]
struct RowSelection {
    ids: BTreeMap<usize, Vec<SelectionSourceId>>,
    registered: BTreeMap<usize, RegisteredRow>,
    stand_ins: BTreeMap<usize, StandIn>,
    copied: BTreeMap<usize, CopiedRow>,
    order: Vec<u64>,
    outdated: Cell<bool>,
    retired: Vec<SelectionSourceId>,
    dismissed: Vec<SelectionBatchOwner>,
}

impl RowSelection {
    fn allocated(
        ids: &mut BTreeMap<usize, Vec<SelectionSourceId>>,
        row: usize,
        index: usize,
        allocate: &mut dyn FnMut() -> SelectionSourceId,
    ) -> SelectionSourceId {
        let ids = ids.entry(row).or_default();
        while ids.len() <= index {
            ids.push(allocate());
        }
        ids[index]
    }

    fn row_order(&self, row: usize) -> Vec<u64> {
        let mut order = self.order.clone();
        order.push(row as u64);
        order
    }

    fn order_of(&self, source: SelectionSourceId) -> Option<Vec<u64>> {
        self.ids
            .iter()
            .find(|(_, ids)| ids.contains(&source))
            .map(|(row, _)| self.row_order(*row))
    }

    fn keep_sources(&mut self, row: usize, count: usize) {
        let kept = if count > 0 {
            self.stand_ins.remove(&row);
            count
        } else {
            usize::from(self.stand_ins.contains_key(&row))
        };
        self.copied.remove(&row);
        if let Some(ids) = self.ids.get_mut(&row) {
            self.retired.extend(ids.drain(kept.min(ids.len())..));
        }
    }

    fn register(&mut self, row: usize, stamp: CopyStamp, batch: &SelectionSourceBatch) {
        self.registered.insert(
            row,
            RegisteredRow {
                owner: batch.owner(),
                stamp,
            },
        );
        let used: Vec<_> = batch.sources().iter().map(|source| source.id).collect();
        if !used.is_empty()
            && let Some(replaced) = self.ids.insert(row, used.clone())
        {
            self.retired.extend(
                replaced
                    .into_iter()
                    .enumerate()
                    .filter(|(index, id)| used.get(*index) != Some(id))
                    .map(|(_, id)| id),
            );
        }
        self.keep_sources(row, used.len());
    }

    fn keep_rows(&mut self, count: usize) {
        self.retired
            .extend(self.ids.split_off(&count).into_values().flatten());
        self.dismissed.extend(
            self.registered
                .split_off(&count)
                .into_values()
                .map(|row| row.owner),
        );
        self.stand_ins.split_off(&count);
        self.copied.split_off(&count);
    }

    fn texts(&self) -> impl Iterator<Item = usize> {
        self.registered.keys().copied().filter(|row| {
            !self.stand_ins.contains_key(row)
                && self.ids.get(row).is_some_and(|ids| !ids.is_empty())
        })
    }

    fn gaps(&self, count: usize) -> Vec<Range<usize>> {
        let mut gaps = Vec::new();
        if self.registered.is_empty() {
            return gaps;
        }
        let mut next = 0;
        for row in self.registered.keys().copied().chain([count]) {
            if next < row {
                gaps.push(next..row);
            }
            next = row + 1;
        }
        gaps
    }

    fn stand_in(
        &mut self,
        row: usize,
        text: CopiedText,
        kind: StandIn,
        allocate: &dyn Fn() -> SelectionSourceId,
    ) -> SelectionSource {
        self.stand_ins.insert(row, kind);
        let id = Self::allocated(&mut self.ids, row, 0, &mut || allocate());
        text_source(id, self.row_order(row), text)
    }

    fn silence(&mut self, allocate: &dyn Fn() -> SelectionSourceId) -> Vec<SelectionSource> {
        self.copied.clear();
        self.silence_where(allocate, |_, _| true)
    }

    fn silence_textless(
        &mut self,
        allocate: &dyn Fn() -> SelectionSourceId,
    ) -> Vec<SelectionSource> {
        self.silence_where(allocate, |rows, row| rows.registered.contains_key(&row))
    }

    fn silence_where(
        &mut self,
        allocate: &dyn Fn() -> SelectionSourceId,
        silenced: impl Fn(&Self, usize) -> bool,
    ) -> Vec<SelectionSource> {
        let rows: Vec<_> = self
            .stand_ins
            .iter()
            .filter(|(row, kind)| **kind == StandIn::Copied && silenced(self, **row))
            .map(|(row, _)| *row)
            .collect();
        rows.into_iter()
            .map(|row| self.stand_in(row, no_text(), StandIn::Silent, allocate))
            .collect()
    }

    #[must_use]
    fn take_retired(
        &mut self,
        app: &mut UiApp,
        document: SelectionDocumentId,
    ) -> Vec<SelectionSourceId> {
        for owner in self.dismissed.drain(..) {
            app.release_selection_batch_owner(document, owner);
        }
        std::mem::take(&mut self.retired)
    }

    #[must_use]
    fn take_all(
        &mut self,
        app: &mut UiApp,
        document: SelectionDocumentId,
    ) -> Vec<SelectionSourceId> {
        self.keep_rows(0);
        self.take_retired(app, document)
    }
}

#[derive(Debug, PartialEq, Eq)]
struct SpannedGaps {
    selected: u64,
    gaps: Vec<Gap>,
}

#[derive(Debug, PartialEq, Eq)]
struct Gap {
    key: BodyKey,
    revision: u64,
    rows: Range<usize>,
}

fn text_hash(text: Option<&str>) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct SourcePlace {
    order: Vec<u64>,
    source: SelectionSourceId,
}

struct SelectedSpan {
    start: SourcePlace,
    end: SourcePlace,
    end_offset: usize,
}

impl SelectedSpan {
    fn covers(&self, stand_in: &SelectionSource) -> bool {
        let place = SourcePlace {
            order: stand_in.order.clone(),
            source: stand_in.id,
        };
        self.start <= place && (place < self.end || (place == self.end && self.end_offset > 0))
    }
}

struct MarkdownBody {
    presenter: MarkdownPresenter,
    id: String,
    source: Arc<ShapedSource>,
    document_ids: Vec<SelectionSourceId>,
    rendered: Option<PreparationProof>,
    revision: u64,
    projected: HashMap<usize, (Range<usize>, RowProof)>,
    rows: RowSelection,
    prepared_item_seq: Option<artisan_api::Seq>,
    preparation: Option<PreparationProof>,
    mention_epoch: Option<u64>,
}

impl MarkdownBody {
    fn empty(id: &str, wake: &RefCell<Mailbox<()>>) -> Self {
        Self {
            presenter: MarkdownPresenter::waking(wake.borrow().sender()),
            id: id.to_owned(),
            source: Arc::default(),
            document_ids: Vec::new(),
            rendered: None,
            revision: 0,
            projected: HashMap::new(),
            rows: RowSelection::default(),
            prepared_item_seq: None,
            preparation: None,
            mention_epoch: None,
        }
    }

    fn prepare(
        &mut self,
        engine: &MarkdownEngine,
        slot: Slot,
        vocabulary: &Arc<artisan_mentions::MessageVocabulary>,
        images: usize,
        streaming: bool,
    ) -> Result<(), PresenterError> {
        self.preparation = Some(if authored_by_user(slot) {
            self.presenter
                .prepare_shaped_message(engine, &self.source, vocabulary, images)?
        } else {
            self.presenter
                .prepare_shaped(engine, &self.source, streaming)?
        });
        self.keep_current_rows();
        Ok(())
    }

    fn keep_current_rows(&mut self) {
        let presenter = &self.presenter;
        self.projected
            .retain(|row, (range, proof)| presenter.projected_is_current(*row, range, proof));
        self.rows.keep_rows(self.source.len());
        self.rows.outdated.set(true);
    }

    fn adopt(&mut self, loaded: &LoadedBody) -> Result<(), PresenterError> {
        let current = Arc::ptr_eq(&loaded.source, &self.source)
            && loaded.streaming == self.presenter.streaming();
        if current || self.rows.registered.is_empty() {
            return Ok(());
        }
        self.presenter.reshape(&loaded.source, loaded.streaming)?;
        self.source = Arc::clone(&loaded.source);
        self.revision = self.revision.wrapping_add(1);
        self.rendered = None;
        self.prepared_item_seq = None;
        self.preparation = None;
        self.keep_current_rows();
        Ok(())
    }

    fn refreshed_rows(
        &mut self,
        theme: &ArtisanTheme,
        document: SelectionDocumentId,
        allocate: &dyn Fn() -> SelectionSourceId,
    ) -> Result<Vec<SelectionSource>, PresenterError> {
        let mut refreshed = Vec::new();
        if !self.rows.outdated.take() {
            return Ok(refreshed);
        }
        let mut changed = Vec::new();
        for (row, known) in &self.rows.registered {
            let stamp = self.presenter.copy_stamp(*row)?;
            if stamp != known.stamp {
                changed.push((*row, stamp));
            }
        }
        for (row, stamp) in changed {
            let RowSelection { ids, order, .. } = &mut self.rows;
            let sources = self.presenter.leaf_sources(
                row,
                theme,
                SelectionPlace { document, order },
                |index| RowSelection::allocated(ids, row, index, &mut || allocate()),
            )?;
            if let Some(known) = self.rows.registered.get_mut(&row) {
                known.stamp = stamp;
            }
            self.rows.keep_sources(row, sources.len());
            refreshed.extend(sources);
        }
        Ok(refreshed)
    }

    fn copied_rows(
        &mut self,
        theme: &ArtisanTheme,
        document: SelectionDocumentId,
        rows: Range<usize>,
    ) -> Result<CopiedText, PresenterError> {
        let mut separator = None;
        let mut text = String::new();
        for row in rows {
            let stamp = self.presenter.copy_stamp(row)?;
            if self
                .rows
                .copied
                .get(&row)
                .is_none_or(|(known, _)| *known != stamp)
            {
                let place = SelectionPlace {
                    document,
                    order: &self.rows.order,
                };
                let copied = self.presenter.copied_text(row, theme, place)?;
                self.rows.copied.insert(row, (stamp, copied));
            }
            let Some((_, Some(copied))) = self.rows.copied.get(&row) else {
                continue;
            };
            if separator.is_none() {
                separator = Some(Arc::clone(&copied.separator));
            } else {
                text.push_str(&copied.separator);
            }
            text.push_str(&copied.text);
        }
        Ok(separator.map_or_else(no_text, |separator| CopiedText {
            separator,
            text: text.into(),
        }))
    }
}

pub struct MarkdownOwners {
    scope: Option<PresentationScope>,
    selection: SelectionOwners,
    bodies: BTreeMap<BodyKey, MarkdownBody>,
    media: HashMap<BodyKey, (String, MediaServices)>,
    wake: RefCell<Mailbox<()>>,
    mentions: Rc<RefCell<super::mentions::MentionSources>>,
    applied: Arc<artisan_mentions::MessageVocabulary>,
    mention_epochs: u64,
    end: Option<SelectionSourceId>,
    spanned: Option<SpannedGaps>,
}

impl std::fmt::Debug for MarkdownOwners {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MarkdownOwners").finish_non_exhaustive()
    }
}

pub struct MarkdownRender<'a> {
    pub key: BodyKey,
    pub id: &'a str,
    pub source: BodySource<'a>,
    pub theme: &'a ArtisanTheme,
    pub tone: BodyTone,
    pub order: &'a [u64],
    pub glyph: Rc<dyn Fn(AssetId, f32, Hsla) -> Element>,
    pub invalidate: Rc<dyn Fn()>,
    pub on_link: Rc<dyn Fn(LinkAction)>,
    pub on_color: Rc<dyn Fn(editor_ui::rich::actions::ShowCopyMenu)>,
    pub reference_scope: Option<editor_ui::rich::actions::ResourceScope>,
    pub heatmap: &'a HeatmapServices,
    pub images: &'a [Option<aqua_core::ImageRef>],
}

impl MarkdownRender<'_> {
    fn context(&self) -> BodyContext<'_> {
        BodyContext {
            theme: self.theme,
            tone: self.tone,
            on_link: Some(&self.on_link),
            on_color: Some(&self.on_color),
            scope: self.reference_scope.as_ref(),
            images: self.images,
        }
    }
}

impl std::fmt::Debug for MarkdownRender<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MarkdownRender").finish_non_exhaustive()
    }
}

impl MarkdownOwners {
    pub fn new(document: SelectionDocumentId) -> Self {
        Self {
            scope: None,
            selection: SelectionOwners::new(document),
            bodies: BTreeMap::new(),
            media: HashMap::new(),
            wake: RefCell::new(Mailbox::new(std::num::NonZeroUsize::MIN)),
            mentions: Rc::default(),
            applied: Arc::default(),
            mention_epochs: 0,
            end: None,
            spanned: None,
        }
    }

    pub(crate) fn sync_mentions(
        &mut self,
        host: &editor_core::HostData,
        own: &ThreadId,
        now: web_time::Instant,
    ) {
        self.mentions.borrow_mut().sync(host, own, now);
        let vocabulary = Arc::clone(self.mentions.borrow().vocabulary());
        if Arc::ptr_eq(&self.applied, &vocabulary) {
            return;
        }
        self.applied = Arc::clone(&vocabulary);
        for (key, body) in &mut self.bodies {
            match body.presenter.revise_mentions(&vocabulary) {
                Ok(editor_ui::markdown::presenter::MentionRevision::Unchanged) => continue,
                Ok(editor_ui::markdown::presenter::MentionRevision::Remarked) => {}
                Err(error) => {
                    tracing::warn!(item = %key.item, %error, "resolve message mentions; preparing the message again");
                }
            }
            body.rendered = None;
            body.preparation = None;
            self.mention_epochs = self.mention_epochs.wrapping_add(1);
            body.mention_epoch = Some(self.mention_epochs);
        }
    }

    #[cfg(test)]
    fn recheck_at(&self) -> Option<web_time::Instant> {
        self.mentions.borrow().recheck_at()
    }

    pub(crate) const fn mention_sources(&self) -> &Rc<RefCell<super::mentions::MentionSources>> {
        &self.mentions
    }

    #[cfg(test)]
    pub(crate) fn vocabulary(&self) -> &Arc<artisan_mentions::MessageVocabulary> {
        &self.applied
    }

    pub(crate) fn mention_epochs(&self) -> HashMap<BodyKey, u64> {
        self.bodies
            .iter()
            .filter_map(|(key, body)| body.mention_epoch.map(|epoch| (key.clone(), epoch)))
            .collect()
    }

    pub fn rebind(&mut self, app: &mut UiApp, scope: Option<PresentationScope>) {
        if self.scope != scope {
            let document = self.selection.document();
            let mut released: Vec<_> = self.end.take().into_iter().collect();
            for mut body in std::mem::take(&mut self.bodies).into_values() {
                body.presenter.release(&body.id);
                released.extend(body.rows.take_all(app, document));
            }
            app.unregister_selection_sources_in(document, released);
            self.spanned = None;
            self.media.clear();
            self.selection.rebind(app, scope.clone());
            self.scope = scope;
        }
    }

    pub(crate) fn set_realization_media(
        &self,
        scope: &PresentationScope,
        key: &BodyKey,
        id: &str,
        services: MediaServices,
    ) -> Result<(), BodyError> {
        if self.scope.as_ref() != Some(scope) {
            return Err(BodyError::StaleScope);
        }
        let body = self
            .bodies
            .get(key)
            .ok_or_else(|| BodyError::Unprepared { key: key.clone() })?;
        if body.id != id {
            return Err(BodyError::StaleBody { key: key.clone() });
        }
        body.presenter
            .set_media_services(id, services)
            .map_err(|source| BodyError::Present {
                key: key.clone(),
                source,
            })
    }

    pub fn render(
        &mut self,
        app: &mut UiApp,
        scope: &PresentationScope,
        engine: &MarkdownEngine,
        request: MarkdownRender<'_>,
        mut allocate: impl FnMut() -> SelectionSourceId,
    ) -> Result<Element, BodyError> {
        if self.scope.as_ref() != Some(scope) {
            return Err(BodyError::StaleScope);
        }
        let failed = {
            let key = request.key.clone();
            move |source: PresenterError| BodyError::Present { key, source }
        };
        let document = self.selection.document();
        let body = self
            .bodies
            .entry(request.key.clone())
            .or_insert_with(|| MarkdownBody::empty(request.id, &self.wake));
        if body.id != request.id {
            body.presenter.release(&body.id);
            let released = body.rows.take_all(app, document);
            app.unregister_selection_sources_in(document, released);
            request.id.clone_into(&mut body.id);
            body.projected.clear();
            body.prepared_item_seq = None;
            self.selection.retain(app, |key| key != &request.key);
        }
        if !request.source.is(&body.source) {
            body.prepared_item_seq = None;
            body.revision = body.revision.wrapping_add(1);
            self.selection.retain(app, |key| key != &request.key);
            body.source = request
                .source
                .shape(&body.source, request.key.slot)
                .map_err(|error| failed.clone()(error.into()))?;
        }
        body.prepare(
            engine,
            request.key.slot,
            &self.applied,
            request.images.len(),
            false,
        )
        .map_err(failed.clone())?;
        body.presenter.prepare_document().map_err(failed.clone())?;
        body.rendered = None;
        let rendered = body
            .presenter
            .render(
                request.id,
                request.context(),
                SelectionPlace {
                    document: self.selection.document(),
                    order: request.order,
                },
                |ordinal| {
                    while body.document_ids.len() <= ordinal {
                        body.document_ids.push(allocate());
                    }
                    body.document_ids[ordinal]
                },
                BodyServices {
                    glyph: &request.glyph,
                    invalidate: &request.invalidate,
                    charts: Some(request.heatmap),
                    code: None,
                },
            )
            .map_err(failed)?;
        let element = self.selection.mount(
            app,
            scope,
            request.key,
            PreparedElement {
                element: rendered.element,
                sources: rendered.selection_sources,
            },
        )?;
        body.rendered = Some(rendered.proof);
        Ok(element)
    }

    pub fn prepare_on_realization(
        &mut self,
        scope: &PresentationScope,
        key: BodyKey,
        id: &str,
        engine: &MarkdownEngine,
        source: BodyText<'_>,
        item_seq: artisan_api::Seq,
    ) -> Result<(usize, u64), BodyError> {
        if self.scope.as_ref() != Some(scope) {
            return Err(BodyError::StaleScope);
        }
        let slot = key.slot;
        let media = self.media.get(&key).cloned();
        let failed = {
            let key = key.clone();
            move |source| BodyError::Present { key, source }
        };
        let replaced = BodyError::StaleBody { key: key.clone() };
        let body = self
            .bodies
            .entry(key)
            .or_insert_with(|| MarkdownBody::empty(id, &self.wake));
        if body.id != id {
            return Err(replaced);
        }
        if let Some((media_id, services)) = media {
            if media_id != id {
                return Err(replaced);
            }
            body.presenter
                .set_media_services(id, services)
                .map_err(failed.clone())?;
        }
        let streaming = matches!(source, BodyText::Streaming(_));
        if !source.source().is(&body.source) || body.presenter.streaming() != streaming {
            body.rendered = None;
            body.prepared_item_seq = None;
            body.preparation = None;
            body.revision = body.revision.wrapping_add(1);
            body.source = source
                .source()
                .shape(&body.source, slot)
                .map_err(|error| failed.clone()(error.into()))?;
        }
        if body.preparation.is_none() {
            body.prepare(engine, slot, &self.applied, source.images(), streaming)
                .map_err(failed)?;
        }
        body.prepared_item_seq = Some(item_seq);
        let count = body
            .presenter
            .projected_count()
            .expect("invariant: a prepared Markdown body has a projection");
        Ok((count, body.revision))
    }

    pub(crate) fn prepare_projected_row_with_geometry(
        &mut self,
        scope: &PresentationScope,
        request: &MarkdownRender<'_>,
        row: usize,
        code: Option<&CodeServices>,
        reveal: Option<&Rc<editor_ui::markdown::reveal::PreparedReveal>>,
        mut allocate: impl FnMut() -> SelectionSourceId,
    ) -> Result<PreparedProjectedRow, BodyError> {
        if self.scope.as_ref() != Some(scope) {
            return Err(BodyError::StaleScope);
        }
        let body = self
            .bodies
            .get_mut(&request.key)
            .ok_or_else(|| BodyError::Unprepared {
                key: request.key.clone(),
            })?;
        if body.id != request.id || !request.source.is(&body.source) {
            return Err(BodyError::StaleBody {
                key: request.key.clone(),
            });
        }
        body.presenter
            .set_projected_reveal(request.id, row, reveal.cloned());
        body.projected.remove(&row);
        request.order.clone_into(&mut body.rows.order);
        let stamp_before_drawing =
            body.presenter
                .copy_stamp(row)
                .map_err(|source| BodyError::Present {
                    key: request.key.clone(),
                    source,
                })?;
        let ids = &mut body.rows.ids;
        let rendered = body
            .presenter
            .render_projected_with_code(
                row,
                request.id,
                request.context(),
                SelectionPlace {
                    document: self.selection.document(),
                    order: request.order,
                },
                |row, index| RowSelection::allocated(ids, row, index, &mut allocate),
                BodyServices {
                    glyph: &request.glyph,
                    invalidate: &request.invalidate,
                    charts: Some(request.heatmap),
                    code,
                },
            )
            .map_err(|source| BodyError::Present {
                key: request.key.clone(),
                source,
            })?;
        body.rows
            .register(row, stamp_before_drawing, &rendered.selection_batch);
        let batches = vec![Arc::clone(&rendered.selection_batch)];
        let text = reveal.map_or_else(Vec::new, |reveal| rendered.reveal_text(reveal));
        let proof = ProjectedProof {
            key: request.key.clone(),
            source: Arc::clone(&body.source),
            row,
            range: rendered.source_range.clone(),
            proof: rendered.proof.clone(),
        };
        let geometry = rendered.geometry;
        let prepared = aqua_ui::collection::BatchedCollectionRow {
            element: rendered.element,
            batches,
        };
        body.projected
            .insert(row, (rendered.source_range, rendered.proof));
        Ok(PreparedProjectedRow {
            row: prepared,
            lease: rendered.lease,
            geometry,
            text,
            proof,
        })
    }

    pub(crate) fn code_services(
        &self,
        scope: &PresentationScope,
        key: &BodyKey,
        theme: &ArtisanTheme,
        reduced_motion: bool,
        copy_enabled: bool,
        emit: Rc<dyn Fn(editor_ui::code_copy::CopyEffect)>,
    ) -> Result<CodeServices, BodyError> {
        if self.scope.as_ref() != Some(scope) {
            return Err(BodyError::StaleScope);
        }
        let body = self
            .bodies
            .get(key)
            .ok_or_else(|| BodyError::Unprepared { key: key.clone() })?;
        Ok(body
            .presenter
            .code_services(&body.id, theme, reduced_motion, emit, copy_enabled))
    }

    pub fn projected_range(&self, key: &BodyKey, row: usize) -> Option<Range<usize>> {
        Some(self.bodies.get(key)?.projected.get(&row)?.0.clone())
    }

    pub(crate) fn projected_leaf_info(
        &self,
        scope: &PresentationScope,
        key: &BodyKey,
        row: usize,
    ) -> Option<editor_ui::markdown::presenter::ProjectedLeafInfo> {
        if self.scope.as_ref() != Some(scope) {
            return None;
        }
        match self.bodies.get(key)?.presenter.projected_leaf_info(row) {
            Ok(info) => Some(info),
            Err(error) => {
                tracing::warn!(item = %key.item, row, %error, "measure a message leaf");
                None
            }
        }
    }

    pub(crate) fn projected_leaf_is_current(
        &self,
        scope: &PresentationScope,
        key: &BodyKey,
        row: usize,
        info: &editor_ui::markdown::presenter::ProjectedLeafInfo,
    ) -> bool {
        self.scope.as_ref() == Some(scope)
            && self
                .bodies
                .get(key)
                .is_some_and(|body| body.presenter.projected_leaf_is_current(row, info))
    }

    pub fn prepared_body_current(
        &self,
        scope: &PresentationScope,
        key: &BodyKey,
        source: &str,
        seq: artisan_api::Seq,
        row: usize,
    ) -> bool {
        self.scope.as_ref() == Some(scope)
            && self.bodies.get(key).is_some_and(|body| {
                body.source.reads(source)
                    && body.prepared_item_seq == Some(seq)
                    && body
                        .presenter
                        .projected_count()
                        .is_some_and(|count| row.checked_add(1) == Some(count))
                    && body
                        .preparation
                        .as_ref()
                        .is_some_and(|proof| body.presenter.is_current(proof))
            })
    }

    pub fn capture_projected(&self, key: &BodyKey, row: usize) -> Option<ProjectedProof> {
        let body = self.bodies.get(key)?;
        if row + 1 != body.presenter.projected_count()? {
            return None;
        }
        self.capture_projected_row(key, row)
    }

    fn capture_projected_row(&self, key: &BodyKey, row: usize) -> Option<ProjectedProof> {
        let body = self.bodies.get(key)?;
        let (range, proof) = body.projected.get(&row)?;
        Some(ProjectedProof {
            key: key.clone(),
            source: Arc::clone(&body.source),
            row,
            range: range.clone(),
            proof: proof.clone(),
        })
    }

    pub(crate) fn release_projected_reveal(&self, proof: &ProjectedProof) {
        if let Some(body) = self.bodies.get(&proof.key) {
            body.presenter
                .set_projected_reveal(&body.id, proof.row, None);
        }
    }

    pub fn accepts_projected(
        &self,
        scope: &PresentationScope,
        proof: &ProjectedProof,
        source: &str,
    ) -> bool {
        proof.source.reads(source)
            && self.accepts_projected_row(scope, proof)
            && self.bodies.get(&proof.key).is_some_and(|body| {
                body.source.reads(source)
                    && proof.row + 1 == body.presenter.projected_count().unwrap_or(0)
            })
    }

    pub(crate) fn accepts_projected_row(
        &self,
        scope: &PresentationScope,
        proof: &ProjectedProof,
    ) -> bool {
        self.scope.as_ref() == Some(scope)
            && self.bodies.get(&proof.key).is_some_and(|body| {
                body.presenter
                    .projected_is_current(proof.row, &proof.range, &proof.proof)
            })
    }

    pub fn projected_current(
        &self,
        scope: &PresentationScope,
        key: &BodyKey,
        source: &str,
        row: usize,
        range: &Range<usize>,
    ) -> bool {
        self.scope.as_ref() == Some(scope)
            && self.bodies.get(key).is_some_and(|body| {
                body.source.reads(source)
                    && body.projected.get(&row).is_some_and(|(actual, proof)| {
                        actual == range && body.presenter.projected_is_current(row, range, proof)
                    })
            })
    }

    pub fn retain(&mut self, app: &mut UiApp, mut retained: impl FnMut(&BodyKey) -> bool) {
        let document = self.selection.document();
        let mut released = Vec::new();
        self.bodies.retain(|key, body| {
            if retained(key) {
                true
            } else {
                body.presenter.release(&body.id);
                released.extend(body.rows.take_all(app, document));
                false
            }
        });
        app.unregister_selection_sources_in(document, released);
        self.media.retain(|key, _| retained(key));
        self.selection
            .retain(app, |key| self.bodies.contains_key(key));
    }

    pub fn presenters(&self) -> impl Iterator<Item = (&BodyKey, &str, &MarkdownPresenter)> {
        self.bodies
            .iter()
            .map(|(key, body)| (key, body.id.as_str(), &body.presenter))
    }

    pub fn bind_media(&self, ctx: &aqua::AppCtx<'_>, window: aqua::prelude::AquaWindowId) {
        ctx.bind_mailbox(window, &self.wake.borrow());
        for body in self.bodies.values() {
            body.presenter.bind_media(ctx, window);
        }
    }

    pub fn drain_media(&self) -> bool {
        let arrived = !self.wake.borrow_mut().drain().is_empty();
        self.bodies.values().fold(arrived, |changed, body| {
            if arrived {
                body.rows.outdated.set(true);
            }
            body.presenter.drain_media() | changed
        })
    }

    pub(crate) fn arrivals(&self) -> impl Iterator<Item = ((BodyKey, usize), usize)> {
        self.bodies.iter().flat_map(|(key, body)| {
            body.presenter
                .arrivals()
                .into_iter()
                .map(|(row, arrivals)| ((key.clone(), row), arrivals))
        })
    }

    pub(crate) fn settle_selection(
        &mut self,
        app: &mut UiApp,
        theme: &ArtisanTheme,
        allocate: &dyn Fn() -> SelectionSourceId,
        loaded: &HashMap<BodyKey, LoadedBody>,
        order_elsewhere: &dyn Fn(SelectionSourceId) -> Option<Vec<u64>>,
    ) -> Result<(), BodyError> {
        let document = self.selection.document();
        let selected = app.selected_text();
        let mut sources = Vec::new();
        for (key, body) in &mut self.bodies {
            if selected.is_some()
                && let Some(loaded) = loaded.get(key)
            {
                body.adopt(loaded).map_err(|source| BodyError::Present {
                    key: key.clone(),
                    source,
                })?;
            }
            sources.extend(
                body.refreshed_rows(theme, document, allocate)
                    .map_err(|source| BodyError::Present {
                        key: key.clone(),
                        source,
                    })?,
            );
        }
        let retired: Vec<_> = self
            .bodies
            .values_mut()
            .flat_map(|body| body.rows.take_retired(app, document))
            .collect();
        app.unregister_selection_sources_in(document, retired);
        sources.extend(self.ends(allocate));
        let selected = if sources.is_empty() {
            selected
        } else {
            register(app, document, sources)?;
            app.selected_text()
        };
        if selected
            .as_deref()
            .is_some_and(|text| text.contains('\n') || !self.shows_several_texts())
        {
            self.fill_selected_gaps(app, theme, allocate, selected.as_deref(), order_elsewhere)
        } else {
            self.spanned = None;
            let silenced: Vec<_> = self
                .bodies
                .values_mut()
                .flat_map(|body| body.rows.silence(allocate))
                .collect();
            if silenced.is_empty() {
                return Ok(());
            }
            register(app, document, silenced)
        }
    }

    fn shows_several_texts(&self) -> bool {
        self.bodies
            .values()
            .flat_map(|body| body.rows.texts())
            .nth(1)
            .is_some()
    }

    fn ends(&mut self, allocate: &dyn Fn() -> SelectionSourceId) -> Vec<SelectionSource> {
        let Some(first) = self
            .bodies
            .values_mut()
            .filter(|body| !body.rows.registered.is_empty())
            .min_by(|left, right| left.rows.order.cmp(&right.rows.order))
        else {
            return Vec::new();
        };
        let start = (!first.rows.registered.contains_key(&0)
            && !first.rows.stand_ins.contains_key(&0))
        .then(|| first.rows.stand_in(0, no_text(), StandIn::Silent, allocate));
        let end = self
            .end
            .is_none()
            .then(|| text_source(*self.end.insert(allocate()), end_order(), no_text()));
        start.into_iter().chain(end).collect()
    }

    fn fill_selected_gaps(
        &mut self,
        app: &mut UiApp,
        theme: &ArtisanTheme,
        allocate: &dyn Fn() -> SelectionSourceId,
        selected: Option<&str>,
        order_elsewhere: &dyn Fn(SelectionSourceId) -> Option<Vec<u64>>,
    ) -> Result<(), BodyError> {
        let document = self.selection.document();
        let gaps: Vec<_> = self
            .bodies
            .iter()
            .flat_map(|(key, body)| {
                body.rows
                    .gaps(body.source.len())
                    .into_iter()
                    .map(|rows| Gap {
                        key: key.clone(),
                        revision: body.revision,
                        rows,
                    })
            })
            .collect();
        let asked = SpannedGaps {
            selected: text_hash(selected),
            gaps,
        };
        if self.spanned.as_ref() == Some(&asked) {
            return Ok(());
        }
        let gaps = asked.gaps;
        let span = self.selected_span(app, order_elsewhere)?;
        let mut texts: Vec<_> = self
            .bodies
            .values_mut()
            .flat_map(|body| body.rows.silence_textless(allocate))
            .collect();
        let mut failure = None;
        for Gap { key, rows, .. } in &gaps {
            let body = self.gap_body(key);
            let mut stand_in = body
                .rows
                .stand_in(rows.start, no_text(), StandIn::Silent, allocate);
            if span.as_ref().is_some_and(|span| span.covers(&stand_in)) {
                let text = body
                    .copied_rows(theme, document, rows.clone())
                    .unwrap_or_else(|source| {
                        failure = Some(BodyError::Present {
                            key: key.clone(),
                            source,
                        });
                        no_text()
                    });
                stand_in = body
                    .rows
                    .stand_in(rows.start, text, StandIn::Copied, allocate);
            }
            texts.push(stand_in);
        }
        register(app, document, texts)?;
        self.spanned = Some(SpannedGaps {
            selected: text_hash(app.selected_text().as_deref()),
            gaps,
        });
        failure.map_or(Ok(()), Err)
    }

    fn selected_span(
        &self,
        app: &UiApp,
        order_elsewhere: &dyn Fn(SelectionSourceId) -> Option<Vec<u64>>,
    ) -> Result<Option<SelectedSpan>, BodyError> {
        let document = self.selection.document();
        let Some(selection) = app
            .source_selection()
            .filter(|selection| selection.document == document)
        else {
            return Ok(None);
        };
        let place = |source| {
            self.order_of(source)
                .or_else(|| order_elsewhere(source))
                .map(|order| SourcePlace { order, source })
                .ok_or(BodyError::UnplacedEnd {
                    document,
                    source_id: source,
                })
        };
        Ok(Some(SelectedSpan {
            start: place(selection.start.source)?,
            end: place(selection.end.source)?,
            end_offset: selection.end.offset,
        }))
    }

    fn order_of(&self, source: SelectionSourceId) -> Option<Vec<u64>> {
        if self.end == Some(source) {
            return Some(end_order());
        }
        self.bodies
            .values()
            .find_map(|body| body.rows.order_of(source))
    }

    fn gap_body(&mut self, key: &BodyKey) -> &mut MarkdownBody {
        self.bodies
            .get_mut(key)
            .unwrap_or_else(|| unreachable!("invariant: a gap belongs to a kept body, {key:?}"))
    }

    pub fn reveal_heatmaps(&self, app: &mut UiApp) -> bool {
        let mut changed = false;
        for body in self.bodies.values() {
            changed |= reveal_charts(app, &body.presenter, &body.id);
        }
        changed
    }
}

pub(super) fn reveal_charts(app: &mut UiApp, presenter: &MarkdownPresenter, id: &str) -> bool {
    let mut changed = false;
    for (block, key, row) in presenter.heatmap_reveals(id) {
        if app.reveal_collection_item(key.as_str(), row) {
            presenter.heatmap_revealed(&block, &key, row);
            changed = true;
        }
    }
    for (block, key, row) in presenter.spans_reveals(id) {
        if app.reveal_collection_item(key.as_str(), row) {
            presenter.spans_revealed(&block, &key, row);
            changed = true;
        }
    }
    changed
}

#[cfg(test)]
#[path = "../../tests/conversation/presentation.rs"]
mod tests;
