use crate::ui::text::slice::slice;
use std::sync::Arc;

use aqua_text::document::{
    CopySubstitution, SelectionDocumentId, SelectionSource, SelectionSourceId, SourceSlice,
};
use aqua_text::{FontFamily, FontSlant, FontWeight, StyledSpan, TextInteractionRange, TextStyle};
use aqua_ui::element::{Element, ui};

use super::Span;
use super::inline::{InlineLayer, file_link_path, flatten_inline_with_swatches};
use crate::ui::kit::control::link::link_gradient;
use crate::ui::media::color;
use crate::ui::rich::actions::{OpenReference, ResourceScope, ShowCopyMenu};
use crate::ui::theme::{ArtisanTheme, Oklch, Opacity, ProseTypography};
use std::ops::Range;
use std::rc::Rc;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum InlineColor {
    Solid(Oklch),
    Link,
}

#[derive(Clone, Debug, PartialEq)]
pub struct InlineStyle {
    pub color: Option<InlineColor>,
    pub weight: Option<FontWeight>,
    pub slant: Option<FontSlant>,
    pub monospace: bool,
    pub cell: InlineCell,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InlineCell {
    Text,
    MentionGlyph,
    Image,
}

#[derive(Clone, Debug, PartialEq)]
pub struct InlineRun {
    pub range: Range<usize>,
    pub style: InlineStyle,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InlineLink {
    pub range: Range<usize>,
    pub destination: String,
}

#[derive(Debug)]
pub struct PreparedInline {
    pub source: SelectionSource,
    pub runs: Vec<InlineRun>,
    pub links: Vec<InlineLink>,
    pub interactions: Vec<TextInteractionRange>,
    pub code_ranges: Vec<Range<usize>>,
    pub file_icons: Vec<(usize, (editor_assets::AssetId, editor_assets::AssetId))>,
    pub mentions: Vec<InlineMention>,
    pub colors: Vec<InlineSwatch>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InlineMention {
    pub(crate) glyph: Range<usize>,
    pub(crate) kind: artisan_mentions::MentionKind,
}

impl InlineMention {
    const fn asset(&self) -> editor_assets::AssetId {
        match self.kind {
            artisan_mentions::MentionKind::Skill => editor_assets::AssetId::TABLER_FILE_SPARK,
            artisan_mentions::MentionKind::Thread => editor_assets::AssetId::TABLER_MESSAGE_CIRCLE,
            artisan_mentions::MentionKind::Image(_) => editor_assets::AssetId::TABLER_PHOTO,
        }
    }
}

const fn mention_color(theme: &ArtisanTheme, kind: artisan_mentions::MentionKind) -> Oklch {
    match kind {
        artisan_mentions::MentionKind::Skill => theme.colors.mention_skill,
        artisan_mentions::MentionKind::Thread => theme.colors.mention_connector,
        artisan_mentions::MentionKind::Image(_) => theme.colors.text_muted,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InlineSwatch {
    pub range: Range<usize>,
    pub slot: Range<usize>,
    pub value: String,
    pub alone: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkAction {
    OpenReference(OpenReference),
    OpenUrl(String),
}

impl PreparedInline {
    pub(super) fn resident_bytes(&self) -> usize {
        size_of::<Self>()
            + self.source.text.len()
            + self.source.separator.len()
            + self.source.order.capacity() * size_of::<u64>()
            + self.source.copies.capacity() * size_of::<CopySubstitution>()
            + self
                .source
                .copies
                .iter()
                .map(|copy| copy.replacement.len())
                .sum::<usize>()
            + self.runs.capacity() * size_of::<InlineRun>()
            + self.links.capacity() * size_of::<InlineLink>()
            + self
                .links
                .iter()
                .map(|link| link.destination.capacity())
                .sum::<usize>()
            + self.interactions.capacity() * size_of::<TextInteractionRange>()
            + self.code_ranges.capacity() * size_of::<Range<usize>>()
            + self.file_icons.capacity()
                * size_of::<(usize, (editor_assets::AssetId, editor_assets::AssetId))>()
            + self.mentions.capacity() * size_of::<InlineMention>()
            + self.colors.capacity() * size_of::<InlineSwatch>()
            + self
                .colors
                .iter()
                .map(|color| color.value.capacity())
                .sum::<usize>()
    }

    fn styled_spans_for(
        &self,
        theme: &ArtisanTheme,
        tone: BodyTone,
        heading: Option<u8>,
        table_header: Option<bool>,
    ) -> Vec<StyledSpan> {
        let mut base = TextStyle {
            families: vec![FontFamily::Named(theme.typography.sans.family.to_owned())],
            size_px: theme.typography.size(ProseTypography::BODY_SIZE_PX),
            line_height_px: theme.typography.size(ProseTypography::BODY_LINE_PX),
            weight: ProseTypography::BODY_WEIGHT,
            letter_spacing_em: Some(theme.typography.tracking_em),
            ..TextStyle::default()
        };
        let base_color = match (heading, table_header, tone) {
            (Some(_), _, _) | (None, Some(true), _) | (None, _, BodyTone::Foreground) => {
                theme.colors.text
            }
            (None, None | Some(false), BodyTone::Muted) => theme.colors.text_muted,
        };
        if let Some(level) = heading {
            let spec = ProseTypography::heading(level);
            base.families = vec![FontFamily::Named(
                theme.typography.heading.family.to_owned(),
            )];
            base.size_px = theme.typography.size(spec.size_px);
            base.line_height_px = theme.typography.size(spec.line_px);
            base.weight = ProseTypography::HEADING_WEIGHT;
        }
        if let Some(header) = table_header {
            base.size_px = theme.typography.size(ProseTypography::TABLE_SIZE_PX);
            base.line_height_px = theme.typography.size(ProseTypography::TABLE_LINE_PX);
            if header {
                base.weight = ProseTypography::STRONG_WEIGHT;
            }
        }
        let mut spans = Vec::new();
        let mut cursor = 0;
        for run in &self.runs {
            if cursor < run.range.start {
                spans.push(styled_span(
                    slice(&self.source.text, cursor..run.range.start),
                    base.clone(),
                    base_color,
                ));
            }
            let mut style = base.clone();
            if let Some(weight) = run.style.weight {
                style.weight = weight;
            }
            if let Some(slant) = run.style.slant {
                style.slant = slant;
            }
            if run.style.monospace {
                style.families = vec![FontFamily::Named(theme.typography.mono.family.to_owned())];
                style.letter_spacing_em = Some(0.0);
            }
            let cell = match run.style.cell {
                InlineCell::Text => None,
                InlineCell::MentionGlyph => Some(crate::ui::text::tokens::MENTION_GLYPH_CELL_PX),
                InlineCell::Image => Some(crate::ui::text::tokens::image_cell_px(style.size_px)),
            };
            if let Some(cell) = cell {
                spans.push(
                    StyledSpan::new(slice(&self.source.text, run.range.clone()), style)
                        .hsl_color([0.0, 0.0, 0.0, 0.0])
                        .inline_cell(cell)
                        .expect("invariant: a mention sigil is one grapheme in a fixed cell"),
                );
                cursor = run.range.end;
                continue;
            }
            let text = slice(&self.source.text, run.range.clone());
            spans.push(match run.style.color {
                None => styled_span(text, style, base_color),
                Some(InlineColor::Solid(color)) => styled_span(text, style, color),
                Some(InlineColor::Link) => {
                    StyledSpan::new(text, style).text_gradient(link_gradient(theme))
                }
            });
            cursor = run.range.end;
        }
        if cursor < self.source.text.len() {
            spans.push(styled_span(
                slice(&self.source.text, cursor..),
                base,
                base_color,
            ));
        }
        spans
    }

    pub fn link_action(&self, id: u64, scope: Option<ResourceScope>) -> Option<LinkAction> {
        let destination = &self.links.get(usize::try_from(id).ok()?)?.destination;
        Some(if let Some(path) = file_link_path(destination) {
            LinkAction::OpenReference(OpenReference {
                scope,
                path: path.to_string_lossy().into_owned(),
            })
        } else {
            LinkAction::OpenUrl(destination.clone())
        })
    }

    pub fn color_action(&self, byte: usize, position: aqua_core::Point) -> Option<ShowCopyMenu> {
        let color = self
            .colors
            .iter()
            .find(|color| color.range.contains(&byte))?;
        Some(ShowCopyMenu {
            position,
            entries: color::color_copy_entries(&color.value),
        })
    }
}

fn styled_span(text: &str, style: TextStyle, color: Oklch) -> StyledSpan {
    let color = color.to_reference_text_color();
    StyledSpan::new(text, style).hsl_color([
        color.hue_degrees,
        color.saturation,
        color.lightness,
        color.alpha,
    ])
}

#[expect(
    clippy::too_many_lines,
    reason = "one pass flattening inline spans into styled runs, links and colour ranges"
)]
pub fn prepare_inline(
    spans: &[Span],
    theme: &ArtisanTheme,
    source_id: SelectionSourceId,
    order: Vec<u64>,
    separator: impl Into<Arc<str>>,
) -> PreparedInline {
    let flat = flatten_inline_with_swatches(spans);
    let mut copies: Vec<_> = flat
        .colors
        .iter()
        .map(|color| CopySubstitution {
            range: color.slot.clone(),
            replacement: if color.alone {
                Arc::from(color.value.as_str())
            } else {
                Arc::from("")
            },
        })
        .collect();
    copies.extend(
        flat.file_slots
            .iter()
            .cloned()
            .map(|range| CopySubstitution {
                range,
                replacement: Arc::from(""),
            }),
    );
    copies.extend(
        flat.image_slots
            .iter()
            .map(|(range, index)| CopySubstitution {
                range: range.clone(),
                replacement: Arc::from(artisan_mentions::image_mark(*index)),
            }),
    );
    copies.extend(flat.breaks.into_iter().map(|range| CopySubstitution {
        range,
        replacement: Arc::from(""),
    }));
    copies.sort_by_key(|copy| copy.range.start);
    let styles: Vec<_> = flat
        .chains
        .iter()
        .map(|chain| {
            let mut style = InlineStyle {
                color: None,
                weight: None,
                slant: None,
                monospace: false,
                cell: InlineCell::Text,
            };
            for layer in chain {
                match layer {
                    InlineLayer::Code { in_link } => {
                        style.weight = Some(FontWeight::NORMAL);
                        style.monospace = true;
                        if !in_link {
                            style.color = Some(InlineColor::Solid(theme.colors.text_muted));
                        }
                    }
                    InlineLayer::Strong { in_link } => {
                        style.weight = Some(ProseTypography::STRONG_WEIGHT);
                        if !in_link {
                            style.color = Some(InlineColor::Solid(theme.colors.text));
                        }
                    }
                    InlineLayer::Emphasis => style.slant = Some(FontSlant::Italic),
                    InlineLayer::Link => {
                        style.color = Some(InlineColor::Link);
                        style.weight = Some(ProseTypography::LINK_WEIGHT);
                    }
                    InlineLayer::Command => {
                        style.color = Some(InlineColor::Solid(theme.colors.mention_command));
                        style.weight = Some(FontWeight::MEDIUM);
                    }
                    InlineLayer::Mention(kind) => {
                        style.color = Some(InlineColor::Solid(mention_color(theme, *kind)));
                        style.weight = Some(crate::ui::kit::TextRole::LabelStrong.spec().weight);
                    }
                    InlineLayer::MentionSigil(kind) => {
                        style.color = Some(InlineColor::Solid(mention_color(theme, *kind)));
                        style.weight = Some(crate::ui::kit::TextRole::LabelStrong.spec().weight);
                        style.cell = match kind {
                            artisan_mentions::MentionKind::Image(_) => InlineCell::Image,
                            artisan_mentions::MentionKind::Skill
                            | artisan_mentions::MentionKind::Thread => InlineCell::MentionGlyph,
                        };
                    }
                }
            }
            style
        })
        .collect();
    let runs = flat
        .runs
        .into_iter()
        .map(|(range, index)| InlineRun {
            range,
            style: styles[index].clone(),
        })
        .collect();
    let links: Vec<_> = flat
        .links
        .into_iter()
        .map(|link| InlineLink {
            range: link.range,
            destination: link.destination,
        })
        .collect();
    let interactions = links
        .iter()
        .enumerate()
        .map(|(index, link)| TextInteractionRange {
            id: index as u64,
            range: link.range.clone(),
        })
        .collect();
    PreparedInline {
        source: SelectionSource {
            id: source_id,
            order,
            text: flat.source.into(),
            separator: separator.into(),
            copies,
        },
        runs,
        links,
        interactions,
        code_ranges: flat.code_ranges,
        file_icons: flat.file_icons,
        mentions: flat
            .mention_slots
            .iter()
            .map(|mention| InlineMention {
                glyph: mention.sigil.clone(),
                kind: mention.kind,
            })
            .collect(),
        colors: flat
            .colors
            .into_iter()
            .map(|color| InlineSwatch {
                range: color.range,
                slot: color.slot,
                value: color.value,
                alone: color.alone,
            })
            .collect(),
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BodyTone {
    Muted,
    Foreground,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LeafError {
    StyledRuns,
    Links,
    InlineDecorations,
}

#[derive(Debug)]
pub struct ProseLeaf {
    pub element: Element,
    pub source: SelectionSource,
}

pub(crate) fn raw_leaf(
    raw: &str,
    theme: &ArtisanTheme,
    tone: BodyTone,
    document: SelectionDocumentId,
    source_id: SelectionSourceId,
    order: Vec<u64>,
    separator: impl Into<Arc<str>>,
) -> ProseLeaf {
    let color = match tone {
        BodyTone::Muted => theme.colors.text_muted,
        BodyTone::Foreground => theme.colors.text,
    };
    let style = TextStyle {
        families: vec![FontFamily::Named(theme.typography.sans.family.to_owned())],
        size_px: theme.typography.size(ProseTypography::BODY_SIZE_PX),
        line_height_px: theme.typography.size(ProseTypography::BODY_LINE_PX),
        weight: ProseTypography::BODY_WEIGHT,
        letter_spacing_em: Some(theme.typography.tracking_em),
        ..TextStyle::default()
    };
    let mut shown = String::new();
    let mut breaks = Vec::new();
    super::inline::wrap_tokens(raw, &mut shown, &mut breaks);
    let text: Arc<str> = Arc::from(shown);
    let element = ui::Text::new(text.to_string())
        .text_style(style.clone())
        .hsl_color(color.to_reference_text_color())
        .spans(vec![styled_span(&text, style, color)])
        .wrap(true)
        .selection_source_in(
            document,
            SourceSlice {
                source: source_id,
                range: 0..text.len(),
            },
        )
        .build();
    ProseLeaf {
        element,
        source: SelectionSource {
            id: source_id,
            order,
            text,
            separator: separator.into(),
            copies: breaks
                .into_iter()
                .map(|range| CopySubstitution {
                    range,
                    replacement: Arc::from(""),
                })
                .collect(),
        },
    }
}

#[derive(Clone, Copy)]
pub struct BodyContext<'a> {
    pub theme: &'a ArtisanTheme,
    pub tone: BodyTone,
    pub on_link: Option<&'a Rc<dyn Fn(LinkAction)>>,
    pub on_color: Option<&'a Rc<dyn Fn(ShowCopyMenu)>>,
    pub scope: Option<&'a ResourceScope>,
    pub images: &'a [Option<aqua_core::ImageRef>],
}

impl std::fmt::Debug for BodyContext<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BodyContext")
            .field("tone", &self.tone)
            .field("links", &self.on_link.is_some())
            .field("colors", &self.on_color.is_some())
            .field("scope", &self.scope)
            .finish_non_exhaustive()
    }
}

impl<'a> BodyContext<'a> {
    #[must_use]
    pub const fn plain(theme: &'a ArtisanTheme, tone: BodyTone) -> Self {
        Self {
            theme,
            tone,
            on_link: None,
            on_color: None,
            scope: None,
            images: &[],
        }
    }

    #[must_use]
    pub(crate) const fn with_tone(self, tone: BodyTone) -> Self {
        Self { tone, ..self }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LeafKind {
    Prose,
    Heading(u8),
    TableCell { header: bool },
}

#[derive(Debug)]
pub(crate) struct LeafSource {
    pub(crate) document: SelectionDocumentId,
    pub(crate) id: SelectionSourceId,
    pub(crate) order: Vec<u64>,
    pub(crate) separator: &'static str,
}

pub(crate) struct Sources<'a> {
    pub(crate) document: SelectionDocumentId,
    pub(crate) next_id: &'a mut dyn FnMut(usize) -> SelectionSourceId,
    pub(crate) collected: &'a mut Vec<SelectionSource>,
}

impl Sources<'_> {
    pub(crate) fn leaf(&mut self, order: Vec<u64>, separator: &'static str) -> LeafSource {
        LeafSource {
            document: self.document,
            id: (self.next_id)(self.collected.len()),
            order,
            separator,
        }
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "one interactive leaf: styled text, link and colour hit-testing, and its selection source"
)]
pub(crate) fn interactive_leaf(
    spans: &[Span],
    body: BodyContext<'_>,
    leaf: LeafSource,
    kind: LeafKind,
    opacity: Vec<aqua_core::scene::TextOpacityRange>,
) -> Result<ProseLeaf, LeafError> {
    let BodyContext { theme, tone, .. } = body;
    let LeafSource {
        document,
        id: source_id,
        order,
        separator,
    } = leaf;
    let on_link = body.on_link.cloned();
    let on_color = body.on_color.cloned();
    let reference_scope = body.scope.cloned();
    let (heading, table_header) = match kind {
        LeafKind::Prose => (None, None),
        LeafKind::Heading(level) => (Some(level), None),
        LeafKind::TableCell { header } => (None, Some(header)),
    };
    let prepared = prepare_inline(spans, theme, source_id, order, separator);
    if !prepared.colors.is_empty() && on_color.is_none() {
        return Err(LeafError::InlineDecorations);
    }
    if !prepared.links.is_empty() && on_link.is_none() {
        return Err(LeafError::Links);
    }
    let styled = prepared.styled_spans_for(theme, tone, heading, table_header);
    let mut base = TextStyle {
        families: vec![FontFamily::Named(theme.typography.sans.family.to_owned())],
        size_px: theme.typography.size(ProseTypography::BODY_SIZE_PX),
        line_height_px: theme.typography.size(ProseTypography::BODY_LINE_PX),
        weight: ProseTypography::BODY_WEIGHT,
        letter_spacing_em: Some(theme.typography.tracking_em),
        ..TextStyle::default()
    };
    if let Some(level) = heading {
        let spec = ProseTypography::heading(level);
        base.families = vec![FontFamily::Named(
            theme.typography.heading.family.to_owned(),
        )];
        base.size_px = theme.typography.size(spec.size_px);
        base.line_height_px = theme.typography.size(spec.line_px);
        base.weight = ProseTypography::HEADING_WEIGHT;
    }
    if let Some(header) = table_header {
        base.size_px = theme.typography.size(ProseTypography::TABLE_SIZE_PX);
        base.line_height_px = theme.typography.size(ProseTypography::TABLE_LINE_PX);
        if header {
            base.weight = ProseTypography::STRONG_WEIGHT;
        }
    }
    let source = prepared.source.clone();
    let interactions = prepared.interactions.clone();
    let mut paints = Vec::new();
    for (offset, (light, dark)) in &prepared.file_icons {
        let id = if theme.colors.mode.is_dark() {
            dark
        } else {
            light
        };
        let asset = editor_assets::get(*id);
        let base_color = if heading.is_some() || table_header == Some(true) {
            theme.colors.text
        } else {
            match tone {
                BodyTone::Muted => theme.colors.text_muted,
                BodyTone::Foreground => theme.colors.text,
            }
        };
        paints.push(aqua_ui::tree::TextInlinePaint {
            bytes: *offset..*offset + '\u{2003}'.len_utf8(),
            content: aqua_ui::tree::TextInlinePaintContent::Svg {
                source: Arc::from(asset.source),
                tint: (asset.presentation == editor_assets::Presentation::Tinted)
                    .then(|| base_color.to_reference_paint()),
            },
        });
    }
    for mention in &prepared.mentions {
        if let artisan_mentions::MentionKind::Image(index) = mention.kind
            && let Some(image) = body.images.get(index).cloned().flatten()
        {
            paints.push(aqua_ui::tree::TextInlinePaint {
                bytes: mention.glyph.clone(),
                content: crate::ui::text::tokens::image_paint(image, base.size_px, theme),
            });
            continue;
        }
        paints.push(aqua_ui::tree::TextInlinePaint {
            bytes: mention.glyph.clone(),
            content: aqua_ui::tree::TextInlinePaintContent::Svg {
                source: Arc::from(editor_assets::get(mention.asset()).source),
                tint: Some(
                    mention_color(theme, mention.kind)
                        .at(Opacity::MentionGlyph)
                        .to_reference_paint(),
                ),
            },
        });
    }
    for swatch in &prepared.colors {
        if let Some(color) = color::parse(&swatch.value) {
            let offset = swatch.slot.start + '\u{2060}'.len_utf8();
            paints.push(aqua_ui::tree::TextInlinePaint {
                bytes: offset..offset + '\u{2003}'.len_utf8(),
                content: aqua_ui::tree::TextInlinePaintContent::Swatch {
                    fill: color.reference_paint(),
                    edge: theme
                        .colors
                        .text
                        .at(Opacity::SwatchEdge)
                        .to_reference_paint(),
                    centered: swatch.alone,
                },
            });
        }
    }
    let prepared = Rc::new(prepared);
    let base_color = if heading.is_some() || table_header == Some(true) {
        theme.colors.text
    } else {
        match tone {
            BodyTone::Muted => theme.colors.text_muted,
            BodyTone::Foreground => theme.colors.text,
        }
    };
    let mut element = ui::Text::new(source.text.to_string())
        .text_style(base)
        .hsl_color(base_color.to_reference_text_color())
        .spans(styled)
        .text_opacity(opacity)
        .inline_paints(paints)
        .wrap(true)
        .interaction_ranges(interactions)
        .selection_source_in(
            document,
            SourceSlice {
                source: source_id,
                range: 0..source.text.len(),
            },
        )
        .build();
    if let Some(level) = heading {
        element = element.role(aqua_core::Role::Heading(level));
    }
    if let Some(language) = super::language::detected(&source.text) {
        element = element.aria_language(language);
    }
    if !source.copies.is_empty() {
        element = element.aria_label(accessible_text(&source));
    }
    if !prepared.links.is_empty() {
        let ring = aqua_ui::style::Style::new().focus_ring(
            theme.interaction.focus_ring_width,
            theme.colors.ring.to_paint(),
        );
        element = element.focusable(true).focus_visible_style(ring);
    }
    if let Some(on_link) = on_link {
        let prepared = Rc::clone(&prepared);
        element = element.on_input(
            aqua_ui::input::InputKind::TextRangeActivated,
            aqua_ui::input::EventPhase::Bubble,
            move |event| {
                if let aqua_ui::input::RoutedInput::TextRangeActivated { id, .. } = &event.input
                    && let Some(action) = prepared.link_action(*id, reference_scope.clone())
                {
                    on_link(action);
                    return aqua_ui::input::InputResponse::handled();
                }
                aqua_ui::input::InputResponse::default()
            },
        );
    }
    if let Some(on_color) = on_color {
        element = element.on_input(
            aqua_ui::input::InputKind::TextContext,
            aqua_ui::input::EventPhase::Bubble,
            move |event| {
                if let aqua_ui::input::RoutedInput::TextContext { pointer, byte } = &event.input
                    && let Some(action) = prepared.color_action(*byte, pointer.position)
                {
                    on_color(action);
                    return aqua_ui::input::InputResponse::handled();
                }
                aqua_ui::input::InputResponse::default()
            },
        );
    }
    Ok(ProseLeaf { element, source })
}

fn accessible_text(source: &SelectionSource) -> String {
    let mut text = String::with_capacity(source.text.len());
    let mut cursor = 0;
    for copy in &source.copies {
        if let Some(kept) = source.text.get(cursor..copy.range.start) {
            text.push_str(kept);
        }
        text.push_str(&copy.replacement);
        cursor = cursor.max(copy.range.end);
    }
    if let Some(rest) = source.text.get(cursor..) {
        text.push_str(rest);
    }
    text
}

pub fn prose_leaf(
    spans: &[Span],
    theme: &ArtisanTheme,
    tone: BodyTone,
    document: SelectionDocumentId,
    source_id: SelectionSourceId,
    order: Vec<u64>,
    separator: impl Into<Arc<str>>,
) -> Result<ProseLeaf, LeafError> {
    let flat = flatten_inline_with_swatches(spans);
    if !flat.file_slots.is_empty() || !flat.mention_slots.is_empty() || !flat.colors.is_empty() {
        return Err(LeafError::InlineDecorations);
    }
    if !flat.links.is_empty() {
        return Err(LeafError::Links);
    }
    if !flat.runs.is_empty() {
        return Err(LeafError::StyledRuns);
    }
    let color = match tone {
        BodyTone::Muted => theme.colors.text_muted,
        BodyTone::Foreground => theme.colors.text,
    };
    let style = TextStyle {
        families: vec![FontFamily::Named(theme.typography.sans.family.to_owned())],
        size_px: theme.typography.size(ProseTypography::BODY_SIZE_PX),
        line_height_px: theme.typography.size(ProseTypography::BODY_LINE_PX),
        weight: ProseTypography::BODY_WEIGHT,
        letter_spacing_em: Some(theme.typography.tracking_em),
        ..TextStyle::default()
    };
    let text: Arc<str> = flat.source.into();
    let span = styled_span(&text, style.clone(), color);
    let mut element = ui::Text::new(text.to_string())
        .text_style(style)
        .hsl_color(color.to_reference_text_color())
        .spans(vec![span])
        .wrap(true)
        .selection_source_in(
            document,
            SourceSlice {
                source: source_id,
                range: 0..text.len(),
            },
        )
        .build();
    if let Some(language) = super::language::detected(&text) {
        element = element.aria_language(language);
    }
    Ok(ProseLeaf {
        element,
        source: SelectionSource {
            id: source_id,
            order,
            text,
            separator: separator.into(),
            copies: flat
                .breaks
                .into_iter()
                .map(|range| CopySubstitution {
                    range,
                    replacement: Arc::from(""),
                })
                .collect(),
        },
    })
}

#[cfg(test)]
#[path = "../../../tests/markdown/visual.rs"]
mod tests;
