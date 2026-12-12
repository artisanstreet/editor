use super::Action;
use crate::ui::theme::{ArtisanTheme, Oklch};
use aqua_core::{BackgroundPaint, Insets, Role};
use aqua_ui::{
    element::{Button, Canvas, Container, Element},
    style::{Length, Style},
};
use std::rc::Rc;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Background {
    Transparent,
    Dark,
    Light,
}

impl Background {
    pub(super) fn paint(self) -> Option<BackgroundPaint> {
        let lightness = match self {
            Self::Transparent => return None,
            Self::Dark => 0.18,
            Self::Light => 1.0,
        };
        Some(BackgroundPaint::Solid(
            Oklch::new(lightness, 0.0, 0.0).to_reference_paint(),
        ))
    }

    fn swatch(self, theme: &ArtisanTheme) -> Element {
        let Some(paint) = self.paint() else {
            let tint = theme.colors.text_muted.to_reference_paint();
            return Canvas::new()
                .width(18.0)
                .height(18.0)
                .on_paint(move |bounds| {
                    vec![aqua_core::DisplayItem::SvgMask {
                        bounds,
                        source: r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="none" stroke="black" stroke-width="1.4"><circle cx="9" cy="9" r="8"/><path d="M3.35 14.65 14.65 3.35"/></svg>"#.into(),
                        tint: Some(tint),
                        opacity: 1.0,
                    }]
                })
                .build();
        };
        Container::new()
            .width(18.0)
            .height(18.0)
            .radius(9.0)
            .style(Style::new().background_paint(paint).hsla_border(
                Insets::uniform(1.0),
                theme.colors.line.to_reference_paint(),
                false,
            ))
            .build()
    }

    pub(super) fn controls(
        self,
        theme: &ArtisanTheme,
        width: f32,
        emit: &Rc<dyn Fn(Action)>,
    ) -> Element {
        let mut strip = Container::row().style(
            Style::new()
                .radius(Length::Px(20.0))
                .padding(Length::Px(3.0))
                .background_paint(BackgroundPaint::Solid(
                    theme.colors.surface.to_reference_paint(),
                ))
                .hsla_border(
                    Insets::uniform(1.0),
                    theme.colors.line.to_reference_paint(),
                    false,
                ),
        );
        for (choice, key, label) in [
            (
                Self::Transparent,
                "background-transparent",
                "Transparent background",
            ),
            (Self::Dark, "background-dark", "Dark background"),
            (Self::Light, "background-light", "Light background"),
        ] {
            let change = Rc::clone(emit);
            let ring = if self == choice {
                theme.colors.text
            } else {
                theme.colors.text.with_alpha(0.0)
            };
            strip = strip.child(
                Button::builder()
                    .width(30.0)
                    .height(30.0)
                    .radius(15.0)
                    .style(
                        Style::new()
                            .align(aqua_ui::AlignItems::CENTER)
                            .justify(aqua_ui::JustifyContent::CENTER)
                            .hsla_border(Insets::uniform(1.5), ring.to_reference_paint(), false),
                    )
                    .child(choice.swatch(theme).exclude_from_hit_testing())
                    .on_activate(move || change(Action::Background(choice)))
                    .build()
                    .with_key(key)
                    .role(Role::RadioButton)
                    .aria_label(label)
                    .aria_checked(self == choice)
                    .focusable(true)
                    .focus_visible_style(Style::new().hsla_border(
                        Insets::uniform(2.0),
                        theme.colors.ring.to_reference_paint(),
                        false,
                    ))
                    .cursor(aqua_core::CursorIcon::Pointer),
            );
        }
        strip
            .style(Style::new().absolute_at(
                Some((width - 96.0).max(0.0) / 2.0),
                Some(8.0),
                None,
                None,
            ))
            .build()
            .role(Role::RadioGroup)
            .aria_label("Image background")
    }
}
