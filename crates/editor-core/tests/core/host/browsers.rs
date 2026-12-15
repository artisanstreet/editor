use artisan_api::{
    ApiError, BrowserConnection, BrowserId, BrowserPairCode, Browsers, Event, ExtensionFailure,
    Failure, PairedBrowser, Timestamp,
};
use axum::http::StatusCode;
use editor_core::{BrowserPairing, BrowserRemoval};
use std::time::Duration;
use test_support::clock::ManualClock;
use test_support::editor::core::StubbedHost;
use test_support::editor::forge::empty_state;

const ADDRESS: &str = "127.0.0.1:47901";
const START: Timestamp = 1_800_000_000_000;
const TEN_MINUTES: Timestamp = 600_000;

fn browser(id: &str, name: &str, connection: BrowserConnection) -> PairedBrowser {
    PairedBrowser {
        id: BrowserId::from(id),
        name: name.into(),
        icon: None,
        paired_at: START,
        connection,
    }
}

fn helium() -> PairedBrowser {
    browser(
        "brw_helium",
        "Helium",
        BrowserConnection::Offline { last_seen: START },
    )
}

fn listening(paired: Vec<PairedBrowser>) -> Browsers {
    Browsers::Listening {
        address: ADDRESS.into(),
        paired,
    }
}

fn forge_with(paired: Vec<PairedBrowser>, clock: &std::sync::Arc<ManualClock>) -> StubbedHost {
    let mut state = empty_state();
    state.browsers = Some(listening(paired));
    StubbedHost::start_on_this_computer(state, axum::Router::new(), clock.clock())
}

fn code(expires_at: Timestamp) -> BrowserPairCode {
    BrowserPairCode {
        code: "ABCD-EFGH".into(),
        address: ADDRESS.into(),
        expires_at,
    }
}

fn show_code(forge: &mut StubbedHost, expires_at: Timestamp) {
    forge.host_mut().pair_browser();
    assert_eq!(
        forge.host().browser_pairing(),
        BrowserPairing::Requesting,
        "the pair button shows it is waiting for Forge"
    );
    forge
        .take("POST", "/browsers/pair")
        .respond(code(expires_at));
    forge.settle("the pairing code to show", |core, host| {
        matches!(
            core.host(host)
                .expect("the stub host stays connected")
                .browser_pairing(),
            BrowserPairing::Showing(_)
        )
    });
}

fn listed(forge: &StubbedHost) -> Vec<String> {
    forge
        .host()
        .browsers()
        .map(Browsers::paired)
        .expect("Forge listed its browsers")
        .iter()
        .map(|browser| browser.name.clone())
        .collect()
}

#[test]
fn the_pairing_code_stays_until_a_new_browser_pairs_with_it() {
    let clock = ManualClock::starting_at(START);
    let mut forge = forge_with(vec![helium()], &clock);
    assert_eq!(listed(&forge), ["Helium"]);
    show_code(&mut forge, START + TEN_MINUTES);
    assert_eq!(
        forge.host().browser_pairing(),
        BrowserPairing::Showing(code(START + TEN_MINUTES))
    );

    let connected = browser(
        "brw_helium",
        "Helium",
        BrowserConnection::Connected {
            since: START,
            product: "Chrome/138.0.0.0".into(),
        },
    );
    forge.forge.publish(Event::Browsers {
        browsers: listening(vec![connected.clone()]),
        revision: None,
    });
    forge.apply_published();
    assert!(
        matches!(forge.host().browser_pairing(), BrowserPairing::Showing(_)),
        "an already paired browser reconnecting must not hide the code"
    );
    assert_eq!(
        forge
            .host()
            .browsers()
            .map(Browsers::paired)
            .expect("Forge listed its browsers")[0]
            .connection,
        connected.connection,
        "the list shows the browser connected"
    );

    let chrome = browser(
        "brw_chrome",
        "Chrome",
        BrowserConnection::Connected {
            since: START,
            product: "Chrome/139.0.0.0".into(),
        },
    );
    forge.forge.publish(Event::Browsers {
        browsers: listening(vec![connected, chrome]),
        revision: None,
    });
    forge.apply_published();
    assert_eq!(
        forge.host().browser_pairing(),
        BrowserPairing::Idle,
        "the code is used up once the new browser shows in the list"
    );
    assert_eq!(listed(&forge), ["Helium", "Chrome"]);
}

#[test]
fn an_unused_pairing_code_disappears_when_it_expires() {
    let clock = ManualClock::starting_at(START);
    let mut forge = forge_with(Vec::new(), &clock);
    show_code(&mut forge, START + TEN_MINUTES);
    clock.advance(Duration::from_secs(599));
    assert!(matches!(
        forge.host().browser_pairing(),
        BrowserPairing::Showing(_)
    ));
    clock.advance(Duration::from_secs(1));
    assert_eq!(
        forge.host().browser_pairing(),
        BrowserPairing::Expired,
        "an expired code is no longer offered"
    );
}

#[test]
fn dismissing_a_pairing_and_requesting_another_code_starts_a_fresh_session() {
    let clock = ManualClock::starting_at(START);
    let mut forge = forge_with(Vec::new(), &clock);
    forge.host_mut().pair_browser();
    let first = forge.take("POST", "/browsers/pair");
    forge.host_mut().dismiss_browser_pairing();
    first.respond(code(START + TEN_MINUTES));
    show_code(&mut forge, START + 2 * TEN_MINUTES);
    assert_eq!(
        forge.host().browser_pairing(),
        BrowserPairing::Showing(code(START + 2 * TEN_MINUTES))
    );
    forge.host_mut().dismiss_browser_pairing();
    assert_eq!(forge.host().browser_pairing(), BrowserPairing::Idle);
}

#[test]
fn a_failed_pairing_request_says_why_and_can_be_tried_again() {
    let clock = ManualClock::starting_at(START);
    let mut forge = forge_with(Vec::new(), &clock);
    forge.host_mut().pair_browser();
    forge.take("POST", "/browsers/pair").fail(
        StatusCode::INTERNAL_SERVER_ERROR,
        "internal",
        "boom",
    );
    forge.settle("the pairing failure to show", |core, host| {
        matches!(
            core.host(host)
                .expect("the stub host stays connected")
                .browser_pairing(),
            BrowserPairing::Failed(_)
        )
    });
    show_code(&mut forge, START + TEN_MINUTES);
}

#[test]
fn removing_a_browser_takes_it_off_the_list_and_a_refusal_keeps_it_with_the_reason() {
    let clock = ManualClock::starting_at(START);
    let chrome = browser(
        "brw_chrome",
        "Chrome",
        BrowserConnection::Offline { last_seen: START },
    );
    let mut forge = forge_with(vec![helium(), chrome.clone()], &clock);

    forge.host_mut().remove_browser(&chrome.id);
    assert_eq!(
        forge.host().browser_removal(&chrome.id),
        BrowserRemoval::Removing
    );
    forge.take("DELETE", "/browsers/brw_chrome").fail(
        StatusCode::INTERNAL_SERVER_ERROR,
        "internal",
        "disk full",
    );
    forge.settle("the removal failure to show", |core, host| {
        matches!(
            core.host(host)
                .expect("the stub host stays connected")
                .browser_removal(&chrome.id),
            BrowserRemoval::Failed(_)
        )
    });
    assert_eq!(listed(&forge), ["Helium", "Chrome"]);

    forge.host_mut().remove_browser(&chrome.id);
    forge.take("DELETE", "/browsers/brw_chrome").no_content();
    forge.settle("the removed browser to leave the list", |core, host| {
        core.host(host)
            .expect("the stub host stays connected")
            .browser_removal(&chrome.id)
            == BrowserRemoval::Idle
    });
    assert_eq!(listed(&forge), ["Helium"]);

    let helium = helium().id;
    forge.host_mut().remove_browser(&helium);
    forge.take("DELETE", "/browsers/brw_helium").respond_with(
        StatusCode::NOT_FOUND,
        ApiError::new(
            Failure::Extension(ExtensionFailure::UnknownBrowser {
                browser: helium.clone(),
            }),
            "No browser brw_helium is paired with this Forge.".into(),
        ),
    );
    forge.settle(
        "a browser Forge already forgot to leave the list",
        |core, host| {
            core.host(host)
                .expect("the stub host stays connected")
                .browser_removal(&helium)
                == BrowserRemoval::Idle
        },
    );
    assert_eq!(listed(&forge), <[String; 0]>::default());
}
