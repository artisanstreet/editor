use crate::conversation::content::SourceField;
use aqua_ui::AlignItems;
use aqua_ui::element::{Container, Element};
use aqua_ui::style::{Length, Style};
use artisan_api::{Item, ItemKind, NoticeKind, TextContent};
use editor_assets::AssetId;
use editor_ui::kit::{IconSize, Space, Spaced, TextRole};
use editor_ui::theme::ArtisanTheme;

pub(crate) fn render<E>(
    item: &Item,
    theme: &ArtisanTheme,
    source: impl FnOnce(SourceField) -> Result<Element, E>,
) -> Result<Option<Element>, E> {
    let ItemKind::Notice { kind, text } = &item.kind else {
        return Ok(None);
    };
    if !matches!(kind, NoticeKind::Info) {
        unreachable!(
            "invariant: only generic information belongs in work history, item {}",
            item.id
        )
    }
    let muted = theme.colors.text_muted.to_reference_text_color();
    let content = match text {
        TextContent::Inline(text) => super::wrapped(
            TextRole::Label
                .text(theme, text.to_owned())
                .hsl_color(muted),
        ),
        TextContent::Stored(_) => source(SourceField::Notice)?,
    };
    Ok(Some(
        Container::row()
            .spaced(Space::S4)
            .style(
                Style::new()
                    .min_width(Length::Pct(0.0))
                    .align(AlignItems::CENTER),
            )
            .child(IconSize::Md.glyph(
                AssetId::TABLER_INFO_CIRCLE,
                theme.colors.text_muted.to_reference_paint(),
            ))
            .child(content)
            .build(),
    ))
}
