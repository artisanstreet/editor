use super::{ComposerAction, Dispatch};
use aqua_core::Modifiers;
use aqua_ui::{
    element::{Container, Element, Scroll},
    style::{Length, Style},
    tree::{ActionEvent, ActivationSource},
};
use artisan_api::QueuedMessage;
use editor_assets::AssetId;
use editor_ui::{
    form::Form,
    kit::{Finish, IconButton, IconButtonSize, IconSize, Row, RowItem, Space, Spaced, Surface},
    theme::ArtisanTheme,
};
use std::rc::Rc;

const ROWS_SHOWN: f32 = 4.5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Pace {
    AfterTurn,
    Paused,
}

pub(super) fn shifted(event: &ActionEvent) -> bool {
    match &event.source {
        Some(ActivationSource::Pointer { modifiers, .. }) => modifiers.contains(Modifiers::SHIFT),
        Some(ActivationSource::Keyboard(key)) => key.modifiers.contains(Modifiers::SHIFT),
        Some(ActivationSource::Touch { .. }) | None => false,
    }
}

#[must_use]
pub fn by_touch(theme: &ArtisanTheme) -> bool {
    cfg!(target_os = "ios") || theme.form == Form::Narrow
}

pub(super) fn button(theme: &ArtisanTheme, dispatch: Dispatch) -> Element {
    IconButton::new(
        "composer-queue",
        *theme,
        AssetId::ARTISAN_CLOCK,
        "Queue message",
        IconButtonSize::Md,
        Finish::Plain,
    )
    .on_activate(move |_| dispatch(ComposerAction::Queue))
    .build()
}

fn title(message: &QueuedMessage) -> String {
    let images = match message.images {
        0 => return message.preview.clone(),
        1 => "1 image".to_owned(),
        count => format!("{count} images"),
    };
    if message.preview.is_empty() {
        images
    } else {
        format!("{} ({images})", message.preview)
    }
}

fn row(
    theme: &ArtisanTheme,
    message: &QueuedMessage,
    editable: bool,
    dispatch: &Dispatch,
) -> Element {
    let id = &message.id;
    let action = |name: &str, icon: AssetId, label: &str, disabled: bool, action| {
        let dispatch = Rc::clone(dispatch);
        IconButton::new(
            format!("composer-queued-{name}-{id}"),
            *theme,
            icon,
            label,
            IconButtonSize::Sm,
            Finish::Plain,
        )
        .muted()
        .disabled(disabled)
        .on_activate(move |_| dispatch(ComposerAction::clone(&action)))
        .build()
    };
    RowItem::new(
        format!("composer-queued-{id}"),
        *theme,
        Row::Key,
        Surface::Composer,
        title(message),
    )
    .leading(IconSize::Md.glyph(
        AssetId::ARTISAN_CLOCK,
        theme.colors.text_muted.to_reference_paint(),
    ))
    .trailing(
        Container::row()
            .spaced(Space::S4)
            .child(action(
                "send",
                AssetId::TABLER_ARROW_UP,
                "Send now",
                false,
                ComposerAction::SendQueued(id.clone()),
            ))
            .child(action(
                "edit",
                AssetId::TABLER_PENCIL,
                "Edit queued message",
                !editable,
                ComposerAction::EditQueued(id.clone()),
            ))
            .child(action(
                "remove",
                AssetId::TABLER_X,
                "Remove queued message",
                false,
                ComposerAction::RemoveQueued(id.clone()),
            ))
            .build(),
    )
    .build()
}

pub(super) fn queue(
    theme: &ArtisanTheme,
    messages: &[QueuedMessage],
    pace: Pace,
    editable: bool,
    dispatch: &Dispatch,
) -> Option<Element> {
    if messages.is_empty() {
        return None;
    }
    let heading = match pace {
        Pace::AfterTurn => "Queued, sent one at a time as each turn ends",
        Pace::Paused => "Queue paused until the next turn ends",
    };
    let rows = Container::column()
        .width(Length::Pct(100.0))
        .children(
            messages
                .iter()
                .map(|message| row(theme, message, editable, dispatch)),
        )
        .build();
    let list = Container::column()
        .style(
            Style::new()
                .width(Length::Px(0.0))
                .min_width(Length::Px(0.0))
                .flex_grow(1.0),
        )
        .child(
            RowItem::new(
                "composer-queue-heading",
                *theme,
                Row::Heading,
                Surface::Composer,
                heading,
            )
            .build(),
        )
        .child(
            Scroll::new()
                .width(Length::Pct(100.0))
                .style(Style::new().max_height(Length::Px(Row::Key.height(theme) * ROWS_SHOWN)))
                .child(rows)
                .build()
                .with_key("composer-queue-rows"),
        )
        .child(Container::new().height(Space::S8.px()).build())
        .build();
    Some(
        Container::row()
            .width(Length::Pct(100.0))
            .child(list)
            .build()
            .with_key("composer-queued")
            .role(aqua_core::Role::Group)
            .aria_label("Queued messages"),
    )
}
