mod adding;

pub(super) use adding::AddingComputer;
pub use adding::{ComputerAction, ComputerDialog};

use super::{
    account_view::local_forge,
    controller::Gear,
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
    kit::{ButtonTone, TextRole},
    theme::ArtisanTheme,
};
use std::rc::Rc;

const ADD: &str = "settings-computer-add";

fn laptop(theme: &ArtisanTheme) -> Element {
    ui::tile(glyph(Icon::Laptop, 20.0, Carve::of(theme).ink_dim))
}

fn machine_row(
    core: &Core,
    theme: &ArtisanTheme,
    machine: AccountMachine,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Element {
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
            move || send(ViewAction::Gear(Some(open.clone()))),
        ))
        .build();
    ui::machine_row(
        Some(laptop(theme)),
        ui::titled(theme, ui::label(theme, machine.label), Some(connection)),
        Some(controls),
        true,
    )
}

fn open_forge(theme: &ArtisanTheme, config: &HostConfig, host: &HostData) -> Element {
    let (status, ink) = match &host.status {
        ConnectionStatus::Live => ("Connected", Ink::Success),
        ConnectionStatus::Connecting | ConnectionStatus::Reconnecting { .. } => {
            ("Connecting…", Ink::Muted)
        }
        ConnectionStatus::Offline { .. } => ("Disconnected", Ink::Danger),
    };
    ui::machine_row(
        Some(laptop(theme)),
        ui::titled(
            theme,
            ui::label(theme, config.name.clone()),
            Some("Not on your account"),
        ),
        Some(ui::line(theme, TextRole::Label, ink, status)),
        true,
    )
}

fn this_computer(
    core: &Core,
    theme: &ArtisanTheme,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Option<Element> {
    let account = core.account();
    let email = account
        .profile()
        .map_or_default(|profile| profile.email.as_str());
    let (detail, action) = local_forge(&account.local_forge(), email);
    let (id, label, action) = action?;
    let check = Rc::clone(emit);
    let send = Rc::clone(emit);
    let controls = ui::actions()
        .child(ui::carved(
            theme,
            "forges-check",
            Tone::Secondary,
            Content::Icon(Icon::Refresh, "Check again".to_owned()),
            false,
            move || check(ViewAction::ForgeRefresh),
        ))
        .child(ui::button(
            theme,
            id,
            label,
            ButtonTone::Neutral,
            false,
            move || send(action.clone()),
        ))
        .build();
    Some(ui::machine_row(
        Some(laptop(theme)),
        ui::titled(theme, ui::label(theme, "This computer"), Some(&detail)),
        Some(controls),
        true,
    ))
}

pub(crate) fn section(core: &Core, theme: &ArtisanTheme, emit: &Rc<dyn Fn(ViewAction)>) -> Element {
    let account = core.account();
    let enrolled = account.machines();
    let open: Vec<Element> = core
        .hosts()
        .filter(|(config, _)| !enrolled.iter().any(|machine| machine.id == config.id.0))
        .map(|(config, host)| open_forge(theme, config, host))
        .collect();
    let mut rows: Vec<Element> = enrolled
        .into_iter()
        .map(|machine| machine_row(core, theme, machine, emit))
        .chain(open)
        .chain(this_computer(core, theme, emit))
        .collect();
    if rows.is_empty() {
        rows.push(ui::row(
            theme,
            "No computers yet",
            "Choose Add new to connect one.",
            None,
        ));
    }
    if let Some(error) = account.last_error() {
        rows.push(ui::block(
            ui::problem(theme, "account-error", error).build(),
        ));
    }
    let send = Rc::clone(emit);
    let add = ui::button(
        theme,
        ADD,
        "Add new",
        ButtonTone::Primary,
        false,
        move || {
            send(ViewAction::Computer(ComputerAction::Add));
        },
    );
    ui::section(theme, "Computers", Some(add), ui::card(theme, rows))
}
