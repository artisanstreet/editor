use crate::ui::theme::{ArtisanTheme, Oklch};
use aqua_core::geometry::CornerRadii;
use aqua_core::{BackgroundPaint, BackgroundStop, DisplayItem, GradientColorSpace, Rect};
use aqua_ui::element::{Canvas, Element};
use aqua_ui::style::Style;

pub(crate) const BLUR: f32 = 20.0;
const WHITE: Oklch = Oklch::new(1.0, 0.0, 0.0);
const BLACK: Oklch = Oklch::new(0.0, 0.0, 0.0);

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Shade {
    Clear,
    Dark,
}

struct Glass {
    base: Oklch,
    near: Oklch,
    far: Oklch,
    sheen: f32,
}

impl Glass {
    fn of(theme: &ArtisanTheme, shade: Shade) -> Self {
        let ink = theme.colors.text;
        match (shade, theme.colors.mode.is_dark()) {
            (Shade::Clear, true) => Self {
                base: ink.with_alpha(0.05),
                near: Oklch::new(0.2801, 0.0, 0.0).with_alpha(0.22),
                far: Oklch::new(0.2484, 0.0, 0.0).with_alpha(0.16),
                sheen: 0.08,
            },
            (Shade::Clear, false) => Self {
                base: ink.with_alpha(0.05),
                near: Oklch::new(0.872, 0.01, 258.338).with_alpha(0.22),
                far: Oklch::new(0.928, 0.006, 264.531).with_alpha(0.16),
                sheen: 0.08,
            },
            (Shade::Dark, true) => Self {
                base: BLACK.with_alpha(0.32),
                near: Oklch::new(0.2101, 0.0, 0.0).with_alpha(0.52),
                far: Oklch::new(0.1784, 0.0, 0.0).with_alpha(0.46),
                sheen: 0.05,
            },
            (Shade::Dark, false) => Self {
                base: ink.with_alpha(0.08),
                near: Oklch::new(0.872, 0.01, 258.338).with_alpha(0.42),
                far: Oklch::new(0.928, 0.006, 264.531).with_alpha(0.34),
                sheen: 0.06,
            },
        }
    }
}

fn stop(percentage: f32, color: Oklch) -> BackgroundStop {
    BackgroundStop {
        percentage,
        color: color.to_reference_paint(),
    }
}

fn gradient(angle: f32, from: Oklch, to: Oklch, end: f32) -> BackgroundPaint {
    BackgroundPaint::LinearGradient {
        angle,
        color_space: GradientColorSpace::Oklab,
        stops: [stop(0.0, from), stop(end, to)],
    }
}

#[must_use]
pub(crate) fn fills(theme: &ArtisanTheme, shade: Shade) -> [BackgroundPaint; 3] {
    let glass = Glass::of(theme, shade);
    [
        BackgroundPaint::Solid(glass.base.to_reference_paint()),
        gradient(145.0, glass.near, glass.far, 1.0),
        gradient(
            180.0,
            WHITE.with_alpha(glass.sheen),
            WHITE.with_alpha(0.0),
            0.44,
        ),
    ]
}

#[must_use]
pub(crate) fn paint(theme: &ArtisanTheme, shade: Shade, radius: f32) -> Element {
    let outline = crate::ui::carved::face::Outline::of(theme);
    paint_shaped(theme, shade, CornerRadii::uniform(radius), move |bounds| {
        outline.item(bounds, radius)
    })
}

fn paint_shaped<I: IntoIterator<Item = DisplayItem>>(
    theme: &ArtisanTheme,
    shade: Shade,
    corners: CornerRadii,
    outline: impl Fn(Rect) -> I + 'static,
) -> Element {
    let fills = fills(theme, shade);
    Canvas::new()
        .style(Style::new().absolute_at(Some(0.0), Some(0.0), Some(0.0), Some(0.0)))
        .scroll_stable()
        .on_paint(move |bounds| {
            std::iter::once(DisplayItem::BackdropBlurRounded {
                bounds,
                radius: BLUR,
                corners,
            })
            .chain(fills.iter().map(|background| DisplayItem::BackgroundPaint {
                bounds,
                corners,
                background: *background,
            }))
            .chain(outline(bounds))
            .collect()
        })
        .build()
        .exclude_from_hit_testing()
}
