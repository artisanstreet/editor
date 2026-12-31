use super::inset_focus;
use crate::ui::kit::bare_button;
use crate::ui::kit::tokens::IconSize;
use crate::ui::theme::{ArtisanTheme, Oklch};
use aqua_core::{BackgroundPaint, Insets, Role};
use aqua_ui::element::{Container, Element, Key};
use aqua_ui::style::{Length, Style};
use aqua_ui::tree::ActionEvent;
use aqua_ui::{AlignItems, JustifyContent};
use editor_assets::AssetId;

pub const WIDTH: f32 = 46.0;
const FRAME: f32 = 10.0;
const PANE: f32 = 7.0;
const CLOSE_RED: Oklch = Oklch::new(0.5361, 0.1912, 30.07);
const CLOSE_INK: Oklch = Oklch::new(1.0, 0.0, 0.0);

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Caption {
    Minimize,
    Maximize,
    Restore,
    Close,
}

pub struct CaptionButton {
    key: Key,
    theme: ArtisanTheme,
    caption: Caption,
    label: String,
    stroke: f32,
    lit: bool,
    on_activate: Option<Box<dyn Fn(ActionEvent)>>,
    on_hover: Option<Box<dyn Fn(bool)>>,
}

impl std::fmt::Debug for CaptionButton {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CaptionButton").finish_non_exhaustive()
    }
}

impl CaptionButton {
    #[expect(
        clippy::large_types_passed_by_value,
        reason = "the caption button stores this theme copy and paints from it when built"
    )]
    pub fn new(
        key: impl Into<Key>,
        theme: ArtisanTheme,
        caption: Caption,
        label: impl Into<String>,
    ) -> Self {
        Self {
            key: key.into(),
            theme,
            caption,
            label: label.into(),
            stroke: 1.0,
            lit: false,
            on_activate: None,
            on_hover: None,
        }
    }

    #[must_use]
    pub const fn stroke(mut self, stroke: f32) -> Self {
        self.stroke = stroke;
        self
    }

    #[must_use]
    pub const fn lit(mut self, lit: bool) -> Self {
        self.lit = lit;
        self
    }

    #[must_use]
    pub fn on_activate(mut self, handler: impl Fn(ActionEvent) + 'static) -> Self {
        self.on_activate = Some(Box::new(handler));
        self
    }

    #[must_use]
    pub fn on_hover(mut self, handler: impl Fn(bool) + 'static) -> Self {
        self.on_hover = Some(Box::new(handler));
        self
    }

    fn ink(&self) -> Oklch {
        match (self.caption, self.lit) {
            (Caption::Close, true) => CLOSE_INK,
            (_, true) => self.theme.colors.text,
            (_, false) => self.theme.colors.text_muted,
        }
    }

    fn outline(&self, insets: Insets) -> Style {
        Style::new()
            .width(Length::Px(PANE))
            .height(Length::Px(PANE))
            .hsla_border(insets, self.ink().to_reference_paint(), false)
    }

    fn glyph(&self) -> Element {
        let stroke = self.stroke;
        match self.caption {
            Caption::Minimize => {
                IconSize::Md.glyph(AssetId::TABLER_MINUS, self.ink().to_reference_paint())
            }
            Caption::Close => {
                IconSize::Md.glyph(AssetId::TABLER_X, self.ink().to_reference_paint())
            }
            Caption::Maximize => Container::new()
                .width(FRAME)
                .height(FRAME)
                .style(Style::new().hsla_border(
                    Insets::uniform(stroke),
                    self.ink().to_reference_paint(),
                    false,
                ))
                .build(),
            Caption::Restore => Container::new()
                .width(FRAME)
                .height(FRAME)
                .child(
                    Container::new()
                        .style(
                            self.outline(Insets {
                                top: stroke,
                                right: stroke,
                                ..Insets::default()
                            })
                            .absolute_at(
                                None,
                                Some(0.0),
                                Some(0.0),
                                None,
                            ),
                        )
                        .build(),
                )
                .child(
                    Container::new()
                        .style(self.outline(Insets::uniform(stroke)).absolute_at(
                            Some(0.0),
                            None,
                            None,
                            Some(0.0),
                        ))
                        .build(),
                )
                .build(),
        }
    }

    fn fill(&self, pressed: bool) -> Style {
        let dark = self.theme.colors.mode.is_dark();
        let paint = match (self.caption, pressed, dark) {
            (Caption::Close, false, _) => CLOSE_RED,
            (Caption::Close, true, _) => CLOSE_RED.with_alpha(0.9),
            (_, false, true) => self.theme.colors.text.with_alpha(0.06),
            (_, true, true) | (_, false, false) => self.theme.colors.text.with_alpha(0.04),
            (_, true, false) => self.theme.colors.text.with_alpha(0.025),
        };
        Style::new().background_paint(BackgroundPaint::Solid(paint.to_reference_paint()))
    }

    #[must_use]
    pub fn build(self) -> Element {
        let hover = self.fill(false);
        let pressed = self.fill(true);
        let mut button = bare_button()
            .width(WIDTH)
            .height(Length::Pct(100.0))
            .style(
                Style::new()
                    .flex_shrink(0.0)
                    .align(AlignItems::CENTER)
                    .justify(JustifyContent::CENTER),
            )
            .child(self.glyph());
        if let Some(handler) = self.on_activate {
            button = button.on_activate_event(handler);
        }
        let element = button
            .build()
            .with_key(self.key)
            .role(Role::Button)
            .aria_label(self.label)
            .tab_index(0)
            .keyboard_activation()
            .hover_style(hover)
            .pressed_style(pressed)
            .focus_visible_style(inset_focus(&self.theme));
        match self.on_hover {
            Some(handler) => element.on_hover_change(handler),
            None => element,
        }
    }
}
