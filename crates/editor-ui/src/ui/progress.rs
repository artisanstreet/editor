use crate::ui::theme::{ArtisanTheme, Opacity, RadiusStep, RadiusTokens};
use aqua_core::{BackgroundPaint, BackgroundStop, GradientColorSpace, NumericRangeSemantics, Role};
use aqua_ui::element::{Container, Element};
use aqua_ui::style::{HslaShadowLayer, Length, Style};

pub const HEIGHT: f32 = 6.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Normal,
    Warning,
    Danger,
}

impl Tone {
    #[must_use]
    fn of(percent: f64) -> Self {
        if percent > 80.0 {
            Self::Danger
        } else if percent > 50.0 {
            Self::Warning
        } else {
            Self::Normal
        }
    }
}

#[must_use]
#[expect(
    clippy::cast_possible_truncation,
    reason = "a percentage is in 0..=100"
)]
pub fn bar(theme: &ArtisanTheme, percent: f64, height: f32) -> Element {
    let percent = percent.clamp(0.0, 100.0);
    let fill = match Tone::of(percent) {
        Tone::Normal => BackgroundPaint::LinearGradient {
            angle: 90.0,
            color_space: GradientColorSpace::Srgb,
            stops: [
                BackgroundStop {
                    percentage: 0.0,
                    color: theme.colors.action_bottom.to_reference_paint(),
                },
                BackgroundStop {
                    percentage: 1.0,
                    color: theme.colors.action_top.to_reference_paint(),
                },
            ],
        },
        Tone::Warning => {
            BackgroundPaint::Solid(theme.colors.banner_warning.text.to_reference_paint())
        }
        Tone::Danger => BackgroundPaint::Solid(theme.colors.banner_error.text.to_reference_paint()),
    };
    let radius = RadiusTokens::value(RadiusStep::Xs);
    let hairline = |color: crate::ui::theme::Oklch| HslaShadowLayer {
        dx: 0.0,
        dy: 0.0,
        blur: 0.0,
        spread: 1.0,
        inset: true,
        color: color.to_reference_paint(),
    };
    Container::new()
        .width(Length::Pct(100.0))
        .height(height)
        .radius(radius)
        .clip(true)
        .style(
            Style::new()
                .background_paint(BackgroundPaint::Solid(
                    theme
                        .colors
                        .text
                        .at(Opacity::MeterTrack)
                        .to_reference_paint(),
                ))
                .hsla_shadows(vec![hairline(theme.colors.text.at(Opacity::GlassBorder))]),
        )
        .child(
            Container::new()
                .width(Length::Pct(percent as f32))
                .height(Length::Pct(100.0))
                .radius(radius)
                .style(
                    Style::new()
                        .background_paint(fill)
                        .hsla_shadows(vec![hairline(theme.colors.text.at(Opacity::GlassBorder))]),
                )
                .build(),
        )
        .build()
        .role(Role::ProgressIndicator)
        .aria_value(format!("{percent:.0}%"))
        .aria_range(NumericRangeSemantics {
            min: 0.0,
            max: 100.0,
            value: percent,
            step: 1.0,
        })
}

#[cfg(test)]
#[path = "../../tests/ui/progress.rs"]
mod tests;
