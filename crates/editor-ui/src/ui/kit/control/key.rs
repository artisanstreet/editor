use super::{Activation, activatable, focus_ring, pressable};
use crate::ui::asset::source_asset_glyph;
use crate::ui::chrome::card::{Surfaces, key_face};
use crate::ui::kit::bare_button;
use crate::ui::kit::tokens::{IconSize, Radius};
use crate::ui::theme::ArtisanTheme;
use aqua_core::CursorIcon;
use aqua_ui::element::{Container, Element, Key as NodeKey};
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
            on_activate: None,
        }
    }

    #[must_use]
    pub const fn wide(mut self) -> Self {
        self.wide = true;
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
        let content = match self.face {
            KeyFace::Glyph(icon) => {
                source_asset_glyph(icon, IconSize::Md.px(), surfaces.ink.to_reference_paint())
            }
            KeyFace::Content(element) => element,
        };
        let face = key_face(&theme, radius, edge);
        let button = bare_button()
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
            disabled: false,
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
