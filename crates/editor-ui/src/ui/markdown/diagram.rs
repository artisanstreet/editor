use std::cell::OnceCell;
use std::panic::AssertUnwindSafe;
use std::sync::{Arc, OnceLock};

use mermaid_rs_renderer::ir::Graph;
use mermaid_rs_renderer::{
    Layout, LayoutConfig, ParseOutput, Theme, compute_layout, measure_svg_dimensions,
    parse_mermaid_strict, render_svg,
};

use aqua_fonts_system::{FaceBytes, FontDatabase, Query, Stretch, Style, Weight};

use super::worker::{Late, Services};
use crate::ui::theme::{ArtisanTheme, Contrast, Oklch, ThemeMode};

pub(super) mod view;

const FONT_FAMILY: &str = "Spline Sans";
const FONT_SIZE_PX: f32 = 14.0;
const FALLBACK_SAMPLES: [char; 7] = ['日', 'あ', '한', 'ع', 'א', 'Ж', 'क'];
const FALLBACK_FAMILIES: [&str; 10] = [
    "Segoe UI",
    "Microsoft YaHei UI",
    "Yu Gothic UI",
    "Malgun Gothic",
    "Nirmala UI",
    "Noto Sans",
    "Noto Sans CJK SC",
    "Noto Sans Arabic",
    "Noto Sans Devanagari",
    "DejaVu Sans",
];

#[derive(Debug, thiserror::Error)]
enum LayoutError {
    #[error("parse the diagram")]
    Parse(#[source] ParseFailure),
    #[error("outline the diagram's text")]
    Outline(#[source] OutlineFailure),
    #[error("the diagram renderer panicked at {location}")]
    Panicked { location: String },
}

#[derive(Clone, Copy, Debug, thiserror::Error)]
enum ParseFailure {
    #[error("a participant used on line {line} is never declared")]
    UnknownParticipant { line: u32 },
    #[error("a block opened on line {opened_at} is never closed")]
    UnclosedBlock { opened_at: u32 },
    #[error("unexpected text at {line}:{col}")]
    UnexpectedToken { line: u32, col: u32 },
    #[error("an invalid directive at {line}:{col}")]
    InvalidDirective { line: u32, col: u32 },
    #[error("a kind of parse failure this Editor doesn't know")]
    Unclassified,
}

impl From<&mermaid_rs_renderer::ParseError> for ParseFailure {
    fn from(error: &mermaid_rs_renderer::ParseError) -> Self {
        use mermaid_rs_renderer::ParseError;
        match *error {
            ParseError::UnknownParticipant { line, .. } => Self::UnknownParticipant { line },
            ParseError::UnclosedSubgraph { opened_at } => Self::UnclosedBlock { opened_at },
            ParseError::UnexpectedToken { line, col, .. } => Self::UnexpectedToken { line, col },
            ParseError::InvalidDirective { line, col, .. } => Self::InvalidDirective { line, col },
            _ => Self::Unclassified,
        }
    }
}

#[derive(Clone, Copy, Debug, thiserror::Error)]
enum OutlineFailure {
    #[error("the outlined SVG is not UTF-8")]
    NotUtf8,
    #[error("the outlined SVG is compressed")]
    Compressed,
    #[error("the outlined SVG has too many elements")]
    TooManyElements,
    #[error("the outlined SVG has no valid size")]
    InvalidSize,
    #[error("the outlined SVG doesn't parse")]
    Unparsable,
}

impl From<&usvg::Error> for OutlineFailure {
    fn from(error: &usvg::Error) -> Self {
        match error {
            usvg::Error::NotAnUtf8Str => Self::NotUtf8,
            usvg::Error::SvgzFeatureNotEnabled | usvg::Error::MalformedGZip => Self::Compressed,
            usvg::Error::ElementsLimitReached => Self::TooManyElements,
            usvg::Error::InvalidSize => Self::InvalidSize,
            usvg::Error::ParsingFailed(_) => Self::Unparsable,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Palette {
    Dark,
    Light,
    DarkHigh,
    LightHigh,
}

const PALETTES: usize = Palette::LightHigh as usize + 1;

impl Palette {
    const fn of(theme: &ArtisanTheme) -> Self {
        match (theme.colors.mode, theme.colors.contrast) {
            (ThemeMode::Dark, Contrast::Standard) => Self::Dark,
            (ThemeMode::Light, Contrast::Standard) => Self::Light,
            (ThemeMode::Dark, Contrast::High) => Self::DarkHigh,
            (ThemeMode::Light, Contrast::High) => Self::LightHigh,
        }
    }

    fn theme(self) -> Theme {
        let (mode, contrast) = match self {
            Self::Dark => (ThemeMode::Dark, Contrast::Standard),
            Self::Light => (ThemeMode::Light, Contrast::Standard),
            Self::DarkHigh => (ThemeMode::Dark, Contrast::High),
            Self::LightHigh => (ThemeMode::Light, Contrast::High),
        };
        diagram_theme(ArtisanTheme::for_mode_and_contrast(mode, contrast))
    }
}

pub(super) struct Drawing {
    summary: String,
    layout: Layout,
    width: f32,
    height: f32,
}

type LateDrawing = Late<Option<Arc<Drawing>>>;
type LateInk = Late<Option<Arc<str>>>;

pub(super) enum Shown<'a> {
    Pending,
    Failed,
    Ready {
        drawing: &'a Arc<Drawing>,
        ink: Option<&'a Arc<str>>,
    },
}

pub(super) struct Diagram {
    source: Arc<str>,
    drawing: LateDrawing,
    inks: [OnceCell<LateInk>; PALETTES],
}

impl Diagram {
    pub(super) fn new(source: &Arc<str>) -> Self {
        Self {
            source: Arc::clone(source),
            drawing: Late::default(),
            inks: Default::default(),
        }
    }

    pub(super) const fn source(&self) -> &Arc<str> {
        &self.source
    }

    pub(super) fn failed(&self) -> bool {
        matches!(self.drawing.get(), Some(None))
            || self
                .inks
                .iter()
                .any(|ink| matches!(ink.get().and_then(Late::get), Some(None)))
    }

    pub(super) fn drawn(&self) -> Option<bool> {
        if self.failed() {
            return Some(false);
        }
        self.drawing.get().map(Option::is_some)
    }

    pub(super) fn arrivals(&self) -> usize {
        usize::from(self.drawing.get().is_some())
            + self
                .inks
                .iter()
                .filter(|ink| ink.get().is_some_and(|ink| ink.get().is_some()))
                .count()
    }

    pub(super) fn show(&self, theme: &ArtisanTheme, services: Services<'_>) -> Shown<'_> {
        let palette = Palette::of(theme);
        let ink = self.inks[palette as usize].get_or_init(|| self.draw(palette, services));
        if self.failed() {
            return Shown::Failed;
        }
        match self.drawing.get() {
            Some(Some(drawing)) => Shown::Ready {
                drawing,
                ink: ink.get().and_then(Option::as_ref),
            },
            Some(None) | None => Shown::Pending,
        }
    }

    fn draw(&self, palette: Palette, services: Services<'_>) -> LateInk {
        let ink = LateInk::default();
        let promised = ink.promise(services.wake);
        let drawing = self.drawing.promise(services.wake);
        let source = Arc::clone(&self.source);
        let started = services.engine.run(move || async move {
            if !promised.wanted() {
                return;
            }
            let known = if let Some(known) = drawing.known() {
                known
            } else {
                let drawn = lay_out(&source).map(Arc::new);
                drawing.keep(drawn.clone());
                drawn
            };
            promised.keep(known.and_then(|known| paint(&source, &known, palette)));
        });
        if let Err(error) = started {
            tracing::error!(
                bytes = self.source.len(),
                error = %diagnostics::chain(&error),
                "draw a diagram; it shows as its source"
            );
            ink.promise(services.wake).keep(None);
        }
        ink
    }
}

fn report(source: &str, error: &LayoutError) {
    match error {
        LayoutError::Panicked { .. } => tracing::error!(
            bytes = source.len(),
            error = %diagnostics::chain(error),
            "the diagram shows as its source"
        ),
        LayoutError::Parse(_) | LayoutError::Outline(_) => tracing::debug!(
            bytes = source.len(),
            error = %diagnostics::chain(error),
            "the diagram shows as its source"
        ),
    }
}

fn guarded<T>(work: impl FnOnce() -> Result<T, LayoutError>) -> Result<T, LayoutError> {
    diagnostics::crash::catch(AssertUnwindSafe(work)).map_err(|caught| LayoutError::Panicked {
        location: caught.location,
    })?
}

fn layout_config() -> LayoutConfig {
    LayoutConfig {
        fast_text_metrics: true,
        ..LayoutConfig::default()
    }
}

fn parsed(source: &str) -> Result<ParseOutput, LayoutError> {
    parse_mermaid_strict(source).map_err(|error| LayoutError::Parse(ParseFailure::from(&error)))
}

pub(super) fn parses(source: &str) -> bool {
    !source.trim().is_empty() && guarded(|| parsed(source)).is_ok()
}

fn lay_out(source: &str) -> Option<Drawing> {
    if source.trim().is_empty() {
        return None;
    }
    let laid_out = guarded(|| {
        let parsed = parsed(source)?;
        let config = layout_config();
        let layout = compute_layout(&parsed.graph, &Palette::Dark.theme(), &config);
        let size = measure_svg_dimensions(&layout, &config, None);
        Ok(Drawing {
            summary: summary(&parsed.graph),
            layout,
            width: size.width,
            height: size.height,
        })
    });
    match laid_out {
        Ok(drawing) => {
            let drawable = |length: f32| length.is_finite() && length >= 1.0;
            (drawable(drawing.width) && drawable(drawing.height)).then_some(drawing)
        }
        Err(error) => {
            report(source, &error);
            None
        }
    }
}

fn paint(source: &str, drawing: &Drawing, palette: Palette) -> Option<Arc<str>> {
    let painted = guarded(|| {
        outline_text(&render_svg(
            &drawing.layout,
            &palette.theme(),
            &layout_config(),
        ))
    });
    match painted {
        Ok(svg) => Some(Arc::from(svg)),
        Err(error) => {
            report(source, &error);
            None
        }
    }
}

fn summary(graph: &Graph) -> String {
    let name = |id: &str| {
        graph
            .nodes
            .get(id)
            .map(|node| node.label.trim())
            .filter(|label| !label.is_empty())
            .unwrap_or(id)
            .to_owned()
    };
    let mut nodes: Vec<_> = graph.nodes.values().collect();
    nodes.sort_by_key(|node| {
        (
            graph
                .node_order
                .get(&node.id)
                .copied()
                .unwrap_or(usize::MAX),
            node.id.as_str(),
        )
    });
    let mut parts = Vec::new();
    if let Some(title) = graph.pie_title.as_ref().or(graph.gantt_title.as_ref()) {
        parts.push(title.clone());
    }
    if !nodes.is_empty() {
        let labels: Vec<_> = nodes.iter().map(|node| name(&node.id)).collect();
        parts.push(format!("Nodes: {}", labels.join(", ")));
    }
    if !graph.edges.is_empty() {
        let edges: Vec<_> = graph
            .edges
            .iter()
            .map(|edge| {
                let arrow = if edge.directed { "→" } else { "—" };
                let relation = format!("{} {arrow} {}", name(&edge.from), name(&edge.to));
                match edge.label.as_deref().map(str::trim) {
                    Some(label) if !label.is_empty() => format!("{relation}: {label}"),
                    _ => relation,
                }
            })
            .collect();
        parts.push(format!("Links: {}", edges.join("; ")));
    }
    if !graph.pie_slices.is_empty() {
        let slices: Vec<_> = graph
            .pie_slices
            .iter()
            .map(|slice| format!("{}: {}", slice.label, slice.value))
            .collect();
        parts.push(format!("Slices: {}", slices.join(", ")));
    }
    if !graph.gantt_tasks.is_empty() {
        let tasks: Vec<_> = graph
            .gantt_tasks
            .iter()
            .map(|task| task.label.clone())
            .collect();
        parts.push(format!("Tasks: {}", tasks.join(", ")));
    }
    parts.join(". ")
}

fn diagram_fonts() -> &'static Arc<usvg::fontdb::Database> {
    static FONTS: OnceLock<Arc<usvg::fontdb::Database>> = OnceLock::new();
    FONTS.get_or_init(|| Arc::new(fonts_with_fallbacks(&mut FontDatabase::system())))
}

fn fonts_with_fallbacks(system: &mut FontDatabase) -> usvg::fontdb::Database {
    let mut fonts = usvg::fontdb::Database::new();
    for face in editor_assets::fonts::FACES {
        fonts.load_font_data(face.to_vec());
    }
    fonts.set_sans_serif_family(FONT_FAMILY);
    let mut chosen: Vec<FaceBytes> = Vec::new();
    let preferred = FALLBACK_FAMILIES.iter().filter_map(|family| {
        system.query(&Query {
            family,
            weight: Weight(400),
            stretch: Stretch::NORMAL,
            style: Style::Normal,
        })
    });
    let candidates: Vec<_> = preferred
        .chain(system.faces().map(|face| face.id))
        .collect();
    for sample in FALLBACK_SAMPLES {
        if editor_assets::fonts::FACES
            .iter()
            .map(|face| (*face, 0))
            .chain(chosen.iter().map(|face| (face.bytes(), face.index())))
            .any(|(bytes, index)| covers(bytes, index, sample))
        {
            continue;
        }
        if let Some(face) = candidates
            .iter()
            .filter_map(|id| system.face_bytes(*id))
            .find(|face| covers(face.bytes(), face.index(), sample))
        {
            chosen.push(face);
        }
    }
    for face in chosen {
        fonts.load_font_source(usvg::fontdb::Source::Binary(Arc::new(SystemFace(face))));
    }
    fonts
}

fn covers(bytes: &[u8], index: u32, character: char) -> bool {
    skrifa::FontRef::from_index(bytes, index).is_ok_and(|font| {
        skrifa::charmap::Charmap::new(&font)
            .map(character)
            .is_some()
    })
}

struct SystemFace(FaceBytes);

impl AsRef<[u8]> for SystemFace {
    fn as_ref(&self) -> &[u8] {
        self.0.bytes()
    }
}

fn diagram_options() -> usvg::Options<'static> {
    usvg::Options {
        font_family: FONT_FAMILY.to_owned(),
        fontdb: Arc::clone(diagram_fonts()),
        ..Default::default()
    }
}

fn outline_text(source: &str) -> Result<String, LayoutError> {
    let tree = usvg::Tree::from_str(source, &diagram_options())
        .map_err(|error| LayoutError::Outline(OutlineFailure::from(&error)))?;
    Ok(tree.to_string(&usvg::WriteOptions::default()))
}

fn diagram_theme(theme: &ArtisanTheme) -> Theme {
    let colors = &theme.colors;
    let text = hex(colors.text);
    let muted_text = hex(colors.text_muted);
    let node = hex(colors.raised);
    let raised = hex(colors.hover);
    let border = hex(colors.line_strong);
    let line = hex(colors.gray.step(9));
    let card = hex(colors.surface);
    let cluster = hex(colors.surface);
    let cluster_border = hex(colors.gray.step(5));
    let series = |offset: usize| colors.palette[offset % colors.palette.len()];

    let base = match colors.mode {
        ThemeMode::Dark => Theme::dark(),
        ThemeMode::Light => Theme::modern(),
    };
    Theme {
        font_family: FONT_FAMILY.to_owned(),
        font_size: FONT_SIZE_PX,
        background: "none".to_owned(),
        primary_color: node.clone(),
        primary_text_color: text.clone(),
        primary_border_color: border.clone(),
        line_color: line.clone(),
        secondary_color: raised.clone(),
        tertiary_color: node.clone(),
        edge_label_background: card,
        cluster_background: cluster,
        cluster_border,
        sequence_actor_fill: node.clone(),
        sequence_actor_border: border.clone(),
        sequence_actor_line: line,
        sequence_note_fill: raised.clone(),
        sequence_note_border: border.clone(),
        sequence_activation_fill: raised.clone(),
        sequence_activation_border: border.clone(),
        text_color: text.clone(),
        git_colors: std::array::from_fn(|index| hex(series(index))),
        git_inv_colors: std::array::from_fn(|index| hex(series(index + 4))),
        git_branch_label_colors: std::array::from_fn(|_| text.clone()),
        git_commit_label_color: text.clone(),
        git_commit_label_background: raised,
        git_tag_label_color: text.clone(),
        git_tag_label_background: node,
        git_tag_label_border: border,
        pie_colors: std::array::from_fn(|index| hex(series(index))),
        pie_title_text_color: text.clone(),
        pie_section_text_color: text.clone(),
        pie_legend_text_color: text,
        pie_stroke_color: hex(colors.background),
        pie_outer_stroke_color: muted_text,
        pie_opacity: 1.0,
        ..base
    }
}

fn hex(color: Oklch) -> String {
    let srgb = color.to_srgb();
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "the channel is clamped to 0..=255 first"
    )]
    let channel = |value: f32| format!("{:02x}", (value.clamp(0.0, 1.0) * 255.0).round() as u8);
    format!("#{}{}{}", channel(srgb.r), channel(srgb.g), channel(srgb.b))
}

#[cfg(test)]
#[path = "../../../tests/markdown/diagram.rs"]
mod tests;
