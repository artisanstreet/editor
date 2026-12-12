use crate::ui::carved::face::Outline;
use crate::ui::chrome::card;
use crate::ui::theme::{ArtisanTheme, Oklch};
use aqua_core::{BackgroundPaint, DisplayItem, Rect};

fn hue(index: usize) -> f32 {
    const HUES: [f32; 8] = [260.44, 348.0, 301.0, 57.0, 179.0, 20.0, 211.0, 99.0];
    HUES[index % HUES.len()]
}

pub(crate) fn series(theme: &ArtisanTheme, index: usize) -> Oklch {
    let lightness = if theme.colors.mode.is_dark() {
        0.729
    } else {
        0.491
    };
    Oklch::new(lightness, 0.15, hue(index))
}

pub(crate) fn bar(theme: &ArtisanTheme, index: usize) -> BackgroundPaint {
    let angle = hue(index);
    let (top, bottom) = if theme.colors.mode.is_dark() {
        (0.36, 0.734)
    } else {
        (0.59, 0.862)
    };
    card::vertical(
        Oklch::new(top, 0.136, angle + 6.0),
        Oklch::new(bottom, 0.109, angle - 9.0),
    )
}

pub(crate) fn tile(
    theme: &ArtisanTheme,
    bounds: Rect,
    radius: f32,
    series: Oklch,
    shade: f32,
    items: &mut Vec<DisplayItem>,
) {
    let offset = series.to_paint().h - card::POLAR_BLUE.to_paint().h;
    let dark = theme.colors.mode.is_dark();
    items.push(card::tinted_polar_face(bounds, radius, |stop| {
        let polar = stop.to_paint();
        let hue = polar.h + offset;
        let color = Oklch::new(polar.l, polar.c * 1.18, hue);
        if dark {
            color.animate_to(Oklch::new(0.17, 0.05, hue), shade)
        } else {
            color.animate_to(Oklch::new(0.995, 0.005, hue), 0.46 + shade)
        }
    }));
    items.extend(Outline::of(theme).item(bounds, radius));
}
