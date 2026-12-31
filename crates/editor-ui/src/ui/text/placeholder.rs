use std::borrow::Cow;

use aqua_ui::element::{Container, Element, Text};
use aqua_ui::style::Style;

use super::metrics::EditorMetrics;
use crate::ui::theme::ArtisanTheme;

pub const COMMAND_KEY: &str = if cfg!(any(target_os = "macos", target_os = "ios")) {
    "Cmd"
} else {
    "Ctrl"
};

const WORD_GAP: f32 = 6.0;
const KEY_GAP: f32 = 3.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Piece<'a> {
    Words(&'a str),
    Chord(&'a [&'a str]),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Placeholder<'a> {
    Text(&'a str),
    WithKeys(&'a [Piece<'a>]),
}

impl<'a> From<&'a str> for Placeholder<'a> {
    fn from(text: &'a str) -> Self {
        Self::Text(text)
    }
}

impl<'a> Placeholder<'a> {
    #[must_use]
    pub fn spoken(self) -> Cow<'a, str> {
        match self {
            Self::Text(text) => Cow::Borrowed(text),
            Self::WithKeys(pieces) => Cow::Owned(
                pieces
                    .iter()
                    .map(|piece| match piece {
                        Piece::Words(words) => Cow::Borrowed(*words),
                        Piece::Chord(keys) => Cow::Owned(keys.join("+")),
                    })
                    .collect::<Vec<_>>()
                    .join(" "),
            ),
        }
    }

    pub(super) const fn native_text(self) -> &'a str {
        match self {
            Self::Text(text) => text,
            Self::WithKeys(_) => "",
        }
    }
}

pub(super) fn hint_text(theme: &ArtisanTheme, metrics: &EditorMetrics, text: &str) -> Element {
    Text::new(text)
        .text_style(metrics.text_style.clone())
        .color(metrics.placeholder)
        .hsl_color(theme.colors.text_muted.to_reference_text_color())
        .overflow(aqua_text::overflow::OverflowMode::EndEllipsis)
        .build()
        .exclude_from_hit_testing()
}

pub(super) fn with_keys(
    theme: &ArtisanTheme,
    metrics: &EditorMetrics,
    pieces: &[Piece<'_>],
) -> Element {
    Container::row()
        .style(
            Style::new()
                .min_width(aqua_ui::style::px(0.0))
                .align(aqua_ui::AlignItems::CENTER)
                .gap(WORD_GAP),
        )
        .children(pieces.iter().map(|piece| {
            match piece {
                Piece::Words(words) => hint_text(theme, metrics, words),
                Piece::Chord(keys) => Container::row()
                    .style(Style::new().flex_shrink(0.0).gap(KEY_GAP))
                    .children(
                        keys.iter()
                            .map(|key| crate::ui::badge::shortcut(theme, *key)),
                    )
                    .build(),
            }
        }))
        .build()
        .exclude_from_hit_testing()
        .aria_hidden()
}
