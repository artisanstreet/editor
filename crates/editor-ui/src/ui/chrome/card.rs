use crate::ui::theme::{ArtisanTheme, Cast, Oklch};
use aqua::ShadowLayer;
use aqua::{Style, px};
use aqua_core::{BackgroundPaint, BackgroundStop, DisplayItem, GradientColorSpace, Rect};
use aqua_ui::element::Element;
use std::sync::Arc;

#[derive(Clone, Copy, Debug)]
pub enum Glow {
    Top,
    Left,
}
impl Glow {
    #[must_use]
    pub(crate) fn build(self, color: Oklch) -> Element {
        use aqua_ui::{element::Canvas, style::Style};
        let color = hex(color);
        Canvas::new()
        .style(Style::new().absolute_at(Some(0.0), Some(0.0), Some(0.0), Some(0.0)))
        .scroll_stable()
        .on_paint(move |bounds| {
            let (w, h) = (bounds.w, bounds.h);
            if w <= 2.0 || h <= 2.0 {
                return Vec::new();
            }
            let (length, transform) = match self {
                Self::Top => (w, ""),
                Self::Left => (h, "matrix(0 1 1 0 0 0) "),
            };
            let source = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {w} {h}">
<defs>
<radialGradient id="highlight" gradientUnits="userSpaceOnUse" cx="0" cy="0" r="1" gradientTransform="{transform}translate({middle} 0) scale({focus} 2.4)">
<stop stop-color="{color}" stop-opacity=".68"/><stop offset=".45" stop-color="{color}" stop-opacity=".24"/><stop offset="1" stop-color="{color}" stop-opacity="0"/>
</radialGradient>
<radialGradient id="halo" gradientUnits="userSpaceOnUse" cx="0" cy="0" r="1" gradientTransform="{transform}translate({middle} 0) scale({spread} 30)">
<stop stop-color="{color}" stop-opacity=".26"/><stop offset=".28" stop-color="{color}" stop-opacity=".11"/><stop offset=".65" stop-color="{color}" stop-opacity=".03"/><stop offset="1" stop-color="{color}" stop-opacity="0"/>
</radialGradient>
</defs>
<rect width="{w}" height="{h}" fill="url(#halo)"/>
<rect width="{w}" height="{h}" fill="url(#highlight)"/>
</svg>"#,
                middle = length * 0.5,
                focus = (length * 0.26).min(156.0),
                spread = (length * 0.43).min(260.0),
            );
            vec![DisplayItem::SvgMask {
                bounds,
                source: source.into(),
                tint: None,
                opacity: 1.0,
            }]
        })
        .build()
        .exclude_from_hit_testing()
    }
}

const WHITE: Oklch = Oklch::new(1.0, 0.0, 0.0);

#[derive(Debug)]
pub struct Surfaces {
    pub bg: Oklch,
    pub inner: Oklch,
    pub ink: Oklch,
    pub ink_dim: Oklch,
}

impl Surfaces {
    #[must_use]
    pub fn of(theme: &ArtisanTheme) -> Self {
        let colors = &theme.colors;
        let (bg, inner) = if colors.mode.is_dark() {
            (
                colors.background,
                colors.surface.animate_to(colors.white, 0.06),
            )
        } else {
            (colors.white, colors.raised)
        };
        let (ink, ink_dim) = (colors.text, colors.text_muted);
        Self {
            bg,
            inner,
            ink,
            ink_dim,
        }
    }
}

#[must_use]
pub(crate) fn double_rule(theme: &ArtisanTheme, bleed: f32) -> Element {
    crate::ui::kit::Divider::Rule.build(theme, bleed)
}

#[must_use]
pub(crate) fn outlined(
    theme: &ArtisanTheme,
    surface: BackgroundPaint,
    radius: f32,
    shadows: Vec<ShadowLayer>,
    children: Vec<Element>,
) -> Element {
    aqua::ui::Container::column()
        .styles([
            Style::new()
                .flex_grow(1.0)
                .min_width(px(0.0))
                .min_height(px(0.0))
                .radius(px(radius)),
            Style::new().background_paint(surface).shadows(shadows),
        ])
        .children(children)
        .child(crate::ui::carved::face::Outline::of(theme).layer(radius))
        .build()
}

pub(crate) fn vertical(top: Oklch, bottom: Oklch) -> BackgroundPaint {
    BackgroundPaint::LinearGradient {
        angle: 180.0,
        color_space: GradientColorSpace::Srgb,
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
    }
}

#[must_use]
pub(crate) fn soft(theme: &ArtisanTheme, casts: [Cast; 2]) -> Vec<ShadowLayer> {
    casts
        .into_iter()
        .map(|cast| ShadowLayer {
            dx: 0.0,
            dy: cast.dy,
            blur: cast.blur,
            spread: cast.spread,
            inset: false,
            color: aqua_core::Oklch::BLACK.with_alpha(cast.alpha_in(theme.colors.mode)),
        })
        .collect()
}

#[must_use]
pub fn rest_shadows(theme: &ArtisanTheme) -> Vec<ShadowLayer> {
    soft(theme, Cast::REST)
}

#[must_use]
pub(crate) fn key_shadows(theme: &ArtisanTheme) -> Vec<ShadowLayer> {
    soft(theme, Cast::KEY)
}

#[must_use]
pub fn hex(color: Oklch) -> String {
    let srgb = color.to_srgb();
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "the channel is clamped to 0..=255 first"
    )]
    let channel = |value: f32| (value * 255.0).round().clamp(0.0, 255.0) as u8;
    format!(
        "#{:02x}{:02x}{:02x}",
        channel(srgb.r),
        channel(srgb.g),
        channel(srgb.b)
    )
}

pub const POLAR_HAZE: Oklch = Oklch::new(0.8824, 0.0368, 248.24);
pub const POLAR_SKY: Oklch = Oklch::new(0.6765, 0.0862, 251.28);
pub const POLAR_BLUE: Oklch = Oklch::new(0.4695, 0.1143, 260.44);
pub const POLAR_NAVY: Oklch = Oklch::new(0.339, 0.1106, 266.41);
pub const POLAR_EDGE: Oklch = Oklch::new(0.2214, 0.0814, 267.91);
pub const POLAR_SHADE: Oklch = Oklch::new(0.1727, 0.0635, 267.91);
pub const POLAR_HIGHLIGHT: Oklch = Oklch::new(0.9369, 0.031, 252.69);
pub const POLAR_INK: Oklch = Oklch::new(1.0, 0.0, 0.0);

const SOLAR_HAZE: Oklch = Oklch::new(0.96, 0.08, 95.0);
const SOLAR_LIGHT: Oklch = Oklch::new(0.86, 0.145, 88.0);
const SOLAR_GOLD: Oklch = Oklch::new(0.73, 0.155, 78.0);
const SOLAR_DEEP: Oklch = Oklch::new(0.56, 0.125, 68.0);
const SOLAR_HIGHLIGHT: Oklch = Oklch::new(0.98, 0.05, 96.0);
pub const SOLAR_INK: Oklch = Oklch::new(0.18, 0.03, 65.0);

struct Gloss {
    haze: Oklch,
    light: Oklch,
    mid: Oklch,
    deep: Oklch,
    highlight: Oklch,
}

const POLAR: Gloss = Gloss {
    haze: POLAR_HAZE,
    light: POLAR_SKY,
    mid: POLAR_BLUE,
    deep: POLAR_NAVY,
    highlight: POLAR_HIGHLIGHT,
};

const SOLAR: Gloss = Gloss {
    haze: SOLAR_HAZE,
    light: SOLAR_LIGHT,
    mid: SOLAR_GOLD,
    deep: SOLAR_DEEP,
    highlight: SOLAR_HIGHLIGHT,
};

#[must_use]
pub fn polar_selection() -> BackgroundPaint {
    vertical(POLAR_NAVY, POLAR_SKY.animate_to(POLAR_HAZE, 0.28))
}

#[must_use]
pub fn polar_face(bounds: Rect, lift: f32, radius: f32) -> DisplayItem {
    gloss_face(bounds, lift, radius, &POLAR)
}

#[must_use]
pub fn solar_face(bounds: Rect, lift: f32, radius: f32) -> DisplayItem {
    gloss_face(bounds, lift, radius, &SOLAR)
}

pub(crate) fn tinted_polar_face(
    bounds: Rect,
    radius: f32,
    tint: impl Fn(Oklch) -> Oklch,
) -> DisplayItem {
    let gloss = Gloss {
        haze: tint(POLAR.haze),
        light: tint(POLAR.light),
        mid: tint(POLAR.mid),
        deep: tint(POLAR.deep),
        highlight: tint(POLAR.highlight),
    };
    gloss_face(bounds, 0.0, radius, &gloss)
}

fn gloss_face(bounds: Rect, lift: f32, radius: f32, gloss: &Gloss) -> DisplayItem {
    let (w, h) = (bounds.w.max(2.0), bounds.h.max(2.0));
    let stop = |color: Oklch| hex(color.animate_to(POLAR_INK, lift));
    let source = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {w} {h}"><defs><radialGradient id="p" gradientUnits="userSpaceOnUse" cx="{cx}" cy="{cy}" r="{rx}" gradientTransform="translate({cx} {cy}) scale(1 {ratio}) translate(-{cx} -{cy})"><stop offset="0" stop-color="{haze}"/><stop offset="0.25" stop-color="{light}"/><stop offset="0.58" stop-color="{mid}"/><stop offset="0.92" stop-color="{deep}"/></radialGradient><linearGradient id="t" gradientUnits="userSpaceOnUse" x1="0" y1="1" x2="0" y2="2.5"><stop offset="0" stop-color="{highlight}" stop-opacity="0.28"/><stop offset="1" stop-color="{highlight}" stop-opacity="0"/></linearGradient><linearGradient id="b" gradientUnits="userSpaceOnUse" x1="0" y1="{shade_top}" x2="0" y2="{shade_bottom}"><stop offset="0" stop-color="{shade}" stop-opacity="0"/><stop offset="1" stop-color="{shade}" stop-opacity="0.22"/></linearGradient></defs><rect width="{w}" height="{h}" rx="{radius}" fill="url(#p)"/><rect width="{w}" height="{h}" rx="{radius}" fill="url(#t)"/><rect width="{w}" height="{h}" rx="{radius}" fill="url(#b)"/></svg>"#,
        cx = w * 0.5,
        cy = h * 1.25,
        rx = w * 1.3,
        ratio = (h * 1.4) / (w * 1.3),
        shade_top = h - 2.5,
        shade_bottom = h - 1.0,
        haze = stop(gloss.haze),
        light = stop(gloss.light),
        mid = stop(gloss.mid),
        deep = stop(gloss.deep),
        highlight = hex(gloss.highlight),
        shade = hex(Oklch::new(0.0, 0.0, 0.0)),
    );
    DisplayItem::SvgMask {
        bounds,
        source: Arc::<str>::from(source),
        tint: None,
        opacity: 1.0,
    }
}

#[must_use]
fn radial_glow(bounds: Rect, color: Oklch, alpha: f32) -> DisplayItem {
    let (w, h) = (bounds.w.max(1.0), bounds.h.max(1.0));
    let tint = hex(color);
    let source = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {w} {h}"><radialGradient id="g" gradientUnits="userSpaceOnUse" cx="{cx}" cy="{cy}" r="{rx}" gradientTransform="translate({cx} {cy}) scale(1 {ratio}) translate(-{cx} -{cy})"><stop offset="0" stop-color="{tint}" stop-opacity="{alpha}"/><stop offset="0.7" stop-color="{tint}" stop-opacity="0"/></radialGradient><rect width="{w}" height="{h}" fill="url(#g)"/></svg>"#,
        cx = w * 0.5,
        cy = h * 1.15,
        rx = w * 0.7,
        ratio = (h * 1.1) / (w * 0.7),
    );
    DisplayItem::SvgMask {
        bounds,
        source: Arc::<str>::from(source),
        tint: None,
        opacity: 1.0,
    }
}

#[must_use]
pub fn key_face(theme: &ArtisanTheme, radius: f32, height: f32) -> Element {
    let surfaces = Surfaces::of(theme);
    outlined(
        theme,
        crate::ui::kit::surface::Depth::Raised.paint(theme, surfaces.bg),
        radius,
        key_shadows(theme),
        vec![
            aqua::ui::Container::new()
                .styles([Style::new()
                    .absolute_at(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                    .radius(px(radius))
                    .clip(true)])
                .child(
                    aqua::ui::Canvas::new()
                        .styles([Style::new().absolute_at(
                            Some(0.0),
                            Some(0.0),
                            Some(0.0),
                            Some(0.0),
                        )])
                        .on_paint(|bounds| vec![radial_glow(bounds, WHITE, 0.07)])
                        .build()
                        .exclude_from_hit_testing(),
                )
                .build()
                .exclude_from_hit_testing(),
            aqua::ui::Container::new()
                .styles([Style::new().height(px(height))])
                .build(),
        ],
    )
}
