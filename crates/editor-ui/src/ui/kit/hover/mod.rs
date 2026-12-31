mod glass;
mod highlight;
pub mod live;

use crate::ui::theme::{ArtisanTheme, Oklch};
use aqua_core::{BackgroundPaint, BackgroundStop, GradientColorSpace};
use aqua_ui::style::{HslaShadowLayer, Style};
pub use highlight::Highlight;

const RING_WIDTH: f32 = 0.5;

#[must_use]
pub(crate) fn neutral_stops(theme: &ArtisanTheme, ink: Oklch) -> (Oklch, Oklch) {
    if theme.colors.mode.is_dark() {
        (ink.with_alpha(0.09), ink.with_alpha(0.03))
    } else {
        (ink.with_alpha(0.02), ink.with_alpha(0.06))
    }
}

#[must_use]
pub fn style(theme: &ArtisanTheme) -> Style {
    let ink = theme.colors.text;
    let (top, bottom) = neutral_stops(theme, ink);
    let ring = ink.with_alpha(if theme.colors.mode.is_dark() {
        0.07
    } else {
        0.05
    });
    Style::new()
        .background_paint(BackgroundPaint::LinearGradient {
            angle: 180.0,
            color_space: GradientColorSpace::Oklab,
            stops: [
                BackgroundStop {
                    percentage: 0.0,
                    color: top.to_reference_paint(),
                },
                BackgroundStop {
                    percentage: 1.0,
                    color: bottom.to_reference_paint(),
                },
            ],
        })
        .hsla_shadows(vec![HslaShadowLayer {
            dx: 0.0,
            dy: 0.0,
            blur: 0.0,
            spread: RING_WIDTH,
            inset: true,
            color: ring.to_reference_paint(),
        }])
}
