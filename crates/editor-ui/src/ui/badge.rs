use crate::ui::kit::Face;
use std::sync::Arc;

use super::theme::{ArtisanTheme, Oklch, ThemeMode};
use aqua_core::{
    BackgroundPaint, BackgroundStop, DisplayItem, GradientColorSpace, Insets, Point, Rect,
    Transform2D,
    vector::{FillRule, PathCommand, PathPaint, VectorPath},
};
use aqua_text::FontWeight;
use aqua_ui::{
    AlignItems, JustifyContent,
    element::{Canvas, Container, Element, Text},
    style::{HslaShadowLayer, Length, Style},
};

#[derive(Clone, Copy)]
struct Key(f32);

impl Key {
    fn of(theme: &ArtisanTheme) -> Self {
        Self(theme.typography.size(22.0))
    }
    const fn back(self) -> f32 {
        0.07 * self.0
    }
    const fn left(self) -> f32 {
        0.16 * self.0
    }
    const fn right(self) -> f32 {
        0.05 * self.0
    }
    const fn front(self) -> f32 {
        0.24 * self.0
    }
    const fn body_radius(self) -> f32 {
        0.15 * self.0
    }
    const fn face_radius(self) -> f32 {
        0.09 * self.0
    }
    const fn face_height(self) -> f32 {
        self.0 - self.back() - self.front()
    }
    const fn legend(self) -> f32 {
        0.45 * self.0
    }
    const fn min_width(self) -> f32 {
        0.92 * self.0
    }
}

const CAST: f32 = 0.3;
const INNER_DARK: f32 = 0.18;
const INNER_LIGHT: f32 = 0.02;
const RIM: f32 = 0.03;

#[derive(Clone, Copy)]
struct Base {
    brightness: f32,
    contrast: f32,
}

impl Base {
    fn under(theme: &ArtisanTheme) -> Self {
        let field = crate::ui::chrome::card::Surfaces::of(theme).inner;
        Self {
            brightness: theme.colors.background.animate_to(field, 0.5).to_srgb().g * 100.0,
            contrast: match theme.colors.mode {
                ThemeMode::Light => 0.32,
                ThemeMode::Dark => 0.18,
            },
        }
    }

    fn shade(self, offset: f32) -> Oklch {
        gray(offset.mul_add(self.contrast, self.brightness))
    }
}

fn gray(percent: f32) -> Oklch {
    let value = (percent / 100.0).clamp(0.0, 1.0);
    let linear = if value <= 0.04045 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    };
    Oklch::new(linear.cbrt(), 0.0, 0.0)
}

fn shadow(dx: f32, dy: f32, blur: f32, spread: f32, inset: bool, color: Oklch) -> HslaShadowLayer {
    HslaShadowLayer {
        dx,
        dy,
        blur,
        spread,
        inset,
        color: color.to_reference_paint(),
    }
}

fn gradient(angle: f32, from: Oklch, to: Oklch) -> BackgroundPaint {
    BackgroundPaint::LinearGradient {
        angle,
        color_space: GradientColorSpace::Oklab,
        stops: [
            BackgroundStop {
                percentage: 0.0,
                color: from.to_reference_paint(),
            },
            BackgroundStop {
                percentage: 1.0,
                color: to.to_reference_paint(),
            },
        ],
    }
}

fn to(x: f32, y: f32) -> PathCommand {
    PathCommand::Line(Point::new(x, y))
}

fn corner(key: Key, x: f32, y: f32, sweep: bool) -> PathCommand {
    PathCommand::Arc {
        radii: Point::new(key.body_radius(), key.body_radius()),
        rotation_radians: 0.0,
        large: false,
        sweep,
        to: Point::new(x, y),
    }
}

fn facet(bounds: Rect, commands: Vec<PathCommand>, background: BackgroundPaint) -> DisplayItem {
    DisplayItem::VectorPath {
        transformed_window_logical_bounds: bounds,
        path: Arc::new(VectorPath {
            commands_local: commands,
            origin_window_logical: bounds.origin(),
            element_transform: Transform2D::IDENTITY,
            style: PathPaint::Fill {
                rule: FillRule::NonZero,
            },
            background,
        }),
    }
}

fn skirts(key: Key, base: Base) -> Element {
    Canvas::new()
        .style(Style::new().absolute_at(Some(0.0), Some(0.0), Some(0.0), Some(0.0)))
        .on_paint(move |bounds| {
            let (w, h) = (bounds.w, bounds.h);
            let (face_left, face_right) = (key.left(), w - key.right());
            let (face_top, face_bottom) = (key.back(), h - key.front());
            let r = key.body_radius();
            vec![
                facet(
                    bounds,
                    vec![
                        PathCommand::Move(Point::new(face_right, face_top)),
                        to(w - r, 0.0),
                        corner(key, w, r, true),
                        to(w, h - r),
                        to(face_right, face_bottom),
                        PathCommand::Close,
                    ],
                    BackgroundPaint::Solid(base.shade(-24.0).to_reference_paint()),
                ),
                facet(
                    bounds,
                    vec![
                        PathCommand::Move(Point::new(face_left, face_bottom)),
                        to(0.0, h - r),
                        corner(key, r, h, false),
                        to(w - r, h),
                        corner(key, w, h - r, false),
                        to(face_right, face_bottom),
                        PathCommand::Close,
                    ],
                    gradient(90.0, base.shade(-18.0), base.shade(-37.0)),
                ),
            ]
        })
        .build()
        .exclude_from_hit_testing()
}

#[must_use]
pub fn shortcut(theme: &ArtisanTheme, label: impl Into<String>) -> Element {
    key_with(theme, word(theme, label.into(), theme.colors.text_muted))
}

#[must_use]
pub(crate) fn keycap(
    theme: &ArtisanTheme,
    icon: editor_assets::AssetId,
    label: impl Into<String>,
) -> Element {
    let key = Key::of(theme);
    let ink = match theme.colors.mode {
        ThemeMode::Light => theme.colors.text_muted.animate_to(theme.colors.text, 0.18),
        ThemeMode::Dark => theme.colors.text_muted,
    };
    let legend = Container::row()
        .style(
            Style::new()
                .align(AlignItems::CENTER)
                .gap((0.18 * key.0).round()),
        )
        .child(crate::ui::asset::source_asset_glyph(
            icon,
            key.legend().round(),
            ink.to_reference_paint(),
        ))
        .child(word(theme, label.into(), ink))
        .build();
    key_with(theme, legend)
}

fn word(theme: &ArtisanTheme, label: String, ink: Oklch) -> Element {
    let key = Key::of(theme);
    Text::new(label)
        .text_style(Face::Sans.style(
            theme,
            key.legend().round(),
            key.face_height(),
            FontWeight::MEDIUM,
        ))
        .hsl_color(ink.to_reference_text_color())
        .wrap(false)
        .build()
}

fn key_with(theme: &ArtisanTheme, legend: Element) -> Element {
    let black = Oklch::new(0.0, 0.0, 0.0);
    let white = Oklch::new(1.0, 0.0, 0.0);
    let key = Key::of(theme);
    let base = Base::under(theme);
    let face = Container::new()
        .height(key.face_height())
        .style(
            Style::new()
                .min_width(Length::Px(key.min_width() - key.left() - key.right()))
                .radius(Length::Px(key.face_radius()))
                .align(AlignItems::CENTER)
                .justify(JustifyContent::CENTER)
                .padding_insets(Insets::hv(key.face_height() * 0.25, 0.0))
                .background_paint(gradient(135.0, base.shade(-3.0), base.shade(1.0)))
                .hsla_shadows(vec![
                    shadow(
                        0.0,
                        0.005 * key.0,
                        0.028 * key.0,
                        0.012 * key.0,
                        false,
                        white.with_alpha(RIM),
                    ),
                    shadow(
                        0.03 * key.0,
                        0.04 * key.0,
                        0.13 * key.0,
                        0.0,
                        true,
                        black.with_alpha(INNER_DARK),
                    ),
                    shadow(
                        -0.021 * key.0,
                        -0.028 * key.0,
                        0.13 * key.0,
                        0.0,
                        true,
                        white.with_alpha(INNER_LIGHT),
                    ),
                ]),
        )
        .child(legend)
        .build();
    let body = Container::new()
        .height(key.0)
        .radius(key.body_radius())
        .fill(base.shade(0.0).to_paint())
        .clip(true)
        .style(Style::new().padding_insets(Insets {
            left: key.left(),
            right: key.right(),
            top: key.back(),
            bottom: key.front(),
        }))
        .child(skirts(key, base))
        .child(face)
        .build();
    Container::new()
        .height(key.0)
        .style(
            Style::new()
                .flex_shrink(0.0)
                .radius(Length::Px(key.body_radius()))
                .hsla_shadows(vec![
                    shadow(
                        0.0,
                        0.08 * key.0,
                        0.18 * key.0,
                        -0.04 * key.0,
                        false,
                        black.with_alpha(CAST * 0.35 * 0.51),
                    ),
                    shadow(
                        0.06 * key.0,
                        0.28 * key.0,
                        0.52 * key.0,
                        -0.01 * key.0,
                        false,
                        black.with_alpha(CAST * 0.6 * 0.35),
                    ),
                ]),
        )
        .child(body)
        .build()
}
