use crate::ui::kit::TextRole;
use crate::ui::text::slice::slice;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use aqua_text::document::{
    CopySubstitution, SelectionDocumentId, SelectionSource, SelectionSourceId, SourceSlice,
};
use aqua_text::{StyledSpan, TextStyle};
use aqua_ui::element::{Element, ui};
use aqua_ui::input::{EventPhase, InputKind, InputResponse, RoutedInput};
use aqua_ui::style::{Length, Style};

use super::inline::SWATCH_SLOT;
use super::worker::{Late, Services};
use super::{CodeFence, CodeToken, CodeTokenKind, highlight};
use crate::ui::media::color;
use crate::ui::rich::actions::ShowCopyMenu;
use crate::ui::rich::code::card::{self, CopyPlacement};
use crate::ui::theme::{ArtisanTheme, Oklch, Opacity, ProseTypography};

#[derive(Clone)]
struct Swatch {
    range: Range<usize>,
    slot: Range<usize>,
    value: String,
}

type Token = (Range<usize>, CodeTokenKind);

const WRAP: &str = "\u{200b}";

struct Line {
    shown: Range<usize>,
    text: Arc<str>,
    colors: Vec<Swatch>,
    wraps: Vec<usize>,
}

impl Line {
    fn breaks(&self) -> impl Iterator<Item = Range<usize>> {
        self.wraps.iter().enumerate().map(|(passed, at)| {
            let start = at + passed * WRAP.len();
            start..start + WRAP.len()
        })
    }
}

fn wrapped(wraps: &[usize], range: Range<usize>) -> Range<usize> {
    range.start + wraps.partition_point(|at| *at <= range.start) * WRAP.len()
        ..range.end + wraps.partition_point(|at| *at < range.end) * WRAP.len()
}

struct FenceText {
    source: Arc<str>,
    visible: usize,
    swatches: Vec<Range<usize>>,
    lines: Vec<Line>,
}

#[derive(Clone)]
struct Highlight {
    language: String,
    tokens: Late<Vec<Vec<Token>>>,
}

#[derive(Clone)]
pub(super) struct Fence {
    text: Arc<FenceText>,
    highlight: Option<Highlight>,
}

pub(super) type CopyFactory = Rc<dyn Fn(&str, &str) -> Element>;

impl FenceText {
    fn new(raw: &Arc<str>) -> Self {
        let source = raw.strip_suffix('\n').unwrap_or(raw);
        let source = source.strip_suffix('\r').unwrap_or(source);
        let whole = 0..source.len();
        let colors = color::color_ranges(source, std::slice::from_ref(&whole));
        let mut shown = String::with_capacity(source.len());
        let mut swatches = Vec::new();
        let mut cursor = 0;
        for range in &colors {
            shown.push_str(slice(source, cursor..range.start));
            let start = shown.len();
            shown.push_str(SWATCH_SLOT);
            let slot = start..shown.len();
            shown.push_str(slice(source, range.clone()));
            swatches.push(Swatch {
                range: start..shown.len(),
                slot,
                value: slice(source, range.clone()).to_owned(),
            });
            cursor = range.end;
        }
        shown.push_str(slice(source, cursor..));
        let mut ranges = Vec::new();
        let mut start = 0;
        for part in shown.split_inclusive('\n') {
            let end = start + part.trim_end_matches('\n').len();
            ranges.push(start..end);
            start += part.len();
        }
        if ranges.is_empty() || shown.ends_with('\n') {
            ranges.push(start..start);
        }
        let mut swatches = swatches.into_iter().peekable();
        let lines = ranges
            .into_iter()
            .map(|range| {
                let mut text = String::new();
                let mut breaks = Vec::new();
                super::inline::wrap_tokens(slice(&shown, range.clone()), &mut text, &mut breaks);
                let wraps: Vec<usize> = breaks
                    .iter()
                    .enumerate()
                    .map(|(passed, at)| at.start - passed * WRAP.len())
                    .collect();
                let mut colors = Vec::new();
                while let Some(color) = swatches.next_if(|color| color.range.end <= range.end) {
                    if color.range.start >= range.start {
                        let local =
                            |part: Range<usize>| part.start - range.start..part.end - range.start;
                        colors.push(Swatch {
                            range: wrapped(&wraps, local(color.range)),
                            slot: wrapped(&wraps, local(color.slot)),
                            value: color.value,
                        });
                    }
                }
                Line {
                    shown: range,
                    text: text.into(),
                    colors,
                    wraps,
                }
            })
            .collect();
        Self {
            source: Arc::clone(raw),
            visible: source.len(),
            swatches: colors,
            lines,
        }
    }

    fn visible(&self) -> &str {
        slice(&self.source, ..self.visible)
    }

    fn line_tokens(&self, tokens: &[CodeToken]) -> Vec<Vec<Token>> {
        let shift = |offset: usize| {
            offset + SWATCH_SLOT.len() * self.swatches.partition_point(|range| range.start < offset)
        };
        let mut lines: Vec<Vec<Token>> = self.lines.iter().map(|_| Vec::new()).collect();
        for token in tokens.iter().filter(|token| {
            token.range.start <= token.range.end
                && token.range.end <= self.visible
                && self.source.is_char_boundary(token.range.start)
                && self.source.is_char_boundary(token.range.end)
        }) {
            let shown = shift(token.range.start)..shift(token.range.end);
            let first = self
                .lines
                .partition_point(|line| line.shown.end <= shown.start);
            for (line, tokens) in self.lines.iter().zip(&mut lines).skip(first) {
                if line.shown.start >= shown.end {
                    break;
                }
                let start = shown.start.max(line.shown.start);
                let end = shown.end.min(line.shown.end);
                if start < end {
                    let local = start - line.shown.start..end - line.shown.start;
                    tokens.push((wrapped(&line.wraps, local), token.kind));
                }
            }
        }
        lines
    }
}

impl Highlight {
    fn start(
        text: &Arc<FenceText>,
        language: &str,
        grammar: highlight::Grammar,
        services: Services<'_>,
    ) -> Self {
        let tokens = Late::default();
        let promise = tokens.promise(services.wake);
        let source = Arc::clone(text);
        let started = services.engine.run(move || async move {
            if promise.wanted() {
                let found = highlight::tokens(grammar, &source.source).await;
                promise.keep(source.line_tokens(&found));
            }
        });
        if let Err(error) = started {
            tracing::error!(
                language,
                error = %diagnostics::chain(&error),
                "highlight a code block; it stays plain"
            );
        }
        Self {
            language: language.to_owned(),
            tokens,
        }
    }
}

impl Fence {
    pub(super) fn has_colors(&self) -> bool {
        self.text.lines.iter().any(|line| !line.colors.is_empty())
    }

    pub(super) fn new(code: &CodeFence, services: Services<'_>, previous: Option<&Self>) -> Self {
        let grammar = code
            .language
            .as_deref()
            .filter(|_| code.closed)
            .and_then(|language| Some((language, highlight::Grammar::from_tag(language)?)));
        if let Some(previous) = previous.filter(|previous| previous.text.source == code.source) {
            let highlight = grammar.map(|(language, grammar)| {
                previous
                    .highlight
                    .as_ref()
                    .filter(|known| known.language == language)
                    .cloned()
                    .unwrap_or_else(|| {
                        Highlight::start(&previous.text, language, grammar, services)
                    })
            });
            return Self {
                text: Arc::clone(&previous.text),
                highlight,
            };
        }
        let text = Arc::new(FenceText::new(&code.source));
        let highlight =
            grammar.map(|(language, grammar)| Highlight::start(&text, language, grammar, services));
        Self { text, highlight }
    }

    pub(super) fn plain(source: &Arc<str>) -> Self {
        Self {
            text: Arc::new(FenceText::new(source)),
            highlight: None,
        }
    }

    pub(super) fn colored(&self) -> bool {
        self.highlight
            .as_ref()
            .is_some_and(|highlight| highlight.tokens.get().is_some())
    }

    fn tokens(&self, line: usize) -> &[Token] {
        self.highlight
            .as_ref()
            .and_then(|highlight| highlight.tokens.get())
            .and_then(|lines| lines.get(line))
            .map_or(&[], Vec::as_slice)
    }

    pub(super) fn sources(
        &self,
        prefix: &[u64],
        source_id: &mut dyn FnMut(usize) -> SelectionSourceId,
        offset: usize,
    ) -> Vec<SelectionSource> {
        self.text
            .lines
            .iter()
            .enumerate()
            .map(|(line, entry)| {
                let mut order = prefix.to_vec();
                order.push(line as u64);
                SelectionSource {
                    id: source_id(offset + line),
                    order,
                    text: Arc::clone(&entry.text),
                    separator: Arc::from("\n"),
                    copies: {
                        let mut copies: Vec<_> = entry
                            .colors
                            .iter()
                            .map(|color| color.slot.clone())
                            .chain(entry.breaks())
                            .map(|range| CopySubstitution {
                                range,
                                replacement: Arc::from(""),
                            })
                            .collect();
                        copies.sort_by_key(|copy| copy.range.start);
                        copies
                    },
                }
            })
            .collect()
    }

    pub(super) fn render(
        &self,
        id: &str,
        theme: &ArtisanTheme,
        document: SelectionDocumentId,
        sources: &[SelectionSource],
        copy: Option<CopyFactory>,
        on_color: Option<&Rc<dyn Fn(ShowCopyMenu)>>,
    ) -> Element {
        let content = ui::Container::column()
            .width(Length::Pct(100.0))
            .children(self.text.lines.iter().zip(sources).enumerate().map(
                |(at, (line, source))| {
                    let tokens = self.tokens(at);
                    line_view(line, tokens, theme, document, source.id, on_color.cloned())
                },
            ))
            .build();
        let source = self.text.visible();
        let placement = if source.contains('\n') {
            CopyPlacement::TopRight
        } else {
            CopyPlacement::CenterRight
        };
        card::render(
            theme,
            content,
            copy.map(|copy| (copy(id, source), placement)),
        )
    }
}

fn token_color(theme: &ArtisanTheme, kind: CodeTokenKind) -> Oklch {
    match kind {
        CodeTokenKind::Comment => theme.colors.syntax.comment,
        CodeTokenKind::Str => theme.colors.syntax.string,
        CodeTokenKind::Number => theme.colors.syntax.number,
        CodeTokenKind::Keyword => theme.colors.syntax.keyword,
        CodeTokenKind::Type => theme.colors.syntax.r#type,
        CodeTokenKind::Function => theme.colors.syntax.function,
        CodeTokenKind::Plain => theme.colors.text,
    }
}

fn line_view(
    line: &Line,
    tokens: &[Token],
    theme: &ArtisanTheme,
    document: SelectionDocumentId,
    id: SelectionSourceId,
    on_color: Option<Rc<dyn Fn(ShowCopyMenu)>>,
) -> Element {
    let style = TextStyle {
        letter_spacing_em: Some(0.0),
        ..TextRole::Code.style(theme)
    };
    let mut spans = Vec::new();
    let mut cursor = 0;
    for (range, kind) in tokens {
        if cursor < range.start {
            spans.push(span(
                slice(&line.text, cursor..range.start),
                &style,
                theme.colors.text,
            ));
        }
        if cursor <= range.start {
            spans.push(span(
                slice(&line.text, range.clone()),
                &style,
                token_color(theme, *kind),
            ));
            cursor = range.end;
        }
    }
    if cursor < line.text.len() {
        spans.push(span(slice(&line.text, cursor..), &style, theme.colors.text));
    }
    if spans.is_empty() {
        spans.push(span("", &style, theme.colors.text));
    }
    let paints = line
        .colors
        .iter()
        .filter_map(|color| {
            let start = color.slot.start + '\u{2060}'.len_utf8();
            Some(aqua_ui::tree::TextInlinePaint {
                bytes: start..start + '\u{2003}'.len_utf8(),
                content: aqua_ui::tree::TextInlinePaintContent::Swatch {
                    fill: color::parse(&color.value)?.reference_paint(),
                    edge: theme
                        .colors
                        .text
                        .at(Opacity::SwatchEdge)
                        .to_reference_paint(),
                    centered: false,
                },
            })
        })
        .collect();
    let mut element = ui::Text::new(line.text.to_string())
        .text_style(style)
        .hsl_color(theme.colors.text.to_reference_text_color())
        .spans(spans)
        .inline_paints(paints)
        .wrap(true)
        .selection_source_in(
            document,
            SourceSlice {
                source: id,
                range: 0..line.text.len(),
            },
        )
        .build();
    if let Some(on_color) = on_color {
        let colors = line.colors.clone();
        element = element.on_input(InputKind::TextContext, EventPhase::Bubble, move |event| {
            if let RoutedInput::TextContext { pointer, byte } = &event.input
                && let Some(color) = colors.iter().find(|color| color.range.contains(byte))
            {
                on_color(ShowCopyMenu {
                    position: pointer.position,
                    entries: color::color_copy_entries(&color.value),
                });
                return InputResponse::handled();
            }
            InputResponse::default()
        });
    }
    element.style(
        Style::new()
            .width(Length::Pct(100.0))
            .min_height(Length::Px(
                theme.typography.size(ProseTypography::CODE_LINE_PX),
            )),
    )
}

fn span(text: &str, style: &TextStyle, color: Oklch) -> StyledSpan {
    let paint = color.to_reference_text_color();
    StyledSpan::new(text, style.clone()).hsl_color([
        paint.hue_degrees,
        paint.saturation,
        paint.lightness,
        paint.alpha,
    ])
}

#[cfg(test)]
#[path = "../../../tests/markdown/fence.rs"]
mod tests;
