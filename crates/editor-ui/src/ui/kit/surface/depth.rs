use crate::ui::theme::{ArtisanTheme, Contrast, Oklch};
use aqua_core::{BackgroundPaint, BackgroundStop, GradientColorSpace};
use aqua_ui::style::Style;

#[derive(Clone, Copy, Debug)]
pub enum Depth {
    Frame,
    Raised,
    Recessed,
}

impl Depth {
    #[must_use]
    pub fn paint(self, theme: &ArtisanTheme, base: Oklch) -> BackgroundPaint {
        self.gradient(theme, base)
            .unwrap_or_else(|| BackgroundPaint::Solid(base.to_reference_paint()))
    }

    #[must_use]
    pub fn style(self, theme: &ArtisanTheme, base: Oklch) -> Style {
        match self.gradient(theme, base) {
            Some(paint) => Style::new().background_paint(paint),
            None => Style::new().background(base.to_paint()),
        }
    }

    fn gradient(self, theme: &ArtisanTheme, base: Oklch) -> Option<BackgroundPaint> {
        let colors = &theme.colors;
        if colors.contrast == Contrast::High {
            return None;
        }
        let strength = match self {
            Self::Frame => 0.55,
            Self::Raised | Self::Recessed => 1.0,
        };
        let amount = if colors.mode.is_dark() { 0.04 } else { 0.03 };
        let edge = base.animate_to(colors.text, strength * amount);
        Some(BackgroundPaint::LinearGradient {
            angle: 180.0,
            color_space: GradientColorSpace::Oklab,
            stops: [
                BackgroundStop {
                    percentage: 0.0,
                    color: edge.to_reference_paint(),
                },
                BackgroundStop {
                    percentage: 0.38 * strength,
                    color: base.to_reference_paint(),
                },
            ],
        })
    }
}
