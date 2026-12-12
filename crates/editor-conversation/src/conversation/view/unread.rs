use aqua_ui::{
    AlignItems,
    element::{Container, Element},
    style::{Length, Style},
};
use editor_ui::{
    kit::{Divider, Space, Spaced, TextRole},
    theme::ArtisanTheme,
};

pub(crate) fn divider(theme: &ArtisanTheme) -> Element {
    let rule = || Container::new().height(1.0).style(Divider::guide(theme));
    Container::row()
        .width(Length::Pct(100.0))
        .spaced(Space::S8)
        .style(Style::new().align(AlignItems::CENTER))
        .child(rule().width(Space::S32.px()).build())
        .child(
            TextRole::Caption
                .text(theme, "Unread")
                .hsl_color(theme.colors.text_muted.to_reference_text_color())
                .style(Style::new().text_wrap(false))
                .build(),
        )
        .child(
            rule()
                .style(Style::new().flex_grow(1.0).min_width(Length::Px(0.0)))
                .build(),
        )
        .build()
        .debug_selector("unread")
}
