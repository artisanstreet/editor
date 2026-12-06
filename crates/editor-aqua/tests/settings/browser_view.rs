use artisan_api::{
    BrowserConnection, BrowserId, BrowserPairCode, Browsers, Event, PairedBrowser, Timestamp,
};
use editor_aqua::core::{BrowserPairing, Screen, SettingsPage, SettingsSection};
use editor_aqua::settings::{
    about::BuildInfo,
    controller::SettingsController,
    view::{ViewAction, build, dispatch, gear_menu},
};
use editor_aqua::ui::theme::ArtisanTheme;
use std::{cell::RefCell, rc::Rc};
use test_support::clock::ManualClock;
use test_support::editor::core::StubbedHost;
use test_support::editor::forge::empty_state;
use test_support::editor::ui::{click, click_text, mounted, painted_texts};

const START: Timestamp = 1_800_000_000_000;
const CODE: &str = "ABCD-EFGH";

fn browser(id: &str, name: &str, connection: BrowserConnection) -> PairedBrowser {
    PairedBrowser {
        id: BrowserId::from(id),
        name: name.into(),
        paired_at: START,
        connection,
    }
}

fn helium() -> PairedBrowser {
    browser(
        "brw_helium",
        "Helium",
        BrowserConnection::Offline {
            last_seen: START - 5 * 60_000,
        },
    )
}

struct Page {
    stubbed: StubbedHost,
    settings: SettingsController,
    actions: Rc<RefCell<Vec<ViewAction>>>,
}

impl Page {
    fn open(paired: Vec<PairedBrowser>, clock: &std::sync::Arc<ManualClock>) -> Self {
        let mut state = empty_state();
        state.browsers = Some(Browsers::Listening {
            address: "127.0.0.1:47901".into(),
            paired,
        });
        let mut stubbed = StubbedHost::start_with_clock(state, axum::Router::new(), clock.clock());
        stubbed
            .core
            .navigate(Screen::Settings(SettingsPage::Section(
                SettingsSection::Browser,
            )));
        let mut settings = SettingsController::default();
        settings.sync(&mut stubbed.core);
        Self {
            stubbed,
            settings,
            actions: Rc::new(RefCell::new(Vec::new())),
        }
    }

    fn render(&self) -> aqua::UiApp {
        let sink = Rc::clone(&self.actions);
        mounted(
            900.0,
            2400.0,
            build(
                &self.settings,
                &self.stubbed.core,
                &ArtisanTheme::resolved(),
                &BuildInfo::default(),
                aqua_core::Size::new(900.0, 2400.0),
                true,
                Rc::new(move |action| sink.borrow_mut().push(action)),
            ),
        )
    }

    fn texts(&self) -> Vec<String> {
        painted_texts(&self.render())
    }

    fn take_action(&self) -> ViewAction {
        let mut actions = self.actions.borrow_mut();
        assert_eq!(actions.len(), 1, "one click sends one action: {actions:?}");
        actions.pop().expect("the click sent an action")
    }

    fn click(&mut self, key: &str) {
        let mut app = self.render();
        click(&mut app, key);
        let action = self.take_action();
        dispatch(&mut self.settings, &mut self.stubbed.core, action);
    }
}

#[test]
fn pairing_a_browser_shows_a_copyable_code_until_the_browser_appears_in_the_list() {
    let clock = ManualClock::starting_at(START);
    let mut page = Page::open(vec![helium()], &clock);
    let texts = page.texts();
    for shown in ["Helium", "Last seen 5 min ago"] {
        assert!(texts.iter().any(|text| text == shown), "{shown}: {texts:?}");
    }
    assert!(!texts.iter().any(|text| text == "No browsers paired yet"));

    page.click("settings-browser-pair");
    assert!(
        page.texts().iter().any(|text| text == "Pairing…"),
        "the button says it is waiting for Forge"
    );
    page.stubbed
        .take("POST", "/browsers/pair")
        .respond(BrowserPairCode {
            code: CODE.into(),
            address: "192.168.1.20:47901".into(),
            expires_at: START + 600_000,
        });
    page.stubbed.settle("the code to arrive", |core, host| {
        matches!(
            core.host(host)
                .expect("the stub host stays connected")
                .browser_pairing(),
            BrowserPairing::Showing(_)
        )
    });
    let texts = page.texts();
    for shown in [
        CODE,
        "Enter this code in the Artisan extension. It expires in 10 minutes.",
        "192.168.1.20:47901",
    ] {
        assert!(texts.iter().any(|text| text == shown), "{shown}: {texts:?}");
    }
    let mut app = page.render();
    click(&mut app, "settings-browser-copy-code");
    assert!(matches!(page.take_action(), ViewAction::CopyText(code) if code == CODE));

    page.stubbed.forge.publish(Event::Browsers {
        browsers: Browsers::Listening {
            address: "127.0.0.1:47901".into(),
            paired: vec![
                helium(),
                browser(
                    "brw_chrome",
                    "Chrome",
                    BrowserConnection::Connected {
                        since: START,
                        product: "Chrome/139.0.0.0".into(),
                    },
                ),
            ],
        },
        revision: None,
    });
    page.stubbed.apply_published();
    let texts = page.texts();
    assert!(
        !texts.iter().any(|text| text == CODE),
        "the used code is gone: {texts:?}"
    );
    assert!(
        texts
            .iter()
            .any(|text| text == "Connected · Chrome/139.0.0.0"),
        "{texts:?}"
    );
}

#[test]
fn an_unpaired_forge_says_so_and_names_why_browsers_cannot_connect() {
    let clock = ManualClock::starting_at(START);
    let mut page = Page::open(Vec::new(), &clock);
    assert!(
        page.texts()
            .iter()
            .any(|text| text == "No browsers paired yet")
    );
    page.stubbed.forge.publish(Event::Browsers {
        browsers: Browsers::Unavailable {
            address: "127.0.0.1:47901".into(),
            problem: artisan_api::ListenProblem::Failed {
                error: "permission denied".into(),
            },
            paired: vec![helium()],
        },
        revision: None,
    });
    page.stubbed.apply_published();
    let texts = page.texts();
    assert!(
        texts
            .iter()
            .any(|text| text.starts_with("Browsers can't connect to this Forge.")),
        "{texts:?}"
    );
    assert!(texts.iter().any(|text| text == "Helium"), "{texts:?}");
}

#[test]
fn removing_a_browser_from_its_menu_takes_it_off_the_list() {
    let clock = ManualClock::starting_at(START);
    let mut page = Page::open(vec![helium()], &clock);
    page.click("settings-gear-browser-brw_helium");
    let sink = Rc::clone(&page.actions);
    let (key, menu) = gear_menu(
        &page.settings,
        &page.stubbed.core,
        &ArtisanTheme::resolved(),
        Rc::new(move |action| sink.borrow_mut().push(action)),
    )
    .expect("the browser's menu opens");
    assert_eq!(key, "settings-gear-browser-brw_helium");
    let mut menu = mounted(400.0, 400.0, menu.into_parts().0);
    click_text(&mut menu, "Remove browser");
    let picked: Vec<ViewAction> = page.actions.borrow_mut().drain(..).collect();
    assert!(
        picked
            .iter()
            .any(|action| matches!(action, ViewAction::RemoveBrowser(_, id) if id.as_str() == "brw_helium")),
        "{picked:?}"
    );
    for action in picked {
        dispatch(&mut page.settings, &mut page.stubbed.core, action);
    }
    assert!(
        page.texts().iter().any(|text| text == "Removing…"),
        "the row says it is being removed"
    );
    page.stubbed
        .take("DELETE", "/browsers/brw_helium")
        .no_content();
    page.stubbed
        .settle("the browser to leave the list", |core, host| {
            core.host(host)
                .expect("the stub host stays connected")
                .browsers()
                .is_some_and(|browsers| browsers.paired().is_empty())
        });
    let texts = page.texts();
    assert!(!texts.iter().any(|text| text == "Helium"), "{texts:?}");
    assert!(
        texts.iter().any(|text| text == "No browsers paired yet"),
        "{texts:?}"
    );
}
