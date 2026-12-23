use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::num::NonZeroUsize;
use std::rc::Rc;
use std::sync::Arc;

use aqua::style::Hsla;
use aqua_text::document::{SelectionDocumentId, SelectionSource};
use aqua_ui::collection_runtime::SelectionSourceBatch;
use aqua_ui::element::Element;

use super::diagram::Diagram;
use super::diagram::view::DiagramState;
use super::fence::Fence;
use super::leaf::{InlineTexts, LeafBody, LeafParts, RichBlock, RichIdentity};
use super::projected::ProjectedDocument;
use super::visual::LeafError;
use super::worker::Wake;
use super::{Block, IndexedLeafContent, MarkdownDocument, MarkdownEngine, MarkdownError, Span};
use crate::ui::rich;
use crate::ui::rich::charts::{
    self, chart::ChartState, heatmap::HeatmapState, hierarchy::HierarchyState, spans::SpansState,
};
use crate::ui::rich::data::stats::StatsState;
use crate::ui::theme::ArtisanTheme;
mod chart_views;
mod code;
mod leaves;
pub use self::leaves::{CopiedText, CopyStamp, LeafLease, RowProof};
use self::leaves::{LeafSlot, PreparedLeaf};
mod links;
mod media;
mod narrative;
mod preparation;
pub use self::preparation::MentionRevision;
mod projection;
mod rendering;
mod stored_leaves;
use self::code::code_card;

#[derive(Debug, Clone)]
pub struct PreparationProof(Arc<()>);

#[derive(Debug)]
pub struct RenderedMarkdown {
    pub element: Element,
    pub selection_sources: Vec<SelectionSource>,
    pub proof: PreparationProof,
}

#[derive(Debug)]
pub struct ProjectedTextLeaf {
    pub key: String,
    pub slot: usize,
    pub text: Arc<str>,
}

#[derive(Debug)]
pub struct ProjectedRevealText {
    pub key: String,
    pub text: Arc<str>,
    pub end: usize,
    pub fades: Vec<super::reveal::Fade>,
}

#[derive(Debug)]
pub struct ProjectedLeafInfo {
    pub source_range: std::ops::Range<usize>,
    pub list_depth: usize,
    pub quote_depth: usize,
    pub proof: RowProof,
}

impl ProjectedRevealText {
    pub fn apply_opacity(&self, app: &mut aqua::UiApp, node: aqua_core::NodeId) -> bool {
        let Some(record) = app.tree().get(node) else {
            return false;
        };
        let aqua_ui::tree::NodeKind::Text(text) = &record.kind else {
            return false;
        };
        if text.text() != self.text.as_ref() {
            return false;
        }
        let ranges: Arc<[aqua_core::scene::TextOpacityRange]> = self
            .fades
            .iter()
            .map(|fade| aqua_core::scene::TextOpacityRange {
                bytes: fade.range.clone(),
                opacity: fade.opacity,
            })
            .collect();
        app.tree_mut().set_text_opacity(node, ranges)
    }
}

#[derive(Debug)]
pub struct ProjectedGeometry {
    pub frame_key: String,
    pub text: Vec<ProjectedTextLeaf>,
    pub tail: Option<usize>,
    pub block_entrance: bool,
}

pub struct ProjectedMarkdown {
    pub element: Element,
    pub selection_batch: Arc<SelectionSourceBatch>,
    pub geometry: ProjectedGeometry,
    pub source_range: std::ops::Range<usize>,
    pub proof: RowProof,
    pub lease: LeafLease,
}

impl std::fmt::Debug for ProjectedMarkdown {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProjectedMarkdown").finish_non_exhaustive()
    }
}

impl ProjectedMarkdown {
    pub fn reveal_text(&self, reveal: &super::reveal::PreparedReveal) -> Vec<ProjectedRevealText> {
        reveal.set_tail(self.geometry.tail);
        self.geometry
            .text
            .iter()
            .map(|leaf| {
                let fades = reveal.fades(leaf.slot, &leaf.text);
                let end = reveal.visible_end(leaf.slot, &leaf.text);
                ProjectedRevealText {
                    key: leaf.key.clone(),
                    text: Arc::clone(&leaf.text),
                    end,
                    fades,
                }
            })
            .collect()
    }
}

pub struct StoredProjectedMarkdown {
    pub element: Element,
    pub selection_batch: Arc<SelectionSourceBatch>,
    pub geometry: ProjectedGeometry,
    pub proof: super::stored::LeafProof,
}

impl std::fmt::Debug for StoredProjectedMarkdown {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StoredProjectedMarkdown")
            .finish_non_exhaustive()
    }
}

impl StoredProjectedMarkdown {
    pub fn reveal_text(&self, reveal: &super::reveal::PreparedReveal) -> Vec<ProjectedRevealText> {
        reveal.set_tail(self.geometry.tail);
        self.geometry
            .text
            .iter()
            .map(|leaf| ProjectedRevealText {
                key: leaf.key.clone(),
                text: Arc::clone(&leaf.text),
                end: reveal.visible_end(leaf.slot, &leaf.text),
                fades: reveal.fades(leaf.slot, &leaf.text),
            })
            .collect()
    }
}

struct StoredProjectedLeaf {
    leaf: Rc<super::stored::StoredLeaf>,
    prefix: Vec<u64>,
    shows_source: bool,
    selection_batch: Arc<SelectionSourceBatch>,
    body: LeafBody,
    texts: InlineTexts,
}

impl StoredProjectedLeaf {
    fn parts(&self) -> LeafParts<'_> {
        LeafParts {
            context: &self.leaf.context,
            table_continues: self.leaf.table_continues,
            content: &self.leaf.content,
            body: &self.body,
            texts: &self.texts,
        }
    }

    fn rich(&self) -> Option<&Rc<RichBlock>> {
        match &self.body {
            LeafBody::Rich(rich) => Some(rich),
            LeafBody::Flow | LeafBody::Code { .. } | LeafBody::Diagram { .. } => None,
        }
    }
}

struct WholeDocument {
    document: MarkdownDocument,
    leaves: Vec<Rc<PreparedLeaf>>,
}

fn paragraph(content: &IndexedLeafContent) -> Option<&[Span]> {
    match content {
        IndexedLeafContent::Block(Block::Paragraph { spans, .. }) => Some(spans),
        IndexedLeafContent::Block(
            Block::Heading { .. }
            | Block::Code(_)
            | Block::Html { .. }
            | Block::List { .. }
            | Block::Table(_),
        )
        | IndexedLeafContent::TableRow { .. } => None,
    }
}

type CopyButton = dyn Fn(&str, &str) -> Element;
type HeatmapReadout = dyn Fn(f32, &str, &str) -> Element;
type ImageEntry = (
    Arc<rich::media::image::ImageBlock>,
    String,
    Rc<RefCell<rich::media::image::ImageState>>,
);
type ImageComparisonEntry = (
    String,
    Rc<RefCell<rich::media::image_compare::view::CompareState>>,
);

pub struct CodeServices {
    pub copy: Rc<CopyButton>,
    pub copy_enabled: bool,
}

impl std::fmt::Debug for CodeServices {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CodeServices").finish_non_exhaustive()
    }
}

#[derive(Clone)]
pub struct MediaServices {
    pub width: f32,
    pub fetcher: crate::ui::media::source::MediaFetcher,
    pub images: crate::ui::media::image::Images,
    pub player: editor_audio::Player,
    pub audio_assets: crate::ui::media::audio::AudioAssets,
    pub model_assets: crate::ui::media::model::load::ModelAssets,
    pub image_assets: aqua::ImageAssets,
    pub model_capability: Rc<dyn Fn() -> Option<crate::ui::media::model::load::RendererCapability>>,
    pub scale: f32,
    pub effect: Rc<dyn Fn(crate::ui::media::preview::Effect)>,
    pub wake: aqua::mailbox::Wake,
}

impl std::fmt::Debug for MediaServices {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MediaServices").finish_non_exhaustive()
    }
}

impl MediaServices {
    const TALLEST_FRAME: f32 = 480.0;

    #[must_use]
    fn shown_size(&self) -> artisan_api::ImageSize {
        artisan_api::ImageSize::Fit(artisan_api::Edge::covering(
            self.width.max(Self::TALLEST_FRAME),
            self.scale,
        ))
    }
}

pub struct HeatmapServices {
    empty: Rc<dyn Fn(&str) -> Element>,
    readout: Rc<HeatmapReadout>,
    navigation_frame: Rc<dyn Fn(Element, Hsla) -> Element>,
}

impl std::fmt::Debug for HeatmapServices {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HeatmapServices").finish_non_exhaustive()
    }
}

impl HeatmapServices {
    #[expect(
        clippy::large_types_passed_by_value,
        reason = "each chart factory closure captures a theme copy"
    )]
    pub fn new(theme: ArtisanTheme) -> Self {
        Self {
            empty: Rc::new(move |label| charts::frame::empty(&theme, label)),
            readout: Rc::new(move |x, heading, value| {
                charts::frame::readout(&theme, x, heading, value)
            }),
            navigation_frame: Rc::new(charts::frame::navigation),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum PresenterError {
    #[error(transparent)]
    Parse(#[from] MarkdownError),
    #[error(transparent)]
    Index(#[from] super::MarkdownIndexError),
    #[error("Markdown inline rendering is unavailable: {0:?}")]
    Inline(LeafError),
    #[error("Markdown block rendering is unavailable: {0}")]
    Unavailable(&'static str),
    #[error("copy the text of Markdown leaf {leaf}")]
    Copy {
        leaf: usize,
        #[source]
        source: aqua_text::document::SelectionSourceError,
    },
}

type DiagramStates = HashMap<(String, usize), Rc<RefCell<DiagramState>>>;
type OwnedByLeaf<T> = HashMap<(Option<String>, usize), T>;

pub struct MarkdownPresenter {
    engine: MarkdownEngine,
    document: Option<WholeDocument>,
    projected: Option<ProjectedDocument>,
    leaves: RefCell<BTreeMap<usize, LeafSlot>>,
    displaced: RefCell<Vec<Rc<RichBlock>>>,
    stored_leaves: RefCell<HashMap<(String, usize), StoredProjectedLeaf>>,
    next_rich_id: Cell<u64>,
    proof: Arc<()>,
    waker: Wake,
    reveals: RefCell<HashMap<String, HashMap<usize, Rc<super::reveal::PreparedReveal>>>>,
    models: rich::media::model::ModelState,
    model_ids: RefCell<BTreeMap<String, BTreeSet<String>>>,
    #[cfg(not(target_arch = "wasm32"))]
    videos: crate::ui::media::video::Videos,
    audio: rich::media::audio::AudioState,
    audio_ids: RefCell<BTreeMap<String, BTreeSet<String>>>,
    media_services: RefCell<HashMap<String, MediaServices>>,
    media_invalidations: RefCell<HashMap<String, Rc<dyn Fn()>>>,
    images: RefCell<BTreeMap<String, ImageEntry>>,
    image_ids: RefCell<BTreeMap<String, BTreeSet<String>>>,
    image_comparisons: RefCell<BTreeMap<String, ImageComparisonEntry>>,
    image_comparison_ids: RefCell<BTreeMap<String, BTreeSet<String>>>,
    stats: StatsState,
    stats_ids: RefCell<BTreeMap<String, BTreeSet<String>>>,
    heatmaps: HeatmapState,
    heatmap_ids: RefCell<BTreeMap<String, BTreeSet<String>>>,
    spans: SpansState,
    spans_ids: RefCell<BTreeMap<String, BTreeSet<String>>>,
    hierarchies: HierarchyState,
    hierarchy_ids: RefCell<BTreeMap<String, BTreeSet<String>>>,
    charts: ChartState,
    chart_ids: RefCell<BTreeMap<String, BTreeSet<String>>>,
    copies: Rc<RefCell<HashMap<String, HashMap<String, crate::ui::code_copy::CodeCopyController>>>>,
    diagrams: RefCell<DiagramStates>,
    drawings: RefCell<OwnedByLeaf<Rc<Diagram>>>,
    fences: RefCell<OwnedByLeaf<Fence>>,
}

impl std::fmt::Debug for MarkdownPresenter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MarkdownPresenter").finish_non_exhaustive()
    }
}

#[derive(Clone, Copy)]
pub struct BodyServices<'a> {
    pub glyph: &'a rich::kit::GlyphFactory,
    pub invalidate: &'a Rc<dyn Fn()>,
    pub charts: Option<&'a HeatmapServices>,
    pub code: Option<&'a CodeServices>,
}

impl std::fmt::Debug for BodyServices<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BodyServices")
            .field("charts", &self.charts.is_some())
            .field("code", &self.code.is_some())
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RevealSlot {
    pub start: usize,
    pub last: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct SelectionPlace<'a> {
    pub document: SelectionDocumentId,
    pub order: &'a [u64],
}

#[derive(Clone, Copy)]
struct RichCall<'a> {
    entry: &'a RichIdentity,
    envelope: &'a rich::Envelope,
    id: &'a str,
    theme: &'a ArtisanTheme,
    glyph: &'a rich::kit::GlyphFactory,
    invalidate: &'a Rc<dyn Fn()>,
    heatmap: Option<&'a HeatmapServices>,
}

impl Default for MarkdownPresenter {
    fn default() -> Self {
        Self::waking(aqua::mailbox::Mailbox::new(NonZeroUsize::MIN).sender())
    }
}

impl MarkdownPresenter {
    #[must_use]
    pub fn waking(wake: aqua::mailbox::Sender<()>) -> Self {
        Self {
            engine: MarkdownEngine::default(),
            document: None,
            projected: None,
            leaves: RefCell::new(BTreeMap::new()),
            displaced: RefCell::new(Vec::new()),
            stored_leaves: RefCell::new(HashMap::new()),
            next_rich_id: Cell::new(0),
            proof: Arc::new(()),
            waker: Wake::new(wake),
            reveals: RefCell::new(HashMap::new()),
            models: rich::media::model::ModelState::default(),
            model_ids: RefCell::new(BTreeMap::new()),
            #[cfg(not(target_arch = "wasm32"))]
            videos: crate::ui::media::video::Videos::default(),
            audio: rich::media::audio::AudioState::default(),
            audio_ids: RefCell::new(BTreeMap::new()),
            media_services: RefCell::new(HashMap::new()),
            media_invalidations: RefCell::new(HashMap::new()),
            images: RefCell::new(BTreeMap::new()),
            image_ids: RefCell::new(BTreeMap::new()),
            image_comparisons: RefCell::new(BTreeMap::new()),
            image_comparison_ids: RefCell::new(BTreeMap::new()),
            stats: StatsState::default(),
            stats_ids: RefCell::new(BTreeMap::new()),
            heatmaps: HeatmapState::default(),
            heatmap_ids: RefCell::new(BTreeMap::new()),
            spans: SpansState::default(),
            spans_ids: RefCell::new(BTreeMap::new()),
            hierarchies: HierarchyState::default(),
            hierarchy_ids: RefCell::new(BTreeMap::new()),
            charts: ChartState::default(),
            chart_ids: RefCell::new(BTreeMap::new()),
            copies: Rc::new(RefCell::new(HashMap::new())),
            diagrams: RefCell::new(HashMap::new()),
            drawings: RefCell::new(HashMap::new()),
            fences: RefCell::new(HashMap::new()),
        }
    }

    pub fn is_current(&self, proof: &PreparationProof) -> bool {
        self.projected.is_some() && Arc::ptr_eq(&self.proof, &proof.0)
    }

    pub fn release(&self, id: &str) {
        self.stored_leaves
            .borrow_mut()
            .retain(|(owner, _), _| owner != id);
        self.reveals.borrow_mut().remove(id);
        #[cfg(not(target_arch = "wasm32"))]
        self.videos.release(&format!("{id}-link-"));
        self.media_services.borrow_mut().remove(id);
        self.media_invalidations.borrow_mut().remove(id);
        self.diagrams
            .borrow_mut()
            .retain(|(owner, _), _| owner != id);
        self.drawings
            .borrow_mut()
            .retain(|(owner, _), _| owner.as_deref() != Some(id));
        self.fences
            .borrow_mut()
            .retain(|(owner, _), _| owner.as_deref() != Some(id));
        if let Some(keys) = self.model_ids.borrow_mut().remove(id) {
            for key in keys {
                self.models.release(&key);
            }
        }
        if let Some(keys) = self.image_ids.borrow_mut().remove(id) {
            for key in keys {
                self.images.borrow_mut().remove(&key);
            }
        }
        if let Some(keys) = self.audio_ids.borrow_mut().remove(id) {
            for key in keys {
                self.audio.release(&key);
            }
        }
        if let Some(keys) = self.image_comparison_ids.borrow_mut().remove(id) {
            for key in keys {
                self.image_comparisons.borrow_mut().remove(&key);
            }
        }
        self.copies.borrow_mut().remove(id);
        if let Some(keys) = self.stats_ids.borrow_mut().remove(id) {
            for key in keys {
                self.stats.remove(&key);
            }
        }
        if let Some(keys) = self.heatmap_ids.borrow_mut().remove(id) {
            for key in keys {
                self.heatmaps.remove(&key);
            }
        }
        if let Some(keys) = self.spans_ids.borrow_mut().remove(id) {
            for key in keys {
                self.spans.remove(&key);
            }
        }
        if let Some(keys) = self.hierarchy_ids.borrow_mut().remove(id) {
            for key in keys {
                self.hierarchies.remove(&key);
            }
        }
        if let Some(keys) = self.chart_ids.borrow_mut().remove(id) {
            for key in keys {
                self.charts.remove(&key);
            }
        }
    }
}

fn enveloped(theme: &ArtisanTheme, envelope: &rich::Envelope, content: Element) -> Element {
    let current_theme = *theme;
    let text: charts::heatmap::EnvelopeTextFactory = Rc::new(move |value: &str, role, color| {
        rich::kit::text(&current_theme, value, role, color)
    });
    charts::heatmap::envelope(
        theme,
        envelope.title.as_deref(),
        envelope.subtitle.as_deref(),
        envelope.caption.as_deref(),
        content,
        &text,
    )
}

#[cfg(test)]
#[path = "../../../tests/markdown/presenter.rs"]
mod tests;
