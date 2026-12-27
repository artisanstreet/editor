#![expect(
    clippy::disallowed_methods,
    reason = "the Settings rail follows the carved prototype's geometry, which has no kit tokens"
)]

use editor_ui::kit::bare_button;
use std::rc::Rc;

use aqua_core::Role;
use aqua_ui::{
    AlignItems,
    element::{Container, Element, Scroll},
    style::{Length, Style},
};
use artisan_api::{InstallState, SignInState};
use editor_core::{HostData, SettingsPage, SettingsSection};
use editor_ui::{
    carved::{
        Carve, RADIUS_MD, Type,
        glyph::{Icon, glyph},
        lamp::Lamp,
    },
    engine::engine_icon,
    kit::{Hover, IconSize, live},
    theme::ArtisanTheme,
};

const ITEM: f32 = 36.0;
const ITEM_GAP: f32 = 2.0;
const GROUP_GAP: f32 = 36.0;
const INSET: f32 = 16.0;
const LABEL: Type = Type::sans(14.4, 20.0, 400);

const TOOLS: &[(SettingsPage, Icon)] = &[
    (SettingsPage::General, Icon::Gear),
    (SettingsPage::Account, Icon::User),
    (SettingsPage::About, Icon::Info),
    (SettingsPage::Hosts, Icon::Laptop),
    (SettingsPage::RemoteDesktops, Icon::Terminal),
    (SettingsPage::Experiments, Icon::Terminal),
    (SettingsPage::Daemon, Icon::Messages),
    (SettingsPage::DaemonModels, Icon::Tool),
    (SettingsPage::DaemonActivity, Icon::FileText),
    (SettingsPage::Threads, Icon::Messages),
    (SettingsPage::GlobalPrompt, Icon::FileText),
    (SettingsPage::Memory, Icon::Brain),
    #[cfg(not(target_arch = "wasm32"))]
    (SettingsPage::Speech, Icon::Microphone),
    (
        SettingsPage::Section(SettingsSection::McpServers),
        Icon::Plug,
    ),
    (SettingsPage::Section(SettingsSection::Skills), Icon::Tool),
    (SettingsPage::Section(SettingsSection::Browser), Icon::World),
];

fn highlighted(page: SettingsPage, current: Option<SettingsPage>) -> bool {
    current.is_some_and(|current| {
        page == current || (matches!(current, SettingsPage::Section(_)) && page == current.parent())
    })
}

struct Entry {
    page: SettingsPage,
    mark: Element,
    needs_sign_in: bool,
}

fn entry(
    theme: &ArtisanTheme,
    item: Entry,
    current: Option<SettingsPage>,
    emit: &Rc<dyn Fn(SettingsPage)>,
) -> Element {
    let carve = Carve::of(theme);
    let page = item.page;
    let selected = highlighted(page, current);
    let action = Rc::clone(emit);
    let selector = format!(
        "sidebar-settings-{}",
        page.label().to_lowercase().replace(' ', "-")
    );
    let words = LABEL
        .text(theme, carve.ink, page.label().to_owned())
        .wrap(false)
        .style(Style::new().flex_grow(1.0).min_width(Length::Px(0.0)))
        .build();
    let mut button = bare_button()
        .width(Length::Pct(100.0))
        .height(ITEM)
        .gap(10.0)
        .radius(RADIUS_MD)
        .style(
            Style::new()
                .align(AlignItems::CENTER)
                .padding_insets(aqua_core::Insets {
                    left: 10.0,
                    right: 10.0,
                    top: 0.0,
                    bottom: 0.0,
                }),
        )
        .child(live::layer(Hover::Neutral, theme, RADIUS_MD, false))
        .child(item.mark)
        .child(words);
    if item.needs_sign_in {
        button = button.child(
            Container::new()
                .width(7.0)
                .height(7.0)
                .style(
                    Style::new()
                        .radius(Length::Px(3.5))
                        .background(carve.warn.to_paint())
                        .flex_shrink(0.0),
                )
                .build(),
        );
    }
    let row = live::track(
        button
            .on_activate(move || action(page))
            .build()
            .with_key(selector.clone())
            .role(Role::Button)
            .aria_label(page.label())
            .cursor(aqua_core::CursorIcon::Pointer)
            .focus_visible_style(editor_ui::kit::control::inset_focus(theme)),
    )
    .debug_selector(selector)
    .aria_selected(selected);
    Container::new()
        .width(Length::Pct(100.0))
        .child(row)
        .children(selected.then(|| Lamp::Left.layer(theme, -INSET, ITEM / 2.0, page.label())))
        .build()
}

fn needs_sign_in(host: &HostData, status: &artisan_api::EngineStatus) -> bool {
    let key = status.engine.enabled_setting();
    let enabled = artisan_api::switch_decl(key).switch(host.setting(key)).on();
    enabled
        && matches!(status.install, InstallState::Installed { .. })
        && matches!(
            status.sign_in,
            SignInState::SignedOut | SignInState::Failed { .. }
        )
}

pub fn build(
    host: Option<&HostData>,
    current: Option<SettingsPage>,
    theme: &ArtisanTheme,
    emit: &Rc<dyn Fn(SettingsPage)>,
) -> Element {
    let carve = Carve::of(theme);
    let engines: Vec<_> = host
        .into_iter()
        .flat_map(|host| host.engines.values().map(move |status| (host, status)))
        .map(|(host, status)| Entry {
            page: SettingsPage::Engine(status.engine),
            mark: IconSize::Md.glyph(
                engine_icon(theme, status.engine),
                carve.ink.to_reference_paint(),
            ),
            needs_sign_in: needs_sign_in(host, status),
        })
        .collect();
    let group = |entries: Vec<Entry>| {
        entries
            .into_iter()
            .fold(
                Container::column()
                    .width(Length::Pct(100.0))
                    .style(Style::new().gap(ITEM_GAP)),
                |column, item| column.child(entry(theme, item, current, emit)),
            )
            .build()
    };
    let daemon = host.is_some_and(|host| host.switch(editor_core::HostSwitch::Daemon));
    let tools = TOOLS
        .iter()
        .filter(|(page, _)| page.available(daemon))
        .filter(|(page, _)| {
            (*page != SettingsPage::Hosts
                || host.is_none_or(|host| host.id != editor_core::HostId::local()))
                && (*page != SettingsPage::RemoteDesktops || !cfg!(target_arch = "wasm32"))
        })
        .map(|&(page, icon)| Entry {
            page,
            mark: glyph(icon, 16.0, carve.ink_dim),
            needs_sign_in: false,
        })
        .collect();
    let rail = Container::column()
        .width(Length::Pct(100.0))
        .style(
            Style::new()
                .flex_shrink(0.0)
                .gap(GROUP_GAP)
                .padding_insets(aqua_core::Insets {
                    left: INSET,
                    right: 4.0,
                    top: 0.0,
                    bottom: 0.0,
                }),
        )
        .child(group(tools))
        .children((!engines.is_empty()).then(|| group(engines)))
        .build();
    Scroll::new()
        .preserve_offset(true)
        .width(Length::Pct(100.0))
        .height(Length::Pct(100.0))
        .style(Style::new().column())
        .child(rail)
        .build()
        .with_key("settings-dialog-nav")
}
