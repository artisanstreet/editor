use super::{ComposerAction, Dispatch, HOST_MENU_WIDTH, HOST_TAB_WIDTH, MENU_VIEWPORT_MARGIN};
use crate::composer::{
    controller::{Composer, ComposerTarget},
    hosts::HostChoice,
    picker::Menu,
};
use aqua_ui::{
    element::{Container, Element},
    style::{Length, Style},
};
use editor_assets::AssetId;
use editor_core::HostId;
use editor_ui::{
    kit::{IconSize, Lead, Picker, Row, RowItem, Surface, Trigger, TriggerSize},
    theme::ArtisanTheme,
};
use std::rc::Rc;

pub fn host_menu(
    theme: &ArtisanTheme,
    hosts: &[HostChoice],
    selected: &HostId,
    viewport: aqua_core::Size,
    dispatch: &Dispatch,
) -> Element {
    let surface = Surface::Picker(Picker::Sheet);
    let muted = theme.colors.text_muted.to_reference_paint();
    let rows = hosts.iter().map(|host| {
        let chosen = &host.id == selected;
        let dispatch = Rc::clone(dispatch);
        let id = host.id.clone();
        let mut item = RowItem::new(
            format!("composer-host-{}", host.id),
            *theme,
            Row::MenuItem,
            surface,
            host.name.clone(),
        )
        .leading(IconSize::Md.glyph(AssetId::TABLER_DEVICE_LAPTOP, muted))
        .on_activate(move || dispatch(ComposerAction::ChooseHost(id.clone())));
        if let Some(detail) = host.reach.detail() {
            item = item.detail(detail);
        }
        if chosen {
            item = item.trailing(IconSize::Md.glyph(AssetId::TABLER_CHECK, muted));
        }
        item.build().aria_selected(chosen)
    });
    let list = Container::column()
        .width(Length::Pct(100.0))
        .style(Style::new().min_width(Length::Pct(0.0)))
        .children(rows);
    let width = HOST_MENU_WIDTH.min((viewport.w - MENU_VIEWPORT_MARGIN).max(0.0));
    surface
        .build(theme, vec![list.build()])
        .style(
            Style::new()
                .width(Length::Px(width))
                .min_width(Length::Px(width))
                .max_width(Length::Px(width))
                .flex_shrink(0.0),
        )
        .with_key("composer-host-menu")
}

pub(crate) fn host_tab(
    theme: &ArtisanTheme,
    controller: &Composer,
    hosts: &[HostChoice],
    dispatch: Dispatch,
) -> Option<Element> {
    let ComposerTarget::NewThread { host, .. } = &controller.target else {
        return None;
    };
    if hosts.len() < 2 {
        return None;
    }
    let name = hosts.iter().find(|choice| &choice.id == host)?.name.clone();
    let open = controller.picker.menu == Some(Menu::Host);
    Some(
        Container::new()
            .style(
                Style::new()
                    .min_width(Length::Pct(0.0))
                    .max_width(Length::Px(HOST_TAB_WIDTH)),
            )
            .child(
                Trigger::new("composer-host", *theme, TriggerSize::Sm, name)
                    .lead(Lead::Avatar(IconSize::Md.glyph(
                        AssetId::TABLER_DEVICE_LAPTOP,
                        theme.colors.text_muted.to_reference_paint(),
                    )))
                    .open(open)
                    .on_activate(move || dispatch(ComposerAction::ToggleHost))
                    .build(),
            )
            .build(),
    )
}
