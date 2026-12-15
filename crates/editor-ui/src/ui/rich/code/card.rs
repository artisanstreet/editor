use crate::ui::kit::{Space, Spaced, Surface};
use crate::ui::theme::ArtisanTheme;
use aqua_ui::AlignItems;
use aqua_ui::element::{Element, ui};
use aqua_ui::style::{Length, Style};

#[derive(Clone, Copy)]
pub(crate) enum CopyPlacement {
    TopRight,
    CenterRight,
}

fn copy_slot(action: Element, placement: CopyPlacement) -> Element {
    let align = match placement {
        CopyPlacement::TopRight => AlignItems::START,
        CopyPlacement::CenterRight => AlignItems::CENTER,
    };
    ui::Container::row()
        .style(Style::new().flex_shrink(0.0).align(align))
        .child(action)
        .build()
}

pub(crate) fn render(
    theme: &ArtisanTheme,
    content: Element,
    copy: Option<(Element, CopyPlacement)>,
) -> Element {
    let body = ui::Container::new()
        .style(
            Style::new()
                .flex_grow(1.0)
                .flex_shrink(1.0)
                .min_width(Length::Px(0.0))
                .hsl_text_color(theme.colors.text.to_reference_text_color()),
        )
        .child(content)
        .build();
    let row = ui::Container::row()
        .spaced(Space::S8)
        .width(Length::Pct(100.0))
        .style(Style::new().min_width(Length::Px(0.0)));
    let row = match copy {
        Some((action, placement)) => row.child(body).child(copy_slot(action, placement)),
        None => row.child(body),
    };
    Surface::Code.build(theme, vec![row.build()]).style(
        Style::new()
            .width(Length::Pct(100.0))
            .min_width(Length::Px(0.0)),
    )
}
