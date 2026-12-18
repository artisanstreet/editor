mod pairing;

pub use pairing::PairingDialog;
use std::{collections::HashMap, rc::Rc};

use aqua_core::ImageRef;
use aqua_ui::element::{Element, Media};
use artisan_api::{
    BrowserConnection, BrowserIcon, BrowserId, Browsers, ListenProblem, PairedBrowser, Timestamp,
};

use super::{
    controller::{Gear, SettingsController},
    search::{Row, Section},
    ui::{self, Ink},
    view::ViewAction,
};
use editor_core::{
    BrowserRemoval, Core, ForgeLocation, HostData, Problem, SettingsPage, SettingsSection,
};
use editor_ui::{
    carved::{
        Carve,
        glyph::{Icon, glyph},
    },
    kit::ButtonTone,
    theme::ArtisanTheme,
};

const ADD: &str = "settings-browser-pair";

fn shown(controller: &SettingsController, core: &Core) -> bool {
    controller.shows(core, SettingsPage::Extensions)
        || controller.shows(core, SettingsPage::Section(SettingsSection::Browser))
}

fn forges(core: &Core) -> impl Iterator<Item = &HostData> {
    core.hosts().map(|(_, host)| host)
}

fn paired(host: &HostData) -> &[PairedBrowser] {
    host.browsers().map_or(&[], Browsers::paired)
}

pub(crate) fn pairing_forge(core: &Core) -> Option<&HostData> {
    forges(core).find(|host| host.forge_location() == ForgeLocation::ThisComputer)
}

pub(crate) fn forge_of<'a>(core: &'a Core, browser: &BrowserId) -> Option<&'a HostData> {
    forges(core).find(|host| paired(host).iter().any(|held| held.id == *browser))
}

#[derive(Default)]
pub(crate) struct Icons(HashMap<BrowserId, (BrowserIcon, ImageRef)>);

impl SettingsController {
    pub fn prepare_browser_icons(&mut self, core: &Core, assets: &aqua::images::ImageAssets) {
        if !shown(self, core) {
            self.browser_icons.0.clear();
            return;
        }
        let icons = &mut self.browser_icons.0;
        let browsers = || forges(core).flat_map(paired);
        icons.retain(|id, (icon, _)| {
            browsers().any(|browser| browser.id == *id && browser.icon.as_ref() == Some(icon))
        });
        for browser in browsers() {
            let Some(icon) = &browser.icon else {
                continue;
            };
            if icons.contains_key(&browser.id) {
                continue;
            }
            let decoded = aqua::images::DecodedImage::from_rgba(
                BrowserIcon::EDGE,
                BrowserIcon::EDGE,
                icon.rgba().to_vec(),
            )
            .expect("invariant: browser icons have fixed RGBA dimensions");
            match assets.insert(decoded) {
                Ok(image) => {
                    icons.insert(browser.id.clone(), (icon.clone(), image.into()));
                }
                Err(error) => {
                    tracing::warn!(error = %diagnostics::chain(&error), "could not display the browser icon");
                }
            }
        }
    }
}

fn can_pair(host: &HostData) -> bool {
    host.is_live() && matches!(host.browsers(), Some(Browsers::Listening { .. }))
}

fn listen_problem(address: &str, problem: &ListenProblem) -> Problem {
    match problem {
        ListenProblem::PortInUse => Problem::detailed(
            "Browsers can't connect yet.",
            format!(
                "Something else is using {address}. While Forge updates, the previous Forge holds it until its runs finish."
            ),
        ),
        ListenProblem::NotPermitted => Problem::detailed(
            "Browsers can't connect to this Forge.",
            format!("Forge isn't allowed to listen on {address}."),
        ),
        ListenProblem::AddressUnavailable => Problem::detailed(
            "Browsers can't connect to this Forge.",
            format!("{address} isn't available on that computer."),
        ),
        ListenProblem::Failed => Problem::detailed(
            "Browsers can't connect to this Forge.",
            format!("Forge can't listen on {address}. Its log has the reason."),
        ),
    }
}

fn readiness(theme: &ArtisanTheme, host: &HostData) -> Option<Element> {
    match host.browsers() {
        None => Some(ui::block(
            ui::problem(
                theme,
                "settings-browser-forge-too-old",
                &Problem::detailed(
                    "This Forge doesn't know about browsers yet.",
                    "Update Artisan on that computer to pair a browser.".to_owned(),
                ),
            )
            .build(),
        )),
        Some(Browsers::Starting { .. }) => {
            Some(ui::note(theme, "Forge is getting ready for browsers…"))
        }
        Some(Browsers::Listening { .. }) => None,
        Some(Browsers::Unavailable {
            address, problem, ..
        }) => Some(ui::block(
            ui::problem(
                theme,
                "settings-browser-unavailable",
                &listen_problem(address, problem),
            )
            .build(),
        )),
    }
}

fn last_seen(at: Timestamp, now: Timestamp) -> String {
    let minutes = (now.saturating_sub(at) / 60_000).max(0);
    if minutes < 1 {
        return "Last seen just now".to_owned();
    }
    if minutes < 60 {
        return format!("Last seen {} min ago", editor_ui::locale::integer(minutes));
    }
    let hours = minutes / 60;
    if hours < 24 {
        return format!("Last seen {} hr ago", editor_ui::locale::integer(hours));
    }
    format!("Last seen {} d ago", editor_ui::locale::integer(hours / 24))
}

fn connection(browser: &PairedBrowser, now: Timestamp) -> String {
    match &browser.connection {
        BrowserConnection::Connected { .. } => "Connected".to_owned(),
        BrowserConnection::Offline { last_seen: at } => last_seen(*at, now),
    }
}

fn status(core: &Core, host: &HostData, browser: &PairedBrowser, now: Timestamp) -> String {
    let connection = connection(browser, now);
    if core.hosts().nth(1).is_some() {
        format!("{} · {connection}", host.name)
    } else {
        connection
    }
}

fn browser_row(
    icons: &Icons,
    theme: &ArtisanTheme,
    host: &HostData,
    open_gear: Option<&Gear>,
    browser: &PairedBrowser,
    status: &str,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Vec<Element> {
    let mark = match icons.0.get(&browser.id) {
        Some((_, image)) => Media::new(image.clone()).width(24.0).height(24.0).build(),
        None => glyph(Icon::World, 20.0, Carve::of(theme).ink_dim),
    };
    let removal = host.browser_removal(&browser.id);
    let control = match &removal {
        BrowserRemoval::Removing => ui::button(
            theme,
            format!("settings-browser-removing-{}", browser.id),
            "Removing…",
            ButtonTone::Neutral,
            true,
            || {},
        ),
        BrowserRemoval::Idle | BrowserRemoval::Failed(_) => {
            let gear = Gear::Browser(browser.id.clone());
            let send = Rc::clone(emit);
            let open = gear.clone();
            ui::gear(
                theme,
                gear.key(),
                format!("{} options", browser.name),
                open_gear == Some(&gear),
                move || send(ViewAction::Gear(Some(open.clone()))),
            )
        }
    };
    let mut rows = vec![ui::machine_row(
        Some(ui::tile(mark)),
        ui::titled(
            theme,
            ui::typed(theme, ui::LABEL, Ink::Plain, browser.name.clone()),
            Some(status),
        ),
        Some(ui::actions().child(control).build()),
        true,
    )];
    if let BrowserRemoval::Failed(problem) = &removal {
        rows.push(ui::block(
            ui::problem(
                theme,
                format!("settings-browser-remove-error-{}", browser.id),
                problem,
            )
            .build(),
        ));
    }
    rows
}

pub(crate) fn section(
    controller: &SettingsController,
    core: &Core,
    theme: &ArtisanTheme,
    now: Timestamp,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Section<Element> {
    let pairing = pairing_forge(core);
    let instance = pairing.map(HostData::instance);
    let send = Rc::clone(emit);
    let add = ui::button(
        theme,
        ADD,
        "Add new",
        ButtonTone::Primary,
        !pairing.is_some_and(can_pair),
        move || {
            if let Some(instance) = instance {
                send(ViewAction::PairBrowser(instance));
            }
        },
    );
    let mut rows: Vec<Row<Element>> = forges(core)
        .flat_map(|host| paired(host).iter().map(move |browser| (host, browser)))
        .map(|(host, browser)| {
            Row::custom(
                browser.name.clone(),
                "",
                browser_row(
                    &controller.browser_icons,
                    theme,
                    host,
                    controller.gear.as_ref(),
                    browser,
                    &status(core, host, browser, now),
                    emit,
                ),
            )
        })
        .collect();
    if rows.is_empty() {
        rows.push(Row::Accompanying(ui::row(
            theme,
            "No browsers paired yet",
            "Open Artisan Editor for Browsers, then choose Add new here.",
            None,
        )));
    }
    let note = match pairing {
        Some(host) => readiness(theme, host),
        None => Some(ui::note(
            theme,
            "To add a browser, open Artisan Editor on the computer it runs on.",
        )),
    };
    rows.extend(note.map(Row::Accompanying));
    Section::rows("Paired browsers", rows).action(Some(add))
}
