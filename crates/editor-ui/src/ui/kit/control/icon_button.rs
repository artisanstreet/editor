use super::{Activation, activatable, focus_ring, pressable};
use crate::ui::asset::source_asset_glyph;
use crate::ui::kit::bare_button;
use crate::ui::kit::hover::{Hover, live};
use crate::ui::kit::surface::{Surface, Underlay};
use crate::ui::kit::tokens::{IconSize, Inset, Radius, concentric};
use crate::ui::theme::ArtisanTheme;
use aqua_core::CursorIcon;
use aqua_ui::element::{Element, Key};
use aqua_ui::style::{Length, Style};
use aqua_ui::tree::ActionEvent;
use aqua_ui::{AlignItems, JustifyContent};
use editor_assets::AssetId;

pub(crate) const CORNER_INSET: f32 = Inset::Edge.px() - crate::ui::media_frame::EDGE;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum IconButtonSize {
    Sm,
    Md,
    Lg,
}

impl IconButtonSize {
    #[must_use]
    pub const fn edge(self) -> f32 {
        match self {
            Self::Sm => 24.0,
            Self::Md => 32.0,
            Self::Lg => 36.0,
        }
    }

    #[must_use]
    const fn glyph(self) -> IconSize {
        match self {
            Self::Sm => IconSize::Sm,
            Self::Md | Self::Lg => IconSize::Md,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Finish {
    Plain,
    Floating(Underlay),
}

pub struct IconButton {
    key: Key,
    theme: ArtisanTheme,
    icon: AssetId,
    label: String,
    size: IconButtonSize,
    finish: Finish,
    radius: f32,
    muted: bool,
    hover: Hover,
    still: bool,
    disabled: bool,
    on_activate: Option<Box<dyn Fn(ActionEvent)>>,
}

impl std::fmt::Debug for IconButton {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IconButton").finish_non_exhaustive()
    }
}

impl IconButton {
    #[expect(
        clippy::large_types_passed_by_value,
        reason = "the icon button stores this theme copy and paints from it when built"
    )]
    pub fn new(
        key: impl Into<Key>,
        theme: ArtisanTheme,
        icon: AssetId,
        label: impl Into<String>,
        size: IconButtonSize,
        finish: Finish,
    ) -> Self {
        Self {
            key: key.into(),
            theme,
            icon,
            label: label.into(),
            size,
            finish,
            radius: Radius::Field.px(),
            muted: false,
            hover: Hover::Neutral,
            still: false,
            disabled: false,
            on_activate: None,
        }
    }

    #[expect(
        clippy::large_types_passed_by_value,
        reason = "the icon button stores this theme copy and paints from it when built"
    )]
    pub(crate) fn corner_close(
        key: impl Into<Key>,
        theme: ArtisanTheme,
        label: impl Into<String>,
        surface_radius: f32,
    ) -> Self {
        Self::new(
            key,
            theme,
            AssetId::TABLER_X,
            label,
            IconButtonSize::Sm,
            Finish::Floating(Underlay::Inset),
        )
        .muted()
        .nested(surface_radius, CORNER_INSET)
    }

    #[must_use]
    pub fn within(mut self, surface: Surface) -> Self {
        self.radius = surface.child_radius().map_or_else(
            || concentric(surface.radius_px(), surface.padding_px()),
            Radius::px,
        );
        self
    }

    #[must_use]
    pub fn nested(mut self, outer_radius: f32, inset: f32) -> Self {
        self.radius = concentric(outer_radius, inset);
        self
    }

    #[must_use]
    pub const fn muted(mut self) -> Self {
        self.muted = true;
        self
    }

    #[must_use]
    pub const fn still(mut self) -> Self {
        self.still = true;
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
        self.build_inner(None)
    }

    #[must_use]
    pub fn build_with_glyph(self, glyph: Element) -> Element {
        self.build_inner(Some(glyph))
    }

    fn build_inner(self, glyph: Option<Element>) -> Element {
        let theme = self.theme;
        let edge = self.size.edge();
        let rest = if self.hover == Hover::Destructive {
            theme.colors.destructive_text
        } else if self.muted {
            theme.colors.text_muted
        } else {
            theme.colors.text
        };
        let mut button = bare_button().style(
            Style::new()
                .width(Length::Px(edge))
                .height(Length::Px(edge))
                .flex_shrink(0.0)
                .align(AlignItems::CENTER)
                .justify(JustifyContent::CENTER)
                .radius(Length::Px(self.radius))
                .hsl_text_color(rest.to_reference_text_color()),
        );
        if let Finish::Floating(underlay) = self.finish {
            let surfaces = crate::ui::chrome::card::Surfaces::of(&theme);
            button = button.fill(underlay.floating_fill(&surfaces).to_paint());
        }
        if !self.disabled && !self.still {
            button = button.child(live::layer(self.hover, &theme, self.radius, false));
        }
        button = button.child(glyph.unwrap_or_else(|| {
            source_asset_glyph(self.icon, self.size.glyph().px(), rest.to_reference_paint())
        }));
        if matches!(self.finish, Finish::Floating(_)) {
            button = button.child(crate::ui::carved::face::Outline::of(&theme).layer(self.radius));
        }
        let activation = Activation {
            key: self.key,
            label: self.label,
            disabled: self.disabled,
            on_activate: self.on_activate,
            debug_selector: None,
        };
        activatable(button, activation, |element| {
            if self.still {
                let element = element
                    .cursor(CursorIcon::Pointer)
                    .focus_visible_style(focus_ring(&theme));
                return pressable(element, &theme, 1.0);
            }
            let hover = Style::new().hsl_text_color(theme.colors.text.to_reference_text_color());
            let element = live::track(
                element
                    .cursor(CursorIcon::Pointer)
                    .focus_visible_style(focus_ring(&theme))
                    .hover_style(hover),
            );
            pressable(element, &theme, 1.0)
        })
    }
}
