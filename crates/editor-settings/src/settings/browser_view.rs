use std::rc::Rc;

use aqua_ui::{element::Element, style::Length};
use artisan_api::{
    BrowserConnection, BrowserPairCode, Browsers, ListenProblem, PairedBrowser, Timestamp,
};

use super::{
    controller::Gear,
    ui::{self, Ink},
    view::ViewAction,
};
use editor_core::{BrowserPairing, BrowserRemoval, ForgeLocation, HostData, Problem};
use editor_ui::{
    carved::{
        Carve, Type,
        glyph::{Icon, glyph},
    },
    kit::ButtonTone,
    theme::ArtisanTheme,
};

const EXTENSION_URL: &str = "https://github.com/artisanstreet/editor/tree/master/extension";
const DEFAULT_ADDRESS: &str = "127.0.0.1:47901";
const CODE: Type = Type::mono(24.0, 30.0, 500);

fn pair_button(
    theme: &ArtisanTheme,
    host: &HostData,
    pairing: &BrowserPairing,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Element {
    let (label, tone, busy) = match pairing {
        BrowserPairing::Idle | BrowserPairing::Failed(_) => {
            ("Pair a browser", ButtonTone::Primary, false)
        }
        BrowserPairing::Requesting => ("Pairing…", ButtonTone::Neutral, true),
        BrowserPairing::Showing(_) => ("New code", ButtonTone::Quiet, false),
    };
    let send = Rc::clone(emit);
    let instance = host.instance();
    let reachable = host.forge_location() == ForgeLocation::ThisComputer
        && matches!(
            host.browsers(),
            Some(Browsers::Listening { .. } | Browsers::Starting { .. })
        );
    ui::button(
        theme,
        "settings-browser-pair",
        label,
        tone,
        busy || !host.is_live() || !reachable,
        move || send(ViewAction::PairBrowser(instance)),
    )
}

fn expires_in(code: &BrowserPairCode, now: Timestamp) -> String {
    let minutes = (code.expires_at.saturating_sub(now).max(0) + 59_999) / 60_000;
    match minutes {
        0 => "It has expired; get a new code.".to_owned(),
        1 => "It expires in a minute.".to_owned(),
        _ => format!(
            "It expires in {} minutes.",
            editor_ui::locale::integer(minutes)
        ),
    }
}

fn code_block(
    theme: &ArtisanTheme,
    code: &BrowserPairCode,
    now: Timestamp,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Element {
    let mut code_row =
        ui::inline(14.0).child(ui::typed(theme, CODE, Ink::Plain, code.code.clone()));
    if !cfg!(target_arch = "wasm32") {
        let copy = Rc::clone(emit);
        let text = code.code.clone();
        code_row = code_row.child(ui::button(
            theme,
            "settings-browser-copy-code",
            "Copy code",
            ButtonTone::Quiet,
            false,
            move || copy(ViewAction::CopyText(text.clone())),
        ));
    }
    let mut content = vec![
        code_row.build(),
        ui::desc(
            theme,
            format!(
                "Enter this code in the Artisan extension. {}",
                expires_in(code, now)
            ),
        ),
    ];
    if code.address != DEFAULT_ADDRESS {
        content.push(
            ui::inline(5.0)
                .child(ui::typed(
                    theme,
                    ui::DESC,
                    Ink::Muted,
                    "If the extension asks for an address, use",
                ))
                .child(ui::code_pill(theme, &code.address))
                .build(),
        );
    }
    ui::form_block(theme, content)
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

fn setup(
    theme: &ArtisanTheme,
    host: &HostData,
    pairing: &BrowserPairing,
    now: Timestamp,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Element {
    let open = Rc::clone(emit);
    let pair_copy = match host.forge_location() {
        ForgeLocation::ThisComputer => {
            "Pairing gives the extension its own key for this Forge. Use a browser on this computer."
        }
        ForgeLocation::AnotherComputer => "Pairing gives the extension its own key for this Forge.",
    };
    let mut rows = vec![
        ui::row(
            theme,
            "Install the Artisan extension",
            "In Helium, Chrome, Edge, Brave or another Chromium browser. Until it's in the Chrome Web Store, build the extension folder with pnpm build and load its dist folder unpacked.",
            Some(ui::button(
                theme,
                "settings-browser-get-extension",
                "Get the extension",
                ButtonTone::Neutral,
                false,
                move || open(ViewAction::OpenUrl(EXTENSION_URL.to_owned())),
            )),
        ),
        ui::row(
            theme,
            "Pair the extension",
            pair_copy,
            Some(pair_button(theme, host, pairing, emit)),
        ),
    ];
    match pairing {
        BrowserPairing::Showing(code) => rows.push(code_block(theme, code, now, emit)),
        BrowserPairing::Failed(problem) => rows.push(ui::block(
            ui::problem(theme, "settings-browser-pair-error", problem).build(),
        )),
        BrowserPairing::Idle | BrowserPairing::Requesting => {}
    }
    rows.extend(readiness(theme, host));
    ui::card(theme, rows)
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
        BrowserConnection::Connected { product, .. } => format!("Connected · {product}"),
        BrowserConnection::Offline { last_seen: at } => last_seen(*at, now),
    }
}

fn browser_row(
    theme: &ArtisanTheme,
    host: &HostData,
    browser: &PairedBrowser,
    now: Timestamp,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Vec<Element> {
    let carve = Carve::of(theme);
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
        Some(ui::tile(glyph(Icon::World, 20.0, carve.ink_dim))),
        ui::titled(theme, ui::label(theme, browser.name.clone()), Some(&status)),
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
    host: &HostData,
    theme: &ArtisanTheme,
    now: Timestamp,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Element {
    let pairing = host.browser_pairing();
    let explanation = ui::desc(
        theme,
        "Agents use your own browser — your logins and tabs — through the Artisan extension. Their tabs open in the background, in a group named after the thread.",
    );
    let setup = ui::stack_gap(12.0)
        .width(Length::Pct(100.0))
        .child(explanation)
        .child(setup(theme, host, &pairing, now, emit))
        .build();
    let paired = host.browsers().map_or(&[][..], Browsers::paired);
    let mut rows: Vec<Element> = paired
        .iter()
        .flat_map(|browser| browser_row(theme, host, browser, now, emit))
        .collect();
    if rows.is_empty() {
        rows.push(ui::row(theme, "No browsers paired yet", "", None));
    }
    ui::column()
        .child(ui::section(theme, "Browser", None, setup))
        .child(ui::section(
            theme,
            "Paired Browsers",
            None,
            ui::card(theme, rows),
        ))
        .build()
}
