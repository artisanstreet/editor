use aqua_core::scene::TextShimmer;
use aqua_text::{StyledSpan, TextStyle, overflow::OverflowMode};
use aqua_ui::{
    element::{Container, Element, Key, Text},
    style::{Length, Style},
    tree::hash_key,
};

use super::theme::ArtisanTheme;

pub fn sweep(theme: &ArtisanTheme, key: u64) -> TextShimmer {
    TextShimmer {
        key,
        spread: 36.0,
        target: theme.colors.text.to_reference_text_color(),
        duration: std::time::Duration::from_secs(2),
        delay: std::time::Duration::ZERO,
    }
}

#[derive(Debug)]
pub struct ShimmerText {
    id: Key,
    content: String,
    theme: ArtisanTheme,
    truncate: bool,
    spans: Vec<StyledSpan>,
    active: bool,
    reduced_motion: bool,
}

impl ShimmerText {
    #[expect(
        clippy::large_types_passed_by_value,
        reason = "the shimmer text stores this theme copy and paints from it when built"
    )]
    pub fn new(id: impl Into<Key>, content: impl Into<String>, theme: ArtisanTheme) -> Self {
        Self {
            id: id.into(),
            content: content.into(),
            theme,
            truncate: false,
            spans: Vec::new(),
            active: true,
            reduced_motion: false,
        }
    }

    #[must_use]
    pub fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }

    #[must_use]
    pub fn reduced_motion(mut self, reduced_motion: bool) -> Self {
        self.reduced_motion = reduced_motion;
        self
    }

    #[must_use]
    pub fn truncate(mut self) -> Self {
        self.truncate = true;
        self
    }
    #[must_use]
    pub fn spans(mut self, spans: Vec<StyledSpan>) -> Self {
        self.spans = spans;
        self
    }

    pub fn build(&self, typography: TextStyle) -> Element {
        let color = self.theme.colors.text_muted.to_reference_text_color();
        let mut text = Text::new(self.content.clone())
            .text_style(typography)
            .hsl_color(color);
        if !self.spans.is_empty() {
            text = text.spans(self.spans.clone());
        }
        if self.truncate {
            text = text.overflow(OverflowMode::EndEllipsis);
        }
        let style = Style::new()
            .min_width(Length::Px(0.0))
            .hsl_text_color(color);
        let style = if self.active && !self.reduced_motion {
            style.text_shimmer(sweep(&self.theme, hash_key(self.id.clone())))
        } else {
            style
        };
        Container::new()
            .style(style)
            .child(text.build())
            .build()
            .with_key(self.id.clone())
    }
}
