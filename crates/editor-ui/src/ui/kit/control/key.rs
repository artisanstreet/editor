use super::{Activation, activatable, focus_ring, pressable};
use crate::ui::asset::source_asset_glyph;
use crate::ui::chrome::card::{POLAR_INK, Surfaces, key_face, polar_face, solar_face};
use crate::ui::kit::tokens::{IconSize, Radius};
use crate::ui::theme::ArtisanTheme;
use aqua_core::CursorIcon;
use aqua_ui::element::{Button, Canvas, Container, Element, Key as NodeKey};
use aqua_ui::style::{Length, Style};
use aqua_ui::tree::ActionEvent;
use aqua_ui::{AlignItems, JustifyContent};
use editor_assets::AssetId;

const PRESS: f32 = 1.5;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum KeySize {
    Md,
    Lg,
}

impl KeySize {
    #[must_use]
    pub const fn edge(self) -> f32 {
        match self {
            Self::Md => 32.0,
            Self::Lg => 36.0,
        }
    }
}

#[derive(Debug)]
pub enum KeyFace {
    Glyph(AssetId),
    Content(Element),
}

pub struct Key {
    id: NodeKey,
    theme: ArtisanTheme,
    label: String,
    size: KeySize,
    face: KeyFace,
    wide: bool,
    primary: bool,
    solar: Option<(&'static str, f32)>,
    disabled: bool,
    on_activate: Option<Box<dyn Fn(ActionEvent)>>,
}

impl std::fmt::Debug for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Key").finish_non_exhaustive()
    }
}

impl Key {
    #[expect(
        clippy::large_types_passed_by_value,
        reason = "the key cap stores this theme copy and paints from it when built"
    )]
    pub fn new(
        key: impl Into<NodeKey>,
        theme: ArtisanTheme,
        label: impl Into<String>,
        size: KeySize,
        face: KeyFace,
    ) -> Self {
        Self {
            id: key.into(),
            theme,
            label: label.into(),
            size,
            face,
            wide: false,
            primary: false,
            solar: None,
            disabled: false,
            on_activate: None,
        }
    }

    #[must_use]
    pub const fn wide(mut self) -> Self {
        self.wide = true;
        self
    }

    #[must_use]
    pub const fn primary(mut self) -> Self {
        self.primary = true;
        self
    }

    #[must_use]
    pub const fn solar_overlay(mut self, key: &'static str, opacity: f32) -> Self {
        self.solar = Some((key, opacity));
        self
    }

    #[must_use]
    pub const fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    #[must_use]
    pub fn on_activate(mut self, handler: impl Fn(ActionEvent) + 'static) -> Self {
        self.on_activate = Some(Box::new(handler));
        self
    }

    #[must_use]
    pub fn build(self) -> Element {
        let theme = self.theme;
        let edge = self.size.edge();
        let radius = Radius::Field.px();
        let surfaces = Surfaces::of(&theme);
        let width = if self.wide {
            Length::Pct(100.0)
        } else {
            Length::Px(edge)
        };
        let ink = if self.primary {
            POLAR_INK
        } else {
            surfaces.ink
        };
        let content = match self.face {
            KeyFace::Glyph(icon) => {
                source_asset_glyph(icon, IconSize::Md.px(), ink.to_reference_paint())
            }
            KeyFace::Content(element) => element,
        };
        let face = if self.primary {
            let gloss = |paint: fn(aqua_core::Rect, f32, f32) -> aqua_core::DisplayItem| {
                Canvas::new()
                    .style(
                        Style::new()
                            .width(Length::Pct(100.0))
                            .height(Length::Pct(100.0)),
                    )
                    .on_paint(move |bounds| vec![paint(bounds, 0.0, radius)])
                    .build()
            };
            match self.solar {
                Some((key, opacity)) => Container::new()
                    .style(
                        Style::new()
                            .width(Length::Pct(100.0))
                            .height(Length::Pct(100.0)),
                    )
                    .child(gloss(polar_face))
                    .child(
                        Container::new()
                            .style(
                                Style::new()
                                    .absolute_at(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                                    .opacity(opacity),
                            )
                            .child(gloss(solar_face))
                            .build()
                            .with_key(key),
                    )
                    .build(),
                None => gloss(polar_face),
            }
        } else {
            key_face(&theme, radius, edge)
        };
        let button = Button::builder()
            .style(
                Style::new()
                    .width(width)
                    .height(Length::Px(edge))
                    .flex_shrink(0.0)
                    .align(AlignItems::CENTER)
                    .justify(JustifyContent::CENTER)
                    .radius(Length::Px(radius)),
            )
            .child(
                Container::new()
                    .style(Style::new().absolute_at(Some(0.0), Some(0.0), Some(0.0), Some(0.0)))
                    .child(face)
                    .build()
                    .exclude_from_hit_testing(),
            )
            .child(content);
        let activation = Activation {
            key: self.id,
            label: self.label,
            disabled: self.disabled,
            on_activate: self.on_activate,
            debug_selector: None,
        };
        activatable(button, activation, |element| {
            let element = element
                .cursor(CursorIcon::Pointer)
                .focus_visible_style(focus_ring(&theme));
            pressable(element, &theme, PRESS)
        })
    }
}
