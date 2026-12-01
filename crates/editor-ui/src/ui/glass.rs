use aqua_ui::{
    element::{Container, Element},
    style::Style,
};

use super::kit::surface::glass as kit_glass;
use super::kit::{Elevation as KitElevation, Inset, Radius};
use super::theme::{ArtisanTheme, Elevation, Oklch, Opacity, ShadowLayer, ThemeMode};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Gradient {
    pub(crate) angle_degrees: f32,
    pub(crate) start: Oklch,
    pub(crate) end: Oklch,
    pub(crate) end_position: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlassShadow {
    color: Oklch,
    offset_x: f32,
    offset_y: f32,
    css_blur: f32,
    spread: f32,
    inset: bool,
}

impl From<GlassShadow> for aqua::ShadowLayer {
    fn from(shadow: GlassShadow) -> Self {
        Self {
            dx: shadow.offset_x,
            dy: shadow.offset_y,
            blur: shadow.css_blur,
            spread: shadow.spread,
            inset: shadow.inset,
            color: shadow.color.to_paint(),
        }
    }
}

impl From<GlassShadow> for aqua_ui::style::HslaShadowLayer {
    fn from(shadow: GlassShadow) -> Self {
        Self {
            dx: shadow.offset_x,
            dy: shadow.offset_y,
            blur: shadow.css_blur,
            spread: shadow.spread,
            inset: shadow.inset,
            color: shadow.color.to_reference_paint(),
        }
    }
}

pub(crate) fn glass_control_fill(theme: &ArtisanTheme) -> Gradient {
    let colors = &theme.colors;
    let (start, end) = match colors.mode {
        ThemeMode::Dark => (colors.hover, colors.background),
        ThemeMode::Light => (colors.background, colors.raised),
    };
    Gradient {
        angle_degrees: 180.0,
        start,
        end,
        end_position: 1.0,
    }
}

fn elevation_shadow(layer: ShadowLayer) -> GlassShadow {
    GlassShadow {
        color: layer.color,
        offset_x: layer.offset_x,
        offset_y: layer.offset_y,
        css_blur: layer.blur_radius,
        spread: layer.spread_radius,
        inset: false,
    }
}

pub(crate) fn card_shadows(theme: &ArtisanTheme) -> Vec<GlassShadow> {
    std::iter::once(theme.elevation.hairline)
        .chain(theme.elevation.drops(Elevation::Raised).iter().copied())
        .map(elevation_shadow)
        .collect()
}

fn glass_rims(theme: &ArtisanTheme) -> Vec<GlassShadow> {
    let colors = &theme.colors;
    let shade = match colors.mode {
        ThemeMode::Light => colors.black.with_alpha(0.05),
        ThemeMode::Dark => colors.black.at(Opacity::RimShade),
    };
    [
        (colors.white.at(Opacity::RimLight), -1.0, false),
        (colors.white.at(Opacity::RimInner), 1.0, true),
        (shade, -1.0, true),
    ]
    .into_iter()
    .map(|(color, offset_y, inset)| GlassShadow {
        color,
        offset_x: 0.0,
        offset_y,
        css_blur: 0.0,
        spread: 0.0,
        inset,
    })
    .collect()
}

pub(crate) fn glass_card_shadows(theme: &ArtisanTheme, elevation: Elevation) -> Vec<GlassShadow> {
    let mut shadows = glass_rims(theme);
    shadows.push(elevation_shadow(theme.elevation.hairline));
    shadows.extend(
        theme
            .elevation
            .drops(elevation)
            .iter()
            .copied()
            .map(elevation_shadow),
    );
    shadows
}

const COMPOSER_PADDING: f32 = Inset::Frame.px();
const COMPOSER_RADIUS: f32 = Radius::Well.px();
fn on_glass(content: Element) -> Element {
    use aqua_ui::style::{Axis, Length};
    Container::new()
        .width(Length::Pct(100.0))
        .style(Style::new().axis(Axis::Column))
        .child(content)
        .build()
}

#[derive(Debug)]
pub struct ComposerFrame {
    theme: ArtisanTheme,
    content: Element,
    nested: bool,
}

impl ComposerFrame {
    #[expect(
        clippy::large_types_passed_by_value,
        reason = "the composer frame stores this theme copy and paints from it when built"
    )]
    pub fn new(theme: ArtisanTheme, content: Element) -> Self {
        Self {
            theme,
            content,
            nested: false,
        }
    }

    #[must_use]
    pub const fn nested(mut self, nested: bool) -> Self {
        self.nested = nested;
        self
    }

    pub fn build(self) -> Element {
        use aqua_ui::style::{Axis, Length};
        let radius = COMPOSER_RADIUS;
        if self.nested {
            on_glass(self.content)
        } else {
            Container::new()
                .width(Length::Pct(100.0))
                .padding(COMPOSER_PADDING)
                .radius(radius)
                .style(
                    Style::new()
                        .axis(Axis::Column)
                        .shadows(KitElevation::Overlay.shadows(&self.theme)),
                )
                .child(kit_glass::paint(
                    &self.theme,
                    kit_glass::Shade::Clear,
                    radius,
                ))
                .child(self.content)
                .build()
        }
    }
}
