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
    ui::{self, Ink},
    view::ViewAction,
};
use editor_core::{
    BrowserRemoval, Core, ForgeLocation, HostData, Problem, Screen, SettingsPage, SettingsSection,
};
use editor_ui::{
    carved::{
        Carve,
        glyph::{Icon, glyph},
    },
    kit::ButtonTone,
    theme::ArtisanTheme,
};

const EXTENSION_URL: &str = "https://github.com/artisanstreet/editor/tree/master/extension";
const ADD: &str = "settings-browser-pair";

fn browser_host(core: &Core) -> Option<&HostData> {
    if matches!(
        core.screen(),
        Screen::Settings(
            SettingsPage::Extensions | SettingsPage::Section(SettingsSection::Browser)
        )
    ) {
        core.active_host()
    } else {
        None
    }
}

#[derive(Default)]
pub(crate) struct Icons(HashMap<BrowserId, (BrowserIcon, ImageRef)>);

impl SettingsController {
    pub fn prepare_browser_icons(&mut self, core: &Core, assets: &aqua::images::ImageAssets) {
        let Some(browsers) = browser_host(core).and_then(HostData::browsers) else {
            self.browser_icons.0.clear();
            return;
        };
        let icons = &mut self.browser_icons.0;
        let paired = browsers.paired();
        icons.retain(|id, (icon, _)| {
            paired
                .iter()
                .any(|browser| browser.id == *id && browser.icon.as_ref() == Some(icon))
        });
        for browser in paired {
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
    host.is_live()
        && host.forge_location() == ForgeLocation::ThisComputer
        && matches!(host.browsers(), Some(Browsers::Listening { .. }))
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
    if host.forge_location() == ForgeLocation::AnotherComputer {
        return Some(ui::note(
            theme,
            &format!(
                "Browsers pair with a Forge on this computer. {} runs on another computer, so its agents can't use this browser yet.",
                host.name
            ),
        ));
    }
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

fn browser_row(
    icons: &Icons,
    theme: &ArtisanTheme,
    host: &HostData,
    browser: &PairedBrowser,
    now: Timestamp,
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
                move || send(ViewAction::Gear(Some(open.clone()))),
            )
        }
    };
    let status = connection(browser, now);
    let mut rows = vec![ui::machine_row(
        Some(ui::tile(mark)),
        ui::titled(
            theme,
            ui::typed(theme, ui::LABEL, Ink::Plain, browser.name.clone()),
            Some(&status),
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
    host: &HostData,
    theme: &ArtisanTheme,
    now: Timestamp,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Element {
    let instance = host.instance();
    let send = Rc::clone(emit);
    let add = ui::button(
        theme,
        ADD,
        "Add new",
        ButtonTone::Primary,
        !can_pair(host),
        move || {
            send(ViewAction::PairBrowser(instance));
        },
    );
    let paired = host.browsers().map_or(&[][..], Browsers::paired);
    let mut rows: Vec<Element> = paired
        .iter()
        .flat_map(|browser| browser_row(&controller.browser_icons, theme, host, browser, now, emit))
        .collect();
    if rows.is_empty() {
        let open = Rc::clone(emit);
        rows.push(ui::row(
            theme,
            "No browsers paired yet",
            "Run pnpm install and pnpm build in the extension folder. In your browser’s extensions, choose Load unpacked and select dist.",
            Some(ui::button(
                theme,
                "settings-browser-get-extension",
                "Extension source",
                ButtonTone::Neutral,
                false,
                move || open(ViewAction::OpenUrl(EXTENSION_URL.to_owned())),
            )),
        ));
    }
    rows.extend(readiness(theme, host));
    ui::section(
        theme,
        "Paired browsers",
        Some(add),
        ui::stack_gap(12.0)
            .child(ui::card(theme, rows))
            .child(ui::desc(
                theme,
                "Agents use your browser’s logins and open background tabs grouped by thread.",
            ))
            .build(),
    )
}
