use crate::ui::theme::{ArtisanTheme, ProseTypography};
use aqua_text::{FontFamily, FontWeight, TextStyle};
use aqua_ui::element::{Text, TextSource};
use aqua_ui::style::Style;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Face {
    Sans,
    Mono,
}

impl Face {
    pub(crate) fn style(
        self,
        theme: &ArtisanTheme,
        size_px: f32,
        line_height_px: f32,
        weight: FontWeight,
    ) -> TextStyle {
        let (family, tracking) = match self {
            Self::Sans => (theme.typography.sans.family, theme.typography.tracking_em),
            Self::Mono => (theme.typography.mono.family, 0.0),
        };
        TextStyle {
            families: vec![FontFamily::Named(family.to_owned())],
            size_px,
            line_height_px,
            weight,
            letter_spacing_em: Some(tracking),
            ..TextStyle::default()
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextSpec {
    size: f32,
    line: f32,
    pub weight: FontWeight,
    face: Face,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum TextRole {
    Caption,
    Label,
    LabelStrong,
    Title,
    Prose,
    Code,
    Heading,
}

const fn sans(size: f32, line: f32, weight: FontWeight) -> TextSpec {
    TextSpec {
        size,
        line,
        weight,
        face: Face::Sans,
    }
}

impl TextRole {
    #[must_use]
    pub const fn spec(self) -> TextSpec {
        match self {
            Self::Caption => sans(12.0, 16.0, FontWeight::NORMAL),
            Self::Label => sans(14.0, 20.0, FontWeight::NORMAL),
            Self::LabelStrong => sans(14.0, 20.0, FontWeight::MEDIUM),
            Self::Title => sans(14.0, 20.0, FontWeight(600)),
            Self::Prose => sans(
                ProseTypography::BODY_SIZE_PX,
                ProseTypography::BODY_LINE_PX,
                ProseTypography::BODY_WEIGHT,
            ),
            Self::Code => TextSpec {
                size: ProseTypography::CODE_SIZE_PX,
                line: ProseTypography::CODE_LINE_PX,
                weight: FontWeight::NORMAL,
                face: Face::Mono,
            },
            Self::Heading => sans(20.0, 28.0, FontWeight::MEDIUM),
        }
    }

    #[must_use]
    pub fn line_px(self, theme: &ArtisanTheme) -> f32 {
        theme.typography.size(self.spec().line)
    }

    #[must_use]
    pub fn style(self, theme: &ArtisanTheme) -> TextStyle {
        let spec = self.spec();
        spec.face.style(
            theme,
            theme.typography.size(spec.size),
            self.line_px(theme),
            spec.weight,
        )
    }

    #[must_use]
    pub fn strong_style(self, theme: &ArtisanTheme) -> TextStyle {
        let mut style = self.style(theme);
        style.weight = Self::Title.spec().weight;
        style
    }

    #[must_use]
    pub fn strong_text(self, theme: &ArtisanTheme, words: impl TextSource) -> Text {
        self.text(theme, words).text_style(self.strong_style(theme))
    }

    #[must_use]
    pub fn text(self, theme: &ArtisanTheme, words: impl TextSource) -> Text {
        self.inheriting_color(theme, words)
            .hsl_color(theme.colors.text.to_reference_text_color())
    }

    #[must_use]
    pub fn inheriting_color(self, theme: &ArtisanTheme, words: impl TextSource) -> Text {
        Text::new(words).text_style(self.style(theme))
    }

    #[must_use]
    pub fn inherit(self, theme: &ArtisanTheme) -> Style {
        Style::new()
            .text_style(self.style(theme))
            .hsl_text_color(theme.colors.text.to_reference_text_color())
    }
}
