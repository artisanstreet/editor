use super::focus_ring;
use crate::ui::kit::tokens::TextRole;
use crate::ui::theme::{ArtisanTheme, Oklch};
use aqua_core::{CursorIcon, DisplayItem, Rect, Role};
use aqua_text::overflow::OverflowMode;
use aqua_ui::element::{Button, Canvas, Container, Element, Key, Text};
use aqua_ui::style::{Length, Style};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum LinkTone {
    Link,
    Crumb,
}

pub struct Link {
    key: Key,
    theme: ArtisanTheme,
    tone: LinkTone,
    text: String,
    current: bool,
    on_activate: Option<Box<dyn Fn()>>,
}

impl std::fmt::Debug for Link {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Link").finish_non_exhaustive()
    }
}

impl Link {
    #[expect(
        clippy::large_types_passed_by_value,
        reason = "the link stores this theme copy and paints from it when built"
    )]
    pub fn new(
        key: impl Into<Key>,
        theme: ArtisanTheme,
        tone: LinkTone,
        text: impl Into<String>,
    ) -> Self {
        Self {
            key: key.into(),
            theme,
            tone,
            text: text.into(),
            current: false,
            on_activate: None,
        }
    }

    #[must_use]
    pub const fn current(mut self, current: bool) -> Self {
        self.current = current;
        self
    }

    #[must_use]
    pub fn on_activate(mut self, handler: impl Fn() + 'static) -> Self {
        self.on_activate = Some(Box::new(handler));
        self
    }

    #[must_use]
    pub fn build(self) -> Element {
        let theme = self.theme;
        let style = Style::new().min_width(Length::Px(0.0)).flex_shrink(1.0);
        let mut button = match self.tone {
            LinkTone::Link => Button::builder()
                .style(style.opacity(0.9))
                .child(gradient_label(&theme, &self.text)),
            LinkTone::Crumb => {
                let color = if self.current {
                    theme.colors.text
                } else {
                    theme.colors.text_muted
                };
                Button::builder()
                    .style(style.hsl_text_color(color.to_reference_text_color()))
                    .child(label(&theme, &self.text).build())
            }
        };
        if let Some(handler) = self.on_activate {
            button = button.on_activate(handler);
        }
        button
            .build()
            .with_key(self.key)
            .role(Role::Button)
            .aria_label(self.text)
            .keyboard_activation()
            .focusable(true)
            .cursor(CursorIcon::Pointer)
            .focus_visible_style(focus_ring(&theme))
            .hover_style(
                Style::new()
                    .opacity(1.0)
                    .hsl_text_color(theme.colors.text.to_reference_text_color()),
            )
    }
}

fn label(theme: &ArtisanTheme, text: &str) -> Text {
    Text::new(text)
        .text_style(TextRole::Label.style(theme))
        .overflow(OverflowMode::EndEllipsis)
        .style(Style::new().min_width(Length::Px(0.0)).text_wrap(false))
}

fn gradient_label(theme: &ArtisanTheme, text: &str) -> Element {
    let (top, bottom) = if theme.colors.mode.is_dark() {
        (
            Oklch::new(0.68, 0.155, 262.0),
            Oklch::new(0.91, 0.065, 244.0),
        )
    } else {
        (
            Oklch::new(0.37, 0.16, 262.0),
            Oklch::new(0.55, 0.145, 250.0),
        )
    };
    let overlay = || Style::new().absolute_at(Some(0.0), Some(0.0), Some(0.0), Some(0.0));
    let mut layers = Container::column().style(Style::new().min_width(Length::Px(0.0)));
    let mut start = 0.0;
    for (end, amount) in [
        (0.30, 0.0),
        (0.40, 0.12),
        (0.50, 0.28),
        (0.60, 0.48),
        (0.70, 0.72),
        (1.0, 1.0),
    ] {
        let color = top.animate_to(bottom, amount).to_reference_text_color();
        let words = label(theme, text).hsl_color(color);
        let mask = Canvas::new()
            .style(overlay())
            .scroll_stable()
            .on_paint(move |bounds| {
                let edge = |t: f32| bounds.h.mul_add(t, bounds.y);
                let bounds = Rect::from_edges(bounds.x, edge(start), bounds.right(), edge(end));
                let clip = DisplayItem::PushClip {
                    bounds,
                    radius: 0.0,
                };
                if start == 0.0 {
                    vec![clip]
                } else {
                    vec![DisplayItem::PopClip, clip]
                }
            })
            .build()
            .aria_hidden()
            .exclude_from_hit_testing();
        layers = layers.child(mask).child(if start == 0.0 {
            words.build()
        } else {
            words
                .style(overlay())
                .build()
                .aria_hidden()
                .exclude_from_hit_testing()
        });
        start = end;
    }
    layers
        .child(
            Canvas::new()
                .style(overlay())
                .scroll_stable()
                .on_paint(|_| vec![DisplayItem::PopClip])
                .build()
                .aria_hidden()
                .exclude_from_hit_testing(),
        )
        .build()
}
