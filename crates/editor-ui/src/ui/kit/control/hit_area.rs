use crate::ui::kit::bare_button;
use aqua_core::{CursorIcon, Role};
use aqua_ui::element::{Element, Key};
use aqua_ui::style::{Length, Style};

use super::focus_ring;
use crate::ui::theme::ArtisanTheme;

pub struct HitArea {
    key: Key,
    ring: Style,
    role: Role,
    label: String,
    children: Vec<Element>,
    on_activate: Option<Box<dyn Fn()>>,
}

impl std::fmt::Debug for HitArea {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HitArea").finish_non_exhaustive()
    }
}

impl HitArea {
    pub fn new(
        key: impl Into<Key>,
        theme: &ArtisanTheme,
        role: Role,
        label: impl Into<String>,
    ) -> Self {
        Self {
            key: key.into(),
            ring: focus_ring(theme),
            role,
            label: label.into(),
            children: Vec::new(),
            on_activate: None,
        }
    }

    #[must_use]
    pub fn child(mut self, child: Element) -> Self {
        self.children.push(child);
        self
    }

    #[must_use]
    pub fn on_activate(mut self, handler: impl Fn() + 'static) -> Self {
        self.on_activate = Some(Box::new(handler));
        self
    }

    #[must_use]
    pub fn build_text_row(self, theme: &ArtisanTheme) -> Element {
        self.build()
            .style(
                Style::new()
                    .width(Length::Pct(100.0))
                    .height(Length::Auto)
                    .min_width(Length::Px(0.0))
                    .hsl_text_color(theme.colors.text_muted.to_reference_text_color()),
            )
            .hover_style(Style::new().hsl_text_color(theme.colors.text.to_reference_text_color()))
    }

    #[must_use]
    pub fn build(self) -> Element {
        self.build_with(
            Style::new()
                .width(Length::Pct(100.0))
                .height(Length::Pct(100.0)),
        )
    }

    #[must_use]
    pub fn build_inline(self) -> Element {
        self.build_with(
            super::super::Radius::Field
                .style()
                .align(aqua_ui::AlignItems::CENTER)
                .flex_shrink(0.0),
        )
    }

    fn build_with(self, style: Style) -> Element {
        let mut button = bare_button().style(style);
        for child in self.children {
            button = button.child(child);
        }
        if let Some(handler) = self.on_activate {
            button = button.on_activate(handler);
        }
        button
            .build()
            .with_key(self.key)
            .role(self.role)
            .aria_label(self.label)
            .focusable(true)
            .cursor(CursorIcon::Pointer)
            .focus_visible_style(self.ring)
    }
}
