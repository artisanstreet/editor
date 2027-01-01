use crate::ui::text::slice::slice;
use std::ops::Range;

use super::editor::{StyledToken, TokenGlyph};
use crate::ui::carved::face::Outline;
use crate::ui::kit::TextRole;
use crate::ui::theme::{ArtisanTheme, Oklch, Opacity};
use aqua_text::{InlineCellError, StyledSpan, TextStyle};

pub(crate) const MENTION_GLYPH_CELL_PX: f32 = 20.0;

const IMAGE_CELL_EM: f32 = 1.25;

pub(crate) const IMAGE_SLOT: char = '\u{fffc}';

#[must_use]
pub(crate) fn image_cell_px(text_size_px: f32) -> f32 {
    text_size_px * IMAGE_CELL_EM
}

#[must_use]
pub(crate) fn image_paint(
    image: aqua_core::ImageRef,
    text_size_px: f32,
    theme: &ArtisanTheme,
) -> aqua_ui::tree::TextInlinePaintContent {
    aqua_ui::tree::TextInlinePaintContent::Image {
        image,
        size: text_size_px,
        roundness: 0.30,
        rings: Outline::of(theme).rings(),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PictureSlot {
    pub range: Range<usize>,
    pub image: Option<aqua_core::ImageRef>,
}

#[must_use]
pub fn pictured(
    role: TextRole,
    theme: &ArtisanTheme,
    text: &str,
    slots: Vec<PictureSlot>,
) -> aqua_ui::element::Text {
    let style = role.style(theme);
    let mut spans = Vec::with_capacity(slots.len() * 2 + 1);
    let mut paints = Vec::with_capacity(slots.len());
    let mut shown = 0;
    for PictureSlot { range, image } in slots {
        if shown < range.start {
            spans.push(StyledSpan::new(
                slice(text, shown..range.start),
                style.clone(),
            ));
        }
        spans.push(
            StyledSpan::new(slice(text, range.clone()), style.clone())
                .hsl_color([0.0, 0.0, 0.0, 0.0])
                .inline_cell(image_cell_px(style.size_px))
                .expect("invariant: a picture slot is one grapheme in a fixed cell"),
        );
        paints.push(aqua_ui::tree::TextInlinePaint {
            bytes: range.clone(),
            content: image.map_or_else(
                || aqua_ui::tree::TextInlinePaintContent::Svg {
                    source: editor_assets::get(editor_assets::AssetId::TABLER_PHOTO)
                        .source
                        .into(),
                    tint: Some(
                        theme
                            .colors
                            .text_muted
                            .at(Opacity::MentionGlyph)
                            .to_reference_paint(),
                    ),
                },
                |image| image_paint(image, style.size_px, theme),
            ),
        });
        shown = range.end;
    }
    if shown < text.len() {
        spans.push(StyledSpan::new(slice(text, shown..), style));
    }
    role.text(theme, text.to_owned())
        .spans(spans)
        .inline_paints(paints)
}

#[derive(Clone, Debug, PartialEq)]
pub struct GlyphToken {
    pub range: Range<usize>,
    pub glyph: TokenGlyph,
    pub color: Oklch,
}

#[must_use]
pub fn tinted(tokens: Vec<StyledToken>, range: &Range<usize>, color: Oklch) -> Vec<StyledToken> {
    let tint = |range: Range<usize>| StyledToken {
        range,
        color: Some(color),
        font_weight: None,
        glyph: None,
    };
    let mut result = Vec::with_capacity(tokens.len() + 1);
    let mut at = range.start;
    for token in tokens {
        if token.range.start < range.end && token.range.end > range.start {
            if at < token.range.start {
                result.push(tint(at..token.range.start));
            }
            at = token.range.end;
        } else if token.range.start >= range.end && at < range.end {
            result.push(tint(at..range.end));
            at = range.end;
        }
        result.push(token);
    }
    if at < range.end {
        result.push(tint(at..range.end));
    }
    result
}

#[derive(Debug)]
pub struct CompiledTokens {
    pub spans: Vec<StyledSpan>,
    pub glyphs: Vec<GlyphToken>,
}

pub fn compile_tokens(
    text: &str,
    base: &TextStyle,
    foreground: Oklch,
    tokens: &[StyledToken],
    sigil_advance: impl Fn(char) -> f32,
) -> Result<CompiledTokens, InlineCellError> {
    let mut spans = Vec::new();
    let mut glyphs = Vec::new();
    let mut end = 0;
    for token in tokens {
        let range = &token.range;
        if end > range.start || range.start >= range.end || text.get(range.clone()).is_none() {
            continue;
        }
        if end < range.start {
            spans.push(StyledSpan::new(slice(text, end..range.start), base.clone()));
        }
        let mut style = base.clone();
        if let Some(weight) = token.font_weight {
            style.weight = weight;
        }
        let mut start = range.start;
        if let Some(glyph) = token.glyph.clone()
            && let Some(sigil) = slice(text, range.clone()).chars().next()
        {
            let sigil_end = start + sigil.len_utf8();
            let cell = match &glyph {
                TokenGlyph::Icon(_) => MENTION_GLYPH_CELL_PX.max(sigil_advance(sigil)),
                TokenGlyph::Image(_) => image_cell_px(style.size_px),
            };
            let span = StyledSpan::new(slice(text, start..sigil_end), style.clone())
                .hsl_color([0.0, 0.0, 0.0, 0.0])
                .inline_cell(cell)?;
            spans.push(span);
            glyphs.push(GlyphToken {
                range: start..sigil_end,
                glyph,
                color: token.color.unwrap_or(foreground).at(Opacity::MentionGlyph),
            });
            start = sigil_end;
        }
        if start < range.end {
            let mut span = StyledSpan::new(slice(text, start..range.end), style);
            if let Some(color) = token.color {
                let hsla = color.to_reference_text_color();
                span = span.hsl_color([
                    hsla.hue_degrees,
                    hsla.saturation,
                    hsla.lightness,
                    hsla.alpha,
                ]);
            }
            spans.push(span);
        }
        end = range.end;
    }
    if end < text.len() {
        spans.push(StyledSpan::new(slice(text, end..), base.clone()));
    }
    Ok(CompiledTokens { spans, glyphs })
}
