mod glass;
mod highlight;
pub mod live;

use crate::ui::theme::{ArtisanTheme, Oklch, Opacity};
use aqua_core::{BackgroundPaint, BackgroundStop, GradientColorSpace};
use aqua_ui::style::{HslaShadowLayer, Style};
pub use highlight::Highlight;

const RING_WIDTH: f32 = 0.5;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Hover {
    Neutral,
    Destructive,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Material {
    top: Oklch,
    bottom: Oklch,
    ring: Oklch,
}

impl Material {
    #[must_use]
    fn fill(self) -> BackgroundPaint {
        BackgroundPaint::LinearGradient {
            angle: 180.0,
            color_space: GradientColorSpace::Oklab,
            stops: [
                BackgroundStop {
                    percentage: 0.0,
                    color: self.top.to_reference_paint(),
                },
                BackgroundStop {
                    percentage: 1.0,
                    color: self.bottom.to_reference_paint(),
                },
            ],
        }
    }

    #[must_use]
    fn ring(self) -> HslaShadowLayer {
        HslaShadowLayer {
            dx: 0.0,
            dy: 0.0,
            blur: 0.0,
            spread: RING_WIDTH,
            inset: true,
            color: self.ring.to_reference_paint(),
        }
    }

    #[must_use]
    fn style(self) -> Style {
        Style::new()
            .background_paint(self.fill())
            .hsla_shadows(vec![self.ring()])
    }
}

#[must_use]
pub(crate) fn neutral_stops(theme: &ArtisanTheme, ink: Oklch) -> (Oklch, Oklch) {
    if theme.colors.mode.is_dark() {
        (ink.with_alpha(0.09), ink.with_alpha(0.03))
    } else {
        (ink.with_alpha(0.02), ink.with_alpha(0.06))
    }
}

impl Hover {
    #[must_use]
    fn material(self, theme: &ArtisanTheme) -> Material {
        let dark = theme.colors.mode.is_dark();
        match self {
            Self::Neutral => {
                let ink = theme.colors.text;
                let (top, bottom) = neutral_stops(theme, ink);
                Material {
                    top,
                    bottom,
                    ring: ink.with_alpha(if dark { 0.07 } else { 0.05 }),
                }
            }
            Self::Destructive => {
                let ink = theme.colors.destructive_hover;
                let strong = ink.at(Opacity::DestructiveHoverStrong);
                let soft = ink.at(Opacity::DestructiveHoverSoft);
                let (top, bottom) = if dark { (strong, soft) } else { (soft, strong) };
                Material {
                    top,
                    bottom,
                    ring: strong,
                }
            }
        }
    }

    #[must_use]
    pub fn style(self, theme: &ArtisanTheme) -> Style {
        self.material(theme).style()
    }
}
