use super::controller::Sidebar;
use super::geometry::{Entry, ThreadLayout};
use super::list::{Lists, RowData};
use super::view::ViewAction;
use aqua_ui::element::{Container, Element};
use editor_core::{Core, HostData, Outage};
use editor_ui::kit::{RowItem, Space, Spaced};
use editor_ui::theme::ArtisanTheme;
use std::rc::Rc;

const GLIMPSE: usize = 3;
const GREYED: f32 = 0.23;

#[must_use]
fn glimpse(lists: &Lists, least: usize) -> Vec<RowData> {
    let mut rows = lists.inbox.clone();
    let wanted = least.saturating_sub(rows.len());
    rows.extend(
        lists
            .history
            .iter()
            .flat_map(|group| group.rows.iter())
            .take(wanted)
            .cloned(),
    );
    rows
}

#[must_use]
pub fn greyed(theme: &ArtisanTheme) -> ArtisanTheme {
    let mut theme = *theme;
    let grey = theme
        .colors
        .text_muted
        .animate_to(theme.colors.frame, GREYED);
    theme.colors.text = grey;
    theme.colors.text_muted = grey;
    theme.colors.link = grey;
    theme.colors.link_gradient = [grey; 2];
    theme
}

#[must_use]
pub fn offline_line(host: &HostData) -> String {
    let name = &host.name;
    match host.outage() {
        Some(Outage::Unauthorized) => format!("{name} needs pairing again"),
        Some(Outage::Incompatible(_)) => format!("{name} needs an update"),
        Some(
            Outage::WslHung { .. }
            | Outage::WslStopped { .. }
            | Outage::ForgeStopped { .. }
            | Outage::ForgeStalled,
        ) => format!("{name} is unavailable"),
        Some(Outage::MachineOffline { .. }) | None => format!("{name} is offline"),
    }
}

#[must_use]
pub fn offline(host: &HostData) -> bool {
    host.outage().is_some()
}

#[must_use]
pub fn others(
    sidebar: &Sidebar,
    core: &Core,
    theme: &ArtisanTheme,
    reduced: bool,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Vec<Element> {
    let current = sidebar.host_data(core).map(|host| host.id.clone());
    let now = core.clock().timestamp();
    core.hosts()
        .map(|(_, host)| host)
        .filter(|host| Some(&host.id) != current.as_ref() && !host.threads.is_empty())
        .map(|host| machine(sidebar, host, theme, reduced, now, emit))
        .collect()
}

fn machine(
    sidebar: &Sidebar,
    host: &HostData,
    theme: &ArtisanTheme,
    reduced: bool,
    now: artisan_api::Timestamp,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Element {
    let (theme, heading) = if offline(host) {
        (greyed(theme), offline_line(host))
    } else {
        (*theme, host.name.clone())
    };
    let visuals = sidebar.thread_visual_factory(&theme, reduced);
    let rows = glimpse(&super::list::lists(host, None, now), GLIMPSE)
        .into_iter()
        .map(|row| {
            let icon = editor_ui::project_mark::icon(host, &row.project, theme.colors.mode);
            let forge = editor_ui::project_mark::Forge::of(
                host.repository(&row.project),
                theme.colors.mode,
            );
            let layout = ThreadLayout::Standalone;
            let height = Entry::Thread(row.clone(), layout).height(&theme);
            Container::new()
                .height(height)
                .child(super::row::build(
                    &row,
                    host.id.clone(),
                    host.instance(),
                    None,
                    visuals(&row, icon, forge),
                    layout,
                    &theme,
                    emit,
                ))
                .build()
        });
    Container::column()
        .spaced(Space::S4)
        .child(heading_line(
            &theme,
            format!("sidebar-machine-{}", host.id),
            heading,
        ))
        .children(rows)
        .build()
        .debug_selector(format!("sidebar-machine-{}", host.id))
}

#[must_use]
pub fn heading_line(theme: &ArtisanTheme, key: String, words: String) -> Element {
    RowItem::new(
        key,
        *theme,
        super::geometry::HEADING,
        super::geometry::LIST,
        words,
    )
    .build()
}
