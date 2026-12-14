use aqua_core::{BackgroundPaint, BackgroundStop, GradientColorSpace};
use aqua_ui::{
    AlignItems,
    element::{Container, Element},
    style::{Length, Style},
};
use editor_ui::{
    kit::{Space, Spaced, TextRole},
    theme::ArtisanTheme,
};

pub(crate) fn divider(theme: &ArtisanTheme) -> Element {
    let line = theme.colors.line;
    let rule = |fade_to| {
        Container::new()
            .height(1.0)
            .style(
                Style::new().background_paint(BackgroundPaint::LinearGradient {
                    angle: 90.0,
                    color_space: GradientColorSpace::Oklab,
                    stops: [
                        BackgroundStop {
                            percentage: 0.0,
                            color: line.to_reference_paint(),
                        },
                        BackgroundStop {
                            percentage: 1.0,
                            color: line.fade(fade_to).to_reference_paint(),
                        },
                    ],
                }),
            )
    };
    Container::row()
        .width(Length::Pct(100.0))
        .spaced(Space::S8)
        .style(Style::new().align(AlignItems::CENTER))
        .child(rule(1.0).width(Space::S32.px()).build())
        .child(
            TextRole::Label
                .text(theme, "Unread")
                .style(Style::new().text_wrap(false))
                .build(),
        )
        .child(
            rule(0.0)
                .style(Style::new().flex_grow(1.0).min_width(Length::Px(0.0)))
                .build(),
        )
        .build()
        .debug_selector("unread")
}
