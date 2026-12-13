use super::super::work;
use super::RowFactory;
use crate::conversation::fold::{self, Row, Slot};
use artisan_api::ItemKind;
use editor_ui::kit::{Space, Spaced};
use editor_ui::theme::ArtisanTheme;

pub(super) fn truncate(
    text: String,
    color: aqua::style::HslTextColor,
    mono: bool,
    theme: &ArtisanTheme,
) -> aqua_ui::element::Element {
    use aqua_text::overflow::OverflowMode;
    use aqua_ui::style::{Length, Style};
    let role = work::line_role(mono);
    role.text(theme, text)
        .hsl_color(color)
        .overflow(OverflowMode::EndEllipsis)
        .style(
            Style::new()
                .min_width(Length::Pct(0.0))
                .flex_grow(1.0)
                .max_height(Length::Px(role.line_px(theme))),
        )
        .build()
}

pub(super) fn media_width(reading: f32, slot: Slot, lists: usize) -> f32 {
    use editor_ui::chat_bubble::{ChatBubbleSegment, SURFACE};
    let width = match (slot.is_bubble(), slot.is_card()) {
        (true, _) => 2.0f32.mul_add(
            -SURFACE.padding_px(),
            reading.min(ChatBubbleSegment::MAX_WIDTH),
        ),
        (false, true) => reading - super::super::CHAIN_INDENT.px(),
        (false, false) => reading,
    };
    #[expect(
        clippy::cast_precision_loss,
        reason = "list nesting depth is a handful of levels"
    )]
    let lists = lists as f32;
    lists.mul_add(-editor_ui::markdown::LIST_INDENT, width)
}

#[expect(
    clippy::too_many_arguments,
    reason = "a bubble segment needs its content, place in the message, attachments, item, arrival and theme together"
)]
pub(super) fn user_bubble(
    content: aqua_ui::element::Element,
    index: usize,
    count: usize,
    empty: bool,
    attachments: Option<aqua_ui::element::Element>,
    item: &artisan_api::Item,
    arrival: Option<editor_ui::chat_bubble::MessageArrival>,
    theme: &ArtisanTheme,
) -> aqua_ui::element::Element {
    use aqua_ui::element::Container;
    use aqua_ui::style::{Length, Style};
    use editor_ui::chat_bubble::{ChatBubbleSegment, SegmentPosition};
    let mut root = Container::column()
        .width(Length::Pct(100.0))
        .spaced(Space::S8)
        .style(Style::new().align(aqua_ui::AlignItems::END));
    if let Some(origin) = bubble_origin(item).filter(|_| index == 0) {
        root = root.child(
            editor_ui::kit::TextRole::Caption
                .text(theme, origin)
                .hsl_color(theme.colors.text_muted.to_reference_text_color())
                .build(),
        );
    }
    if empty {
        return root.children(attachments).build();
    }
    let badge = match &item.kind {
        ItemKind::UserMessage {
            sender: Some(sender),
            ..
        } if index == 0 => Some(sender_badge(theme, sender.engine)),
        ItemKind::UserMessage { steer: true, .. } if index == 0 => Some(steer_badge(theme)),
        ItemKind::UserMessage { .. }
        | ItemKind::AssistantMessage { .. }
        | ItemKind::Tool { .. }
        | ItemKind::Agent { .. }
        | ItemKind::Question { .. }
        | ItemKind::Plan { .. }
        | ItemKind::Image { .. }
        | ItemKind::Compaction { .. }
        | ItemKind::Notice { .. }
        | ItemKind::Error { .. } => None,
    };
    if badge.is_some() || attachments.is_some() {
        let header = Container::row()
            .spaced(Space::S8)
            .style(
                Style::new()
                    .max_width(Length::Px(ChatBubbleSegment::MAX_WIDTH))
                    .align(aqua_ui::AlignItems::CENTER)
                    .justify(aqua_ui::JustifyContent::END)
                    .wrap(true),
            )
            .children(badge)
            .children(attachments)
            .build();
        root = root.child(header);
    }
    let position = SegmentPosition::for_index(index, count);
    let bubble = ChatBubbleSegment::new(*theme, position, content)
        .message()
        .arrival(arrival);
    root.child(bubble.build()).build()
}

pub(crate) fn message_lip(
    theme: &ArtisanTheme,
    icon: editor_assets::AssetId,
    label: &str,
) -> aqua_ui::element::Element {
    message_badge(theme, icon, theme.colors.text_muted, label)
}

fn message_badge(
    theme: &ArtisanTheme,
    icon: editor_assets::AssetId,
    tint: editor_ui::theme::Oklch,
    label: &str,
) -> aqua_ui::element::Element {
    use aqua_ui::element::Container;
    use aqua_ui::style::Style;
    use editor_ui::kit::{IconSize, TextRole};

    Container::row()
        .spaced(Space::S6)
        .style(Style::new().align(aqua_ui::AlignItems::CENTER))
        .child(IconSize::Sm.glyph(icon, tint.to_reference_paint()))
        .child(TextRole::Caption.text(theme, label.to_owned()).build())
        .build()
}

fn sender_badge(theme: &ArtisanTheme, engine: artisan_api::EngineId) -> aqua_ui::element::Element {
    use artisan_api::EngineId;
    use editor_assets::AssetId;

    let (icon, tint) = match engine {
        EngineId::Codex => (AssetId::SVGL_OPENAI, theme.colors.text),
        EngineId::OpenCode => (AssetId::BRANDS_OPENCODE_FOREGROUND, theme.colors.text),
        EngineId::Claude | EngineId::Antigravity => (
            editor_ui::engine::engine_icon(theme, engine),
            theme.colors.text_muted,
        ),
    };
    message_badge(
        theme,
        icon,
        tint,
        &format!("Sent by {}", engine.display_name()),
    )
}

fn steer_badge(theme: &ArtisanTheme) -> aqua_ui::element::Element {
    editor_ui::kit::IconSize::Sm
        .glyph(
            editor_assets::AssetId::TABLER_ARROW_BACK_UP,
            theme.colors.text_muted.to_reference_paint(),
        )
        .role(aqua_core::Role::Image)
        .aria_label("Steered")
}

fn bubble_origin(item: &artisan_api::Item) -> Option<String> {
    let ItemKind::UserMessage {
        sender: Some(sender),
        ..
    } = &item.kind
    else {
        return None;
    };
    let machine = sender.machine.as_ref()?;
    Some(match &sender.title {
        Some(title) => format!("From \u{201c}{title}\u{201d} on {}", machine.label),
        None => format!("From an agent on {}", machine.label),
    })
}

pub(crate) fn message_author(
    row: &Row,
    item: Option<&artisan_api::Item>,
    author: Option<artisan_api::EngineId>,
) -> Option<&'static str> {
    match (row, item.map(|item| &item.kind)) {
        (
            Row::Text {
                slot: Slot::Text(fold::TextSection::User),
                block: 0,
                ..
            },
            Some(ItemKind::UserMessage { sender, .. }),
        ) => Some(
            sender
                .as_ref()
                .map_or("You", |sender| sender.engine.display_name()),
        ),
        (
            Row::Text {
                slot: Slot::Prose,
                block: 0,
                ..
            },
            Some(ItemKind::AssistantMessage { .. }),
        ) => Some(author.map_or("Assistant", artisan_api::EngineId::display_name)),
        _ => None,
    }
}

pub(super) fn authored(
    element: aqua_ui::element::Element,
    author: &str,
) -> aqua_ui::element::Element {
    aqua_ui::element::Container::new()
        .width(aqua_ui::style::Length::Pct(100.0))
        .child(element)
        .build()
        .role(aqua_core::Role::Group)
        .aria_label(author)
}

impl RowFactory {
    pub(super) fn bubble_arrival(
        &self,
        owner: &super::super::row_cache::RowOwner,
        arrived: Option<web_time::Instant>,
    ) -> Option<editor_ui::chat_bubble::MessageArrival> {
        owner
            .motion
            .borrow_mut()
            .outgoing_message(arrived, self.instant_reveal(), self.now)
    }
}
