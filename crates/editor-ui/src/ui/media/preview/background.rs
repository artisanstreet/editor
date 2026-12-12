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
    Dark,
    Light,
    Checkerboard,
}

impl Background {
    pub(super) fn layer(self, width: f32, height: f32, x: f32, y: f32) -> Element {
        let layer = Container::new()
            .width(width)
            .height(height)
            .style(Style::new().absolute_at(Some(x), Some(y), None, None));
        let lightness = match self {
            Self::Dark => 0.18,
            Self::Light => 1.0,
            Self::Checkerboard => {
                let tile = if width <= 24.0 && height <= 24.0 {
                    8.0
                } else {
                    24.0
                };
                let source: std::sync::Arc<str> = format!(r##"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" viewBox="0 0 {width} {height}"><defs><pattern id="tiles" width="{tile}" height="{tile}" patternUnits="userSpaceOnUse" viewBox="0 0 2 2"><rect width="2" height="2" fill="#e4e4e4"/><path d="M0 0h1v1H0zM1 1h1v1H1z" fill="#bcbcbc"/></pattern></defs><rect width="100%" height="100%" fill="url(#tiles)"/></svg>"##).into();
                return Canvas::new()
                    .style(
                        Style::new()
                            .absolute_at(Some(x), Some(y), None, None)
                            .width(Length::Px(width))
                            .height(Length::Px(height)),
                    )
                    .on_paint(move |bounds| {
                        vec![aqua_core::DisplayItem::SvgMask {
                            bounds,
                            source: std::sync::Arc::clone(&source),
                            tint: None,
                            opacity: 1.0,
                        }]
                    })
                    .build()
                    .exclude_from_hit_testing();
            }
        };
        layer
            .style(Style::new().background_paint(BackgroundPaint::Solid(
                Oklch::new(lightness, 0.0, 0.0).to_reference_paint(),
            )))
            .build()
            .exclude_from_hit_testing()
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
            (Self::Dark, "background-dark", "Dark background"),
            (Self::Light, "background-light", "Light background"),
            (
                Self::Checkerboard,
                "background-checkerboard",
                "Checkerboard background",
            ),
        ] {
            let change = Rc::clone(emit);
            let ring = if self == choice {
                theme.colors.text
            } else {
                theme.colors.text.with_alpha(0.0)
            };
            let swatch = Container::new()
                .width(18.0)
                .height(18.0)
                .radius(9.0)
                .clip(true)
                .child(choice.layer(18.0, 18.0, 0.0, 0.0))
                .child(
                    Container::new()
                        .width(18.0)
                        .height(18.0)
                        .radius(9.0)
                        .style(Style::new().hsla_border(
                            Insets::uniform(1.0),
                            theme.colors.line.to_reference_paint(),
                            false,
                        ))
                        .build(),
                )
                .build()
                .exclude_from_hit_testing();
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
                    .child(swatch)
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
