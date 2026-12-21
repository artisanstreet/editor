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
use super::{CodeFence, CodeTokenKind};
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

#[derive(Clone)]
struct Line {
    text: Arc<str>,
    tokens: Vec<(Range<usize>, CodeTokenKind)>,
    colors: Vec<Swatch>,
    breaks: Vec<Range<usize>>,
}

pub(super) struct Fence {
    source: String,
    lines: Vec<Line>,
}

pub(super) type CopyFactory = Rc<dyn Fn(&str, &str) -> Element>;

impl Fence {
    pub(super) fn resident_bytes(&self) -> usize {
        size_of::<Self>()
            + self.source.capacity()
            + self.lines.len() * size_of::<Line>()
            + self
                .lines
                .iter()
                .map(|line| {
                    line.text.len()
                        + line.tokens.capacity() * size_of::<(Range<usize>, CodeTokenKind)>()
                        + line.breaks.capacity() * size_of::<Range<usize>>()
                        + line.colors.capacity() * size_of::<Swatch>()
                        + line
                            .colors
                            .iter()
                            .map(|color| color.value.capacity())
                            .sum::<usize>()
                })
                .sum::<usize>()
    }
    pub(super) fn has_colors(&self) -> bool {
        self.lines.iter().any(|line| !line.colors.is_empty())
    }
    pub(super) fn new(fence: &CodeFence) -> Self {
        let source = fence.source.strip_suffix('\n').unwrap_or(&fence.source);
        let source = source.strip_suffix('\r').unwrap_or(source);
        let whole = 0..source.len();
        let colors = color::color_ranges(source, std::slice::from_ref(&whole));
        let shift = |offset: usize| {
            offset + SWATCH_SLOT.len() * colors.partition_point(|range| range.start < offset)
        };
        let mut shown = String::new();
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
        let tokens: Vec<_> = fence
            .tokens
            .as_deref()
            .unwrap_or_default()
            .iter()
            .filter(|token| {
                token.range.start <= token.range.end
                    && token.range.end <= source.len()
                    && source.is_char_boundary(token.range.start)
                    && source.is_char_boundary(token.range.end)
            })
            .map(|token| (shift(token.range.start)..shift(token.range.end), token.kind))
            .collect();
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
        let mut line_tokens: Vec<Vec<(Range<usize>, CodeTokenKind)>> =
            vec![Vec::new(); ranges.len()];
        for (token, kind) in &tokens {
            let first = ranges.partition_point(|range| range.end <= token.start);
            for (line, range) in ranges.iter().enumerate().skip(first) {
                if range.start >= token.end {
                    break;
                }
                let start = token.start.max(range.start);
                let end = token.end.min(range.end);
                if start < end {
                    line_tokens[line].push((start - range.start..end - range.start, *kind));
                }
            }
        }
        let mut line_colors: Vec<Vec<Swatch>> = vec![Vec::new(); ranges.len()];
        for color in &swatches {
            let line = ranges.partition_point(|range| range.end < color.range.start);
            if let Some(range) = ranges
                .get(line)
                .filter(|range| color.range.start >= range.start && color.range.end <= range.end)
            {
                line_colors[line].push(Swatch {
                    range: color.range.start - range.start..color.range.end - range.start,
                    slot: color.slot.start - range.start..color.slot.end - range.start,
                    value: color.value.clone(),
                });
            }
        }
        let lines: Vec<Line> = ranges
            .into_iter()
            .zip(line_tokens.into_iter().zip(line_colors))
            .map(|(range, (mut tokens, mut colors))| {
                let mut text = String::new();
                let mut breaks = Vec::new();
                super::inline::wrap_tokens(slice(&shown, range), &mut text, &mut breaks);
                if !breaks.is_empty() {
                    let offsets: Vec<_> = breaks
                        .iter()
                        .enumerate()
                        .map(|(i, r)| r.start - i * r.len())
                        .collect();
                    let shift = |r: &mut Range<usize>| {
                        r.start += offsets.partition_point(|at| *at <= r.start) * breaks[0].len();
                        r.end += offsets.partition_point(|at| *at < r.end) * breaks[0].len();
                    };
                    for (token, _) in &mut tokens {
                        shift(token);
                    }
                    for color in &mut colors {
                        shift(&mut color.slot);
                        shift(&mut color.range);
                    }
                }
                Line {
                    text: text.into(),
                    tokens,
                    colors,
                    breaks,
                }
            })
            .collect();
        Self {
            source: source.to_owned(),
            lines,
        }
    }

    pub(super) fn sources(
        &self,
        prefix: &[u64],
        source_id: &mut dyn FnMut(usize) -> SelectionSourceId,
        offset: usize,
    ) -> Vec<SelectionSource> {
        self.lines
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
                            .chain(entry.breaks.iter().cloned())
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
            .children(self.lines.iter().zip(sources).map(|(line, source)| {
                line_view(line, theme, document, source.id, on_color.cloned())
            }))
            .build();
        let placement = if self.source.contains('\n') {
            CopyPlacement::TopRight
        } else {
            CopyPlacement::CenterRight
        };
        card::render(
            theme,
            content,
            copy.map(|copy| (copy(id, &self.source), placement)),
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
    for (range, kind) in &line.tokens {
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
