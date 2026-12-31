mod rename;

pub use rename::RenameDialog;
pub(crate) use rename::Renaming;

use super::{
    controller::Gear,
    search::{Row, Section},
    ui::{self, Ink},
    view::ViewAction,
};
use aqua_ui::element::Element;
use editor_core::{AccountMachine, ConnectionStatus, Core, ForgePath, HostConfig, HostData};
use editor_ui::{
    carved::{
        Carve,
        button::{Content, Tone},
        glyph::{Icon, glyph},
    },
    kit::TextRole,
    theme::ArtisanTheme,
};
use std::rc::Rc;

fn laptop(theme: &ArtisanTheme) -> Element {
    ui::tile(glyph(Icon::Laptop, 20.0, Carve::of(theme).ink_dim))
}

fn machine_row(
    core: &Core,
    theme: &ArtisanTheme,
    open_gear: Option<&Gear>,
    machine: AccountMachine,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Row<Element> {
    let id = machine.id;
    let live = core.machine_live(&id);
    let connecting = core.machine_connecting(&id);
    let connection = match (core.machine_path(&id), connecting) {
        (Some(ForgePath::SameMachine), _) => "Connected directly",
        (Some(ForgePath::Lan), _) => "Connected directly on your network",
        (Some(ForgePath::Overlay), _) => "Connected directly over a private network",
        (Some(ForgePath::Public), _) => "Connected directly over the internet",
        (Some(ForgePath::Relay), _) => "Connected via ADR",
        (None, true) => "Connecting…",
        (None, false) => "Disconnected",
    };
    let reconnect = (!live).then(|| {
        let send = Rc::clone(emit);
        let target = id.clone();
        ui::carved(
            theme,
            format!("forges-connect-{id}"),
            Tone::Horizon,
            Content::Icon(
                if connecting {
                    Icon::Spinner
                } else {
                    Icon::Refresh
                },
                format!("Reconnect {}", machine.label),
            ),
            connecting,
            move || send(ViewAction::ForgeConnect(target.clone())),
        )
    });
    let gear = Gear::Computer(id);
    let send = Rc::clone(emit);
    let open = gear.clone();
    let controls = ui::actions()
        .children(reconnect)
        .child(ui::gear(
            theme,
            gear.key(),
            format!("{} options", machine.label),
            open_gear == Some(&gear),
            move || send(ViewAction::Gear(Some(open.clone()))),
        ))
        .build();
    let row = ui::machine_row(
        Some(laptop(theme)),
        ui::titled(
            theme,
            ui::label(theme, machine.label.clone()),
            Some(connection),
        ),
        Some(controls),
        true,
    );
    Row::custom(machine.label, "", vec![row])
}

fn open_forge(theme: &ArtisanTheme, config: &HostConfig, host: &HostData) -> Row<Element> {
    let (status, ink) = match &host.status {
        ConnectionStatus::Live => ("Connected", Ink::Success),
        ConnectionStatus::Connecting | ConnectionStatus::Reconnecting { .. } => {
            ("Connecting…", Ink::Muted)
        }
        ConnectionStatus::Offline { .. } => ("Disconnected", Ink::Danger),
    };
    let row = ui::machine_row(
        Some(laptop(theme)),
        ui::titled(
            theme,
            ui::label(theme, config.name.clone()),
            Some("Not on your account"),
        ),
        Some(ui::line(theme, TextRole::Label, ink, status)),
        true,
    );
    Row::custom(config.name.clone(), "", vec![row])
}

pub(crate) fn section(
    core: &Core,
    theme: &ArtisanTheme,
    open_gear: Option<&Gear>,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Section<Element> {
    let account = core.account();
    let enrolled = account.machines();
    let open: Vec<Row<Element>> = core
        .hosts()
        .filter(|(config, _)| !enrolled.iter().any(|machine| machine.id == config.id.0))
        .map(|(config, host)| open_forge(theme, config, host))
        .collect();
    let mut rows: Vec<Row<Element>> = enrolled
        .into_iter()
        .map(|machine| machine_row(core, theme, open_gear, machine, emit))
        .chain(open)
        .collect();
    if rows.is_empty() {
        rows.push(Row::Accompanying(ui::row(
            theme,
            "No computers yet",
            "Computers appear here when you sign in on them.",
            None,
        )));
    }
    if let Some(error) = account.last_error() {
        rows.push(Row::Accompanying(ui::block(
            ui::problem(theme, "account-error", error).build(),
        )));
    }
    Section::rows("Computers", rows)
}
