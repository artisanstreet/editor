use crate::ui::{
    carved::Carve,
    kit::{Radius, concentric},
    theme::{ArtisanTheme, Oklch},
};
use aqua::{pct, px};
use aqua_core::{DisplayItem, NumericRangeSemantics, Role};
use aqua_ui::element::{Container, Element};
use aqua_ui::style::Style;

pub const HEIGHT: f32 = 16.0;
pub(crate) const INSET: f32 = 2.5;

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
fn fill(theme: &ArtisanTheme, tone: Tone, percent: f32, radius: f32) -> Element {
    let color = match tone {
        Tone::Normal => theme.colors.action_top,
        Tone::Warning => theme.colors.banner_warning.text,
        Tone::Danger => theme.colors.banner_error.text,
    };
    let (offsets, colors) = shades(theme, color);
    meter_fill(percent, radius, offsets, colors)
}

#[must_use]
pub fn shades(theme: &ArtisanTheme, color: Oklch) -> ([u8; 4], [String; 4]) {
    let stops = [
        color.animate_to(theme.colors.white, 0.44),
        color.animate_to(theme.colors.white, 0.16),
        color,
        color.animate_to(theme.colors.black, 0.34),
    ]
    .map(crate::ui::chrome::card::hex);
    ([0, 30, 66, 100], stops)
}

#[must_use]
pub fn bar(theme: &ArtisanTheme, percent: f64, height: f32) -> Element {
    let carve = Carve::of(theme);
    meter(&carve, carve.well, percent, height, |used, radius| {
        fill(theme, Tone::of(percent), used, radius)
    })
}

#[must_use]
pub fn tinted(theme: &ArtisanTheme, color: Oklch, percent: f64) -> Element {
    let (offsets, colors) = shades(theme, color);
    meter(
        &Carve::of(theme),
        theme.colors.frame,
        percent,
        HEIGHT,
        |used, radius| meter_fill(used, radius, offsets, colors),
    )
}

#[must_use]
pub fn quota(theme: &ArtisanTheme, engine: artisan_api::EngineId, percent: f64) -> Element {
    let (offsets, colors) = quota_colors(engine, theme.colors.mode.is_dark());
    meter(
        &Carve::of(theme),
        theme.colors.frame,
        percent,
        HEIGHT,
        |used, radius| meter_fill(used, radius, offsets, colors),
    )
}

pub(crate) fn track_style(carve: &Carve, track: Oklch, thickness: f32) -> Style {
    Style::new()
        .radius(px(Radius::Field.px().min(thickness * 0.5)))
        .background(track.to_paint())
        .shadows(carve.inset())
        .padding(px(INSET))
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "quota percentages are bounded before layout"
)]
fn meter(
    carve: &Carve,
    track: Oklch,
    used: f64,
    height: f32,
    fill: impl FnOnce(f32, f32) -> Element,
) -> Element {
    let used = used.clamp(0.0, 100.0);
    let radius = Radius::Field.px().min(height * 0.5);
    let fill_radius = concentric(radius, INSET);
    let style = track_style(carve, track, height)
        .height(px(height))
        .flex_grow(1.0)
        .min_width(px(0.0));
    Container::new()
        .styles([style])
        .children((used > 0.0).then(|| fill(used as f32, fill_radius)))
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

#[must_use]
pub fn quota_colors(engine: artisan_api::EngineId, dark: bool) -> ([u8; 4], [String; 4]) {
    use crate::ui::chrome::card::hex;
    use artisan_api::EngineId::{Antigravity, Claude, Codex, OpenCode};

    match (engine, dark) {
        (Claude, _) => (
            [0, 30, 66, 100],
            [
                (0.86, 0.11, 44.0),
                (0.72, 0.14, 39.0),
                (0.58, 0.13, 36.0),
                (0.45, 0.11, 34.0),
            ]
            .map(|(l, c, h)| hex(Oklch::new(l, c, h))),
        ),
        (Codex, true) => (
            [0, 36, 72, 100],
            ["#ffffff", "#eaeaea", "#cccccc", "#a8a8a8"].map(str::to_owned),
        ),
        (Codex, false) => (
            [0, 36, 72, 100],
            ["#4a4a4a", "#262626", "#141414", "#000000"].map(str::to_owned),
        ),
        (Antigravity, _) => (
            [0, 30, 66, 100],
            ["#b8d4ff", "#6ba3ff", "#4285f4", "#2660c4"].map(str::to_owned),
        ),
        (OpenCode, true) => (
            [0, 34, 70, 100],
            ["#b5b2b2", "#8e8b8b", "#6a6767", "#4d4a4a"].map(str::to_owned),
        ),
        (OpenCode, false) => (
            [0, 34, 70, 100],
            ["#9a9898", "#757272", "#575454", "#3e3b3b"].map(str::to_owned),
        ),
    }
}

fn meter_fill(used: f32, radius: f32, offsets: [u8; 4], colors: [String; 4]) -> Element {
    let stops = gradient_stops(offsets, colors);
    rimmed_fill(
        used,
        radius,
        format!(
            r#"<radialGradient id="fill" cx=".5" cy="1.15" r="1.5" gradientTransform="translate(0 1.15) scale(1 .86666667) translate(0 -1.15)">{stops}</radialGradient>"#
        ),
    )
}

#[must_use]
pub fn gradient_stops(offsets: [u8; 4], colors: [String; 4]) -> String {
    use std::fmt::Write;

    let mut stops = String::new();
    for (offset, color) in offsets.into_iter().zip(colors) {
        write!(stops, r#"<stop offset="{offset}%" stop-color="{color}"/>"#)
            .expect("invariant: writing gradient stops to a String cannot fail");
    }
    stops
}

#[must_use]
pub(crate) fn horizontal_fill(colors: [Oklch; 2], used: f32, radius: f32) -> Element {
    let [left, right] = colors.map(crate::ui::chrome::card::hex);
    rimmed_fill(
        used,
        radius,
        format!(
            r#"<linearGradient id="fill"><stop offset="0%" stop-color="{left}"/><stop offset="100%" stop-color="{right}"/></linearGradient>"#
        ),
    )
}

#[must_use]
pub fn glass_rim(radius: f32) -> Element {
    rimmed_fill(
        100.0,
        radius,
        r##"<radialGradient id="fill" cx=".5" cy="1.15" r="1.5" gradientTransform="translate(0 1.15) scale(1 .86666667) translate(0 -1.15)"><stop offset="0%" stop-color="#fff" stop-opacity=".38"/><stop offset="30%" stop-color="#fff" stop-opacity=".12"/><stop offset="66%" stop-color="#000" stop-opacity="0"/><stop offset="100%" stop-color="#000" stop-opacity=".32"/></radialGradient>"##.to_owned(),
    )
}

fn rimmed_fill(used: f32, radius: f32, gradient: String) -> Element {
    aqua::ui::Canvas::new()
        .styles([Style::new().width(pct(used)).height(pct(100.0))])
        .on_paint(move |bounds| {
            if bounds.w <= 0.0 || bounds.h <= 0.0 {
                return Vec::new();
            }
            let (w, h) = (bounds.w, bounds.h);
            let y = h - 0.5;
            let source = format!(
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {w} {h}"><defs>{gradient}<clipPath id="clip"><rect width="{w}" height="{h}" rx="{radius}"/></clipPath></defs><g clip-path="url(#clip)"><rect width="{w}" height="{h}" fill="url(#fill)"/><path d="M0 .5H{w}" stroke="#fff" stroke-opacity=".34"/><path d="M0 {y}H{w}" stroke="#000" stroke-opacity=".25"/></g></svg>"##
            );
            vec![DisplayItem::SvgMask { bounds, source: source.into(), tint: None, opacity: 1.0 }]
        })
        .build()
        .exclude_from_hit_testing()
}

#[cfg(test)]
#[path = "../../tests/ui/progress.rs"]
mod tests;
