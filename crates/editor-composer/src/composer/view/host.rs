use super::{ComposerAction, Dispatch, HOST_MENU_WIDTH, HOST_TAB_WIDTH, MENU_VIEWPORT_MARGIN};
use crate::composer::{
    controller::{Composer, ComposerTarget},
    hosts::HostChoice,
    picker::Menu,
};
use aqua_ui::{
    element::{Container, Element, Scroll},
    style::{Length, Style},
};
use editor_assets::AssetId;
use editor_core::HostId;
use editor_ui::{
    kit::{IconSize, Lead, Picker, Row, RowItem, Surface, Trigger, TriggerSize},
    theme::ArtisanTheme,
};
use std::rc::Rc;

const HOST_SURFACE: Surface = Surface::Picker(Picker::Sheet);

pub(super) fn minimum_height(theme: &ArtisanTheme) -> f32 {
    2.0 * (Row::MenuItem.height(theme) + HOST_SURFACE.padding_px())
}

pub fn host_menu(
    theme: &ArtisanTheme,
    hosts: &[HostChoice],
    selected: &HostId,
    viewport: aqua_core::Size,
    offset: aqua_core::Point,
    dispatch: &Dispatch,
) -> Element {
    let surface = HOST_SURFACE;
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
        .leading(IconSize::Md.glyph(host.glyph(), muted))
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
    let height = super::visible_rows(theme, 2.0f32.mul_add(-surface.padding_px(), viewport.h));
    let scroll = Scroll::new()
        .layout("column")
        .offset(offset)
        .style(Style::new().max_height(Length::Px(height)))
        .child(list.build())
        .build()
        .with_key(super::HOST_SCROLL);
    let width = HOST_MENU_WIDTH.min((viewport.w - MENU_VIEWPORT_MARGIN).max(0.0));
    surface
        .build(theme, vec![scroll])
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
    let choice = hosts.iter().find(|choice| &choice.id == host)?;
    let name = choice.name.clone();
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
                        choice.glyph(),
                        theme.colors.text_muted.to_reference_paint(),
                    )))
                    .open(open)
                    .on_activate(move || dispatch(ComposerAction::ToggleHost))
                    .build(),
            )
            .build(),
    )
}
