use aqua_core::{BackgroundPaint, BackgroundStop, GradientColorSpace};
use aqua_ui::{
    AlignItems,
    element::{Container, Element},
    style::{Length, Style},
};
use editor_ui::{
    kit::{Space, Spaced, control::link::gradient_label},
    theme::ArtisanTheme,
};

pub(crate) fn divider(theme: &ArtisanTheme) -> Element {
    let rule = |angle| {
        Container::new()
            .height(1.0)
            .style(
                Style::new().background_paint(BackgroundPaint::LinearGradient {
                    angle,
                    color_space: GradientColorSpace::Oklab,
                    stops: [
                        BackgroundStop {
                            percentage: 0.0,
                            color: theme.colors.unread.fade(0.8).to_reference_paint(),
                        },
                        BackgroundStop {
                            percentage: 1.0,
                            color: theme.colors.unread.fade(0.12).to_reference_paint(),
                        },
                    ],
                }),
            )
    };
    Container::row()
        .width(Length::Pct(100.0))
        .spaced(Space::S8)
        .style(Style::new().align(AlignItems::CENTER))
        .child(rule(270.0).width(Space::S32.px()).build())
        .child(gradient_label(theme, "Unread"))
        .child(
            rule(90.0)
                .style(Style::new().flex_grow(1.0).min_width(Length::Px(0.0)))
                .build(),
        )
        .build()
        .debug_selector("unread")
}
