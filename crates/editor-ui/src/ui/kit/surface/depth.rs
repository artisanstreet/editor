use crate::ui::theme::{ArtisanTheme, Contrast, Oklch};
use aqua_core::{BackgroundPaint, BackgroundStop, GradientColorSpace};
use aqua_ui::style::Style;
use editor_core::SurfaceShading;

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
        let dark = colors.mode.is_dark();
        let strength = match self {
            Self::Frame => 0.55,
            Self::Raised | Self::Recessed => 1.0,
        };
        let mix = |color, amount| base.animate_to(color, strength * amount);
        let edge = || mix(colors.text, if dark { 0.04 } else { 0.03 });
        Some(match (colors.contrast, theme.surface_shading) {
            (Contrast::High, _) | (_, SurfaceShading::Original) => return None,
            (_, SurfaceShading::Edge) => gradient(180.0, edge(), base, 0.38 * strength),
            (_, SurfaceShading::Wash) => {
                let (top, bottom) = if dark { (edge(), base) } else { (base, edge()) };
                gradient(155.0, top, bottom, 1.0)
            }
            (_, SurfaceShading::Relief) => {
                let light = mix(colors.white, if dark { 0.045 } else { 0.5 });
                let shade = mix(colors.black, if dark { 0.09 } else { 0.035 });
                match self {
                    Self::Raised => gradient(180.0, light, shade, 1.0),
                    Self::Frame | Self::Recessed => gradient(180.0, shade, light, 1.0),
                }
            }
        })
    }
}

fn gradient(angle: f32, top: Oklch, bottom: Oklch, end: f32) -> BackgroundPaint {
    BackgroundPaint::LinearGradient {
        angle,
        color_space: GradientColorSpace::Oklab,
        stops: [
            BackgroundStop {
                percentage: 0.0,
                color: top.to_reference_paint(),
            },
            BackgroundStop {
                percentage: end,
                color: bottom.to_reference_paint(),
            },
        ],
    }
}
