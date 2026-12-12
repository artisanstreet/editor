use aqua_core::BackgroundPaint;
use aqua_ui::{
    AlignItems,
    element::{Container, Element},
    style::{Length, Style},
};
use editor_ui::{
    kit::{Divider, Space, Spaced, TextRole},
    theme::ArtisanTheme,
};

fn dot(theme: &ArtisanTheme) -> Element {
    let diameter = Space::S6.px();
    Container::new()
        .width(diameter)
        .height(diameter)
        .radius(diameter / 2.0)
        .style(
            Style::new()
                .flex_shrink(0.0)
                .background_paint(BackgroundPaint::Solid(
                    theme.colors.unread.fade(0.7).to_reference_paint(),
                )),
        )
        .build()
}

pub(crate) fn divider(theme: &ArtisanTheme) -> Element {
    Container::row()
        .width(Length::Pct(100.0))
        .spaced(Space::S8)
        .style(Style::new().align(AlignItems::CENTER))
        .child(dot(theme))
        .child(
            TextRole::Caption
                .text(theme, "Unread")
                .hsl_color(theme.colors.text_muted.to_reference_text_color())
                .style(Style::new().text_wrap(false))
                .build(),
        )
        .child(
            Container::new()
                .height(1.0)
                .style(
                    Divider::guide(theme)
                        .flex_grow(1.0)
                        .min_width(Length::Px(0.0)),
                )
                .build(),
        )
        .build()
        .debug_selector("unread")
}
