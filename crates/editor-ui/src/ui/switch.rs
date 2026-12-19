use crate::ui::kit::bare_button;
use aqua_core::{Insets, Role};
use aqua_ui::{
    element::{Element, Key},
    style::{Length, Style},
};

use super::kit::Space;
use super::theme::{ArtisanTheme, Opacity};

const REACH: Space = Space::S8;

pub struct Switch {
    id: Key,
    theme: ArtisanTheme,
    checked: bool,
    label: String,
    disabled: bool,
    focus_visible: bool,
    on_change: Option<Box<dyn Fn(bool)>>,
}

impl std::fmt::Debug for Switch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Switch").finish_non_exhaustive()
    }
}

impl Switch {
    #[expect(
        clippy::large_types_passed_by_value,
        reason = "the switch stores this theme copy and paints from it when built"
    )]
    pub fn new(
        id: impl Into<Key>,
        theme: ArtisanTheme,
        checked: bool,
        label: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            theme,
            checked,
            label: label.into(),
            disabled: false,
            focus_visible: false,
            on_change: None,
        }
    }

    #[must_use]
    pub const fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    #[must_use]
    pub fn on_change(mut self, handler: impl Fn(bool) + 'static) -> Self {
        self.on_change = Some(Box::new(handler));
        self
    }

    pub fn build(self) -> Element {
        let carve = super::carved::Carve::of(&self.theme);
        let (width, height) = (
            super::carved::well::SWITCH_WIDTH,
            super::carved::well::SWITCH_HEIGHT,
        );
        let track = super::carved::well::switch_track(&carve, self.checked);
        let checked = self.checked;
        let reach = REACH.px();
        let mut style = Style::new()
            .flex_shrink(0.0)
            .padding(Length::Px(reach))
            .margin_insets(Insets::uniform(-reach));
        let focus_style =
            Style::new()
                .clear_focus_ring()
                .hsla_shadows(vec![aqua_ui::style::HslaShadowLayer {
                    dx: 0.0,
                    dy: 0.0,
                    blur: 0.0,
                    spread: self.theme.interaction.focus_ring_width,
                    inset: false,
                    color: self
                        .theme
                        .colors
                        .ring
                        .at(Opacity::FocusRing)
                        .to_reference_paint(),
                }]);
        if self.focus_visible && !self.disabled {
            style.merge(&focus_style);
        }
        let outer = 2.0f32.mul_add(reach, height);
        let mut root = bare_button()
            .width(2.0f32.mul_add(reach, width))
            .height(outer)
            .radius(super::carved::well::SWITCH_RADIUS + reach)
            .style(style)
            .child(track);
        if self.disabled {
            root = root.opacity(Opacity::Disabled.alpha());
        }
        if let Some(handler) = self.on_change {
            root = root.on_activate(move || handler(!checked));
        }
        let element = root
            .build()
            .with_key(self.id)
            .role(Role::Switch)
            .aria_label(self.label)
            .aria_checked(checked)
            .focus_visible_style(focus_style)
            .disabled(self.disabled);
        if self.disabled {
            element
        } else {
            element.cursor(aqua_core::CursorIcon::Pointer)
        }
    }
}
