pub mod band;
pub mod drawer;

mod depth;
pub use depth::Depth;

use crate::ui::carved::face::Outline;
use crate::ui::chrome::card::{Surfaces, outlined, soft};
use crate::ui::kit::Spaced;
use crate::ui::kit::tokens::{Corner, Elevation, Inset, Radius, Space};
use crate::ui::theme::{ArtisanTheme, Cast, Oklch, Opacity};
use aqua::style::BackgroundPaint;
use aqua_ui::element::{Container, Element};
use aqua_ui::style::{Length, Style};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Tooltip {
    Brief,
    Card,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Picker {
    List,
    Sheet,
    Group,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Media {
    Frame,
    Thumb,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Tone {
    Neutral,
    Info,
    Success,
    Warning,
    Danger,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Underlay {
    Frame,
    Card,
    Inset,
}

impl Underlay {
    #[must_use]
    pub const fn floating_fill(self, surfaces: &Surfaces) -> Oklch {
        match self {
            Self::Frame | Self::Inset => surfaces.bg,
            Self::Card => surfaces.inner,
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Material {
    Floating(Underlay),
    Outlined(Depth, Oklch),
    Raised,
    Clip,
    Tint(Tone),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Surface {
    Menu,
    Picker(Picker),
    Tooltip(Tooltip),
    Dialog,
    Card,
    Inset,
    Code,
    Composer,
    Field,
    Media(Media),
    Callout(Tone),
    Pill(f32),
    Bubble,
}

impl Surface {
    #[must_use]
    const fn corner(self) -> Corner {
        match self {
            Self::Menu
            | Self::Picker(Picker::List | Picker::Sheet)
            | Self::Tooltip(_)
            | Self::Inset
            | Self::Code
            | Self::Callout(_)
            | Self::Media(Media::Frame) => Corner::Fixed(Radius::Panel),
            Self::Dialog | Self::Card | Self::Bubble => Corner::Fixed(Radius::Shell),
            Self::Composer => Corner::Fixed(Radius::Well),
            Self::Picker(Picker::Group) | Self::Field | Self::Media(Media::Thumb) => {
                Corner::Fixed(Radius::Field)
            }
            Self::Pill(_) => Corner::Full,
        }
    }

    #[must_use]
    pub const fn padding(self) -> Option<Space> {
        match self {
            Self::Menu | Self::Picker(Picker::List) | Self::Inset | Self::Pill(_) => {
                Some(Space::S6)
            }
            Self::Picker(Picker::Sheet) => Some(Space::S4),
            Self::Tooltip(Tooltip::Brief)
            | Self::Dialog
            | Self::Card
            | Self::Code
            | Self::Composer
            | Self::Field => Some(Space::S8),
            Self::Callout(_) | Self::Bubble => Some(Space::S12),
            Self::Tooltip(Tooltip::Card) => Some(Space::S16),
            Self::Picker(Picker::Group) | Self::Media(_) => None,
        }
    }

    #[must_use]
    const fn material(self, surfaces: &Surfaces, frame: Oklch) -> Material {
        match self {
            Self::Menu
            | Self::Picker(Picker::Sheet)
            | Self::Pill(_)
            | Self::Tooltip(Tooltip::Brief) => Material::Floating(Underlay::Inset),
            Self::Picker(Picker::List | Picker::Group)
            | Self::Tooltip(Tooltip::Card)
            | Self::Dialog
            | Self::Composer => Material::Floating(Underlay::Card),
            Self::Card => Material::Outlined(Depth::Raised, surfaces.bg),
            Self::Inset => Material::Outlined(Depth::Recessed, surfaces.inner),
            Self::Code => Material::Outlined(Depth::Recessed, frame),
            Self::Field => Material::Outlined(Depth::Recessed, surfaces.bg),
            Self::Bubble => Material::Raised,
            Self::Media(_) => Material::Clip,
            Self::Callout(tone) => Material::Tint(tone),
        }
    }

    #[must_use]
    pub(crate) const fn elevation(self) -> Elevation {
        match self {
            Self::Menu
            | Self::Picker(_)
            | Self::Tooltip(_)
            | Self::Dialog
            | Self::Pill(_)
            | Self::Composer => Elevation::Overlay,
            Self::Card | Self::Inset | Self::Bubble | Self::Media(Media::Frame) => Elevation::Rest,
            Self::Field => Elevation::Key,
            Self::Code | Self::Media(Media::Thumb) | Self::Callout(_) => Elevation::Flat,
        }
    }

    #[must_use]
    pub fn shadows(self, theme: &ArtisanTheme) -> Vec<aqua::ShadowLayer> {
        self.elevation().shadows(theme)
    }

    #[must_use]
    pub fn padding_px(self) -> f32 {
        self.padding().map_or(0.0, Space::px)
    }

    #[must_use]
    pub fn radius_px(self) -> f32 {
        match self {
            Self::Pill(height) => Corner::Full.resolve(height),
            Self::Menu
            | Self::Picker(_)
            | Self::Tooltip(_)
            | Self::Dialog
            | Self::Card
            | Self::Inset
            | Self::Code
            | Self::Composer
            | Self::Field
            | Self::Media(_)
            | Self::Callout(_)
            | Self::Bubble => self.corner().resolve(0.0),
        }
    }

    #[must_use]
    pub fn child_radius(self) -> Option<Radius> {
        let Corner::Fixed(radius) = self.corner() else {
            return None;
        };
        Inset::of(self.padding_px()).and_then(|inset| radius.inset(inset))
    }

    #[must_use]
    pub fn build(self, theme: &ArtisanTheme, children: Vec<Element>) -> Element {
        let radius = self.radius_px();
        let shadows = self.shadows(theme);
        let surfaces = Surfaces::of(theme);
        let padding = Style::new().padding(Length::Px(self.padding_px()));
        let sized = match self {
            Self::Pill(height) => padding.height(Length::Px(height)),
            Self::Menu
            | Self::Picker(_)
            | Self::Tooltip(_)
            | Self::Dialog
            | Self::Card
            | Self::Inset
            | Self::Code
            | Self::Composer
            | Self::Field
            | Self::Media(_)
            | Self::Callout(_)
            | Self::Bubble => padding,
        };
        let shell = |shadows| {
            Container::column()
                .radius(radius)
                .style(Style::new().shadows(shadows))
        };
        match self.material(&surfaces, theme.colors.frame) {
            Material::Floating(underlay) => shell(shadows)
                .style(Style::new().background_paint(
                    Depth::Raised.paint(theme, underlay.floating_fill(&surfaces)),
                ))
                .children(children)
                .child(Outline::of(theme).layer(radius))
                .build()
                .style(sized),
            Material::Outlined(depth, base) => {
                outlined(theme, depth.paint(theme, base), radius, shadows, children).style(sized)
            }
            Material::Raised => shell(shadows)
                .style(Style::new().background_paint(BackgroundPaint::Solid(
                    theme.colors.raised.to_reference_paint(),
                )))
                .children(children)
                .build()
                .style(sized),
            Material::Clip => shell(shadows)
                .clip(true)
                .children(children)
                .build()
                .style(sized),
            Material::Tint(tone) => shell(shadows)
                .style(Style::new().background_paint(BackgroundPaint::Solid(
                    tint(theme, tone).at(Opacity::ToneTint).to_reference_paint(),
                )))
                .children(children)
                .build()
                .style(sized),
        }
    }
}

#[must_use]
pub fn tint(theme: &ArtisanTheme, tone: Tone) -> Oklch {
    match tone {
        Tone::Neutral => theme.colors.text,
        Tone::Info => theme.colors.banner_info.text,
        Tone::Success => theme.colors.banner_success.text,
        Tone::Warning => theme.colors.banner_warning.text,
        Tone::Danger => theme.colors.banner_error.text,
    }
}

#[must_use]
pub fn solid(color: Oklch) -> Style {
    Style::new().background_paint(BackgroundPaint::Solid(color.to_reference_paint()))
}

#[must_use]
pub fn scrim(strength: f32) -> Style {
    Style::new()
        .absolute_at(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .background_paint(BackgroundPaint::Solid(aqua_core::Hsla {
            h: 0.0,
            s: 0.0,
            l: 0.0,
            a: strength,
        }))
}

#[must_use]
pub fn frame(theme: &ArtisanTheme) -> Style {
    Style::new().background_paint(Depth::Frame.paint(theme, theme.colors.frame))
}

#[must_use]
pub fn stack_shadow(theme: &ArtisanTheme) -> Style {
    Style::new().shadows(soft(theme, Cast::STACK))
}

#[must_use]
pub fn floating_field(theme: &ArtisanTheme) -> Style {
    Style::new()
        .background_paint(Depth::Raised.paint(theme, Surfaces::of(theme).inner))
        .shadows(Elevation::Rest.shadows(theme))
}

#[must_use]
pub fn framed(theme: &ArtisanTheme, header: Element, inner: Vec<Element>) -> Element {
    let stack = Container::column()
        .style(Style::new().min_height(Length::Px(0.0)))
        .spaced(Space::from(Inset::Frame))
        .child(header)
        .child(Surface::Inset.build(theme, inner))
        .build();
    Surface::Card.build(theme, vec![stack])
}

#[must_use]
pub fn rimmed(theme: &ArtisanTheme, padding: Space, content: Element) -> Element {
    let radius = Surface::Card.radius_px();
    Container::column()
        .radius(radius)
        .padded(padding)
        .style(frame(theme))
        .child(content)
        .child(Outline::of(theme).layer(radius))
        .build()
}
