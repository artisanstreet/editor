use aqua_core::{BackgroundPaint, BackgroundStop, GradientColorSpace};
use aqua_ui::{
    AlignItems,
    element::{Container, Element},
    style::{Length, Style},
};
use editor_ui::{
    chrome::card::{POLAR_BLUE, POLAR_HAZE, POLAR_NAVY, POLAR_SKY},
    kit::{Space, Spaced, control::link::gradient_label},
    theme::{ArtisanTheme, Oklch},
};

pub(crate) fn divider(theme: &ArtisanTheme) -> Element {
    let (ink, outer) = if theme.colors.mode.is_dark() {
        (POLAR_SKY.animate_to(POLAR_HAZE, 0.28), POLAR_NAVY)
    } else {
        (POLAR_BLUE, POLAR_SKY)
    };
    let rule = |start: Oklch, end: Oklch| {
        Container::new()
            .height(1.0)
            .style(
                Style::new().background_paint(BackgroundPaint::LinearGradient {
                    angle: 90.0,
                    color_space: GradientColorSpace::Oklab,
                    stops: [
                        BackgroundStop {
                            percentage: 0.0,
                            color: start.to_reference_paint(),
                        },
                        BackgroundStop {
                            percentage: 1.0,
                            color: end.to_reference_paint(),
                        },
                    ],
                }),
            )
    };
    Container::row()
        .width(Length::Pct(100.0))
        .spaced(Space::S8)
        .style(Style::new().align(AlignItems::CENTER))
        .child(rule(outer, ink).width(Space::S32.px()).build())
        .child(gradient_label(theme, "Unread"))
        .child(
            rule(ink, outer.fade(0.0))
                .style(Style::new().flex_grow(1.0).min_width(Length::Px(0.0)))
                .build(),
        )
        .build()
        .debug_selector("unread")
}
