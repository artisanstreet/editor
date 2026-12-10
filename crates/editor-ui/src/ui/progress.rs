use crate::ui::{
    chrome::card::Surfaces,
    kit::{Radius, concentric},
    theme::{ArtisanTheme, Oklch},
};
use aqua::{pct, px};
use aqua_core::{BackgroundPaint, DisplayItem, NumericRangeSemantics, Role};
use aqua_ui::element::{Container, Element};
use aqua_ui::style::Style;

pub const HEIGHT: f32 = 16.0;
const INSET: f32 = 2.5;

#[derive(Clone, Copy)]
struct Track {
    fill: Oklch,
    radius: f32,
}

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
pub fn bar(theme: &ArtisanTheme, percent: f64, height: f32) -> Element {
    let color = match Tone::of(percent) {
        Tone::Normal => theme.colors.action_top,
        Tone::Warning => theme.colors.banner_warning.text,
        Tone::Danger => theme.colors.banner_error.text,
    };
    let stops = [
        color.animate_to(theme.colors.white, 0.44),
        color.animate_to(theme.colors.white, 0.16),
        color,
        color.animate_to(theme.colors.black, 0.34),
    ]
    .map(crate::ui::chrome::card::hex);
    meter(
        theme,
        percent,
        height,
        Track {
            fill: Surfaces::of(theme).bg,
            radius: Radius::Field.px(),
        },
        [0, 30, 66, 100],
        stops,
    )
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "meter percentages are bounded before layout"
)]
fn meter(
    theme: &ArtisanTheme,
    used: f64,
    height: f32,
    track: Track,
    offsets: [u8; 4],
    colors: [String; 4],
) -> Element {
    let used = used.clamp(0.0, 100.0);
    let fill_radius = concentric(track.radius, INSET).max(1.0);
    let style = Style::new()
        .height(px(height))
        .flex_grow(1.0)
        .min_width(px(0.0))
        .radius(px(track.radius))
        .padding(px(INSET))
        .background_paint(BackgroundPaint::Solid(track.fill.to_reference_paint()));
    Container::new()
        .styles([style])
        .children((used > 0.0).then(|| meter_fill(used as f32, fill_radius, offsets, colors)))
        .child(super::carved::face::Outline::of(theme).layer(track.radius))
        .build()
        .role(Role::ProgressIndicator)
        .aria_value(format!("{used:.0}%"))
        .aria_range(NumericRangeSemantics {
            min: 0.0,
            max: 100.0,
            value: used,
            step: 1.0,
        })
}

fn meter_fill(used: f32, radius: f32, offsets: [u8; 4], colors: [String; 4]) -> Element {
    use std::fmt::Write;

    let mut stops = String::new();
    for (offset, color) in offsets.into_iter().zip(colors) {
        write!(stops, r#"<stop offset="{offset}%" stop-color="{color}"/>"#)
            .expect("invariant: writing gradient stops to a String cannot fail");
    }
    aqua::ui::Canvas::new()
        .styles([Style::new().width(pct(used)).height(pct(100.0))])
        .on_paint(move |bounds| {
            if bounds.w <= 0.0 || bounds.h <= 0.0 {
                return Vec::new();
            }
            let (w, h) = (bounds.w, bounds.h);
            let y = h - 0.5;
            let source = format!(
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {w} {h}"><defs><radialGradient id="fill" cx=".5" cy="1.15" r="1.5" gradientTransform="translate(0 1.15) scale(1 .86666667) translate(0 -1.15)">{stops}</radialGradient><clipPath id="clip"><rect width="{w}" height="{h}" rx="{radius}"/></clipPath></defs><g clip-path="url(#clip)"><rect width="{w}" height="{h}" fill="url(#fill)"/><path d="M0 .5H{w}" stroke="#fff" stroke-opacity=".34"/><path d="M0 {y}H{w}" stroke="#000" stroke-opacity=".25"/></g></svg>"##
            );
            vec![DisplayItem::SvgMask { bounds, source: source.into(), tint: None, opacity: 1.0 }]
        })
        .build()
        .exclude_from_hit_testing()
}

#[cfg(test)]
#[path = "../../tests/ui/progress.rs"]
mod tests;
