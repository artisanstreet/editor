use editor_aqua::core::{ComputerPairing, Screen, SettingsPage};
use editor_aqua::settings::{
    about::BuildInfo,
    controller::SettingsController,
    view::{ComputerDialog, ViewAction, build, dispatch},
};
use editor_aqua::ui::theme::ArtisanTheme;
use std::{cell::RefCell, rc::Rc};
use test_support::editor::account::offer_computer;
use test_support::editor::core::StubbedHost;
use test_support::editor::forge::empty_state;
use test_support::editor::ui::{click, mounted, painted_texts};

struct Page {
    stubbed: StubbedHost,
    settings: SettingsController,
    actions: Rc<RefCell<Vec<ViewAction>>>,
}

impl Page {
    fn open() -> Self {
        let mut stubbed = StubbedHost::start(empty_state(), axum::Router::new());
        stubbed.core.navigate(Screen::Settings(SettingsPage::Hosts));
        let mut settings = SettingsController::default();
        settings.sync(&mut stubbed.core);
        Self {
            stubbed,
            settings,
            actions: Rc::default(),
        }
    }

    fn render(&self) -> aqua::UiApp {
        let sink = Rc::clone(&self.actions);
        let emit: Rc<dyn Fn(ViewAction)> = Rc::new(move |action| sink.borrow_mut().push(action));
        let theme = ArtisanTheme::resolved();
        let mut app = mounted(
            900.0,
            1200.0,
            build(
                &self.settings,
                &self.stubbed.core,
                &theme,
                &BuildInfo::default(),
                aqua_core::Size::new(900.0, 1200.0),
                true,
                Rc::clone(&emit),
            ),
        );
        ComputerDialog::default().mount(
            &mut app,
            &self.settings,
            &self.stubbed.core,
            &theme,
            &emit,
        );
        app.layout().expect("lay out the computer dialog");
        app
    }

    fn shows(&self, text: &str) -> bool {
        painted_texts(&self.render())
            .iter()
            .any(|shown| shown == text)
    }

    fn act(&mut self, input: impl FnOnce(&mut aqua::UiApp)) {
        let mut app = self.render();
        input(&mut app);
        let actions = std::mem::take(&mut *self.actions.borrow_mut());
        for action in actions {
            dispatch(&mut self.settings, &mut self.stubbed.core, action);
        }
    }

    fn click(&mut self, key: &str) {
        self.act(|app| click(app, key));
    }

    fn type_text(&mut self, text: &str) {
        self.act(|app| {
            aqua_ui::events::dispatch_input(
                app.tree_mut(),
                &aqua_core::InputEvent::TextInput { text: text.into() },
            );
        });
    }

    fn cells(&self) -> String {
        painted_texts(&self.render())
            .into_iter()
            .filter(|text| text.chars().count() == 1)
            .collect()
    }

    fn settle(&mut self, what: &str, done: impl Fn(&ComputerPairing) -> bool) {
        self.stubbed
            .settle(what, |core, _| done(core.account().computer_pairing()));
    }

    fn account(&self) -> String {
        self.stubbed
            .core
            .account()
            .profile()
            .expect("the page is signed in")
            .account_id
            .clone()
    }
}

#[test]
fn a_typed_code_adds_the_computer_once_it_approves_the_account() {
    let mut page = Page::open();
    offer_computer(&page.account());
    page.click("settings-computer-add");
    page.type_text("stud");
    assert_eq!(page.cells(), "STUD-");
    page.click("settings-computer-pair");
    assert_eq!(
        page.stubbed.core.account().computer_pairing(),
        &ComputerPairing::Entering,
        "an unfinished code is not sent"
    );
    page.type_text("-io 22xyz");
    assert_eq!(page.cells(), "STUD-IO22");

    page.click("settings-computer-pair");
    page.settle("the code to be accepted", |pairing| {
        *pairing == ComputerPairing::AwaitingApproval
    });
    assert!(page.shows("Code accepted. Approve your account on the other computer to finish."));
    assert!(!page.shows("Studio"));

    page.stubbed.approve_computer("studio", "Studio");
    page.settle("the dialog to close", |pairing| {
        *pairing == ComputerPairing::Closed
    });
    page.stubbed
        .settle("the new computer to be listed", |core, _| {
            core.account()
                .machines()
                .iter()
                .any(|machine| machine.id == "studio")
        });
    assert!(page.shows("Studio"));
    assert!(!page.shows("Add a computer"));
}

#[test]
fn a_refused_code_stays_in_the_dialog_until_it_is_corrected() {
    let mut page = Page::open();
    page.click("settings-computer-add");
    page.type_text("WRONG234");
    page.click("settings-computer-pair");
    page.settle("the code to be refused", |pairing| {
        matches!(pairing, ComputerPairing::Failed(_))
    });
    assert_eq!(page.cells(), "WRON-G234");
    assert!(page.stubbed.core.account().last_error().is_none());
    page.act(|app| {
        aqua_ui::events::dispatch_input(
            app.tree_mut(),
            &aqua_core::InputEvent::KeyDown(aqua_core::KeyEvent {
                key: aqua_core::Key::Named(aqua_core::NamedKey::Backspace),
                modifiers: aqua_core::Modifiers::NONE,
                repeat: false,
            }),
        );
    });
    assert_eq!(page.cells(), "WRON-G23");
    assert_eq!(
        page.stubbed.core.account().computer_pairing(),
        &ComputerPairing::Entering
    );
    page.stubbed.core.close_settings();
    page.settings.sync(&mut page.stubbed.core);
    assert_eq!(
        page.stubbed.core.account().computer_pairing(),
        &ComputerPairing::Closed
    );
}
