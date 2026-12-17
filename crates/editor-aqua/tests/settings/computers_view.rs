use editor_aqua::core::{Screen, SettingsPage};
use editor_aqua::settings::{
    about::BuildInfo,
    controller::SettingsController,
    view::{ComputerDialog, ViewAction, build, dispatch},
};
use editor_aqua::ui::theme::ArtisanTheme;
use std::{cell::RefCell, rc::Rc};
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
        ComputerDialog::default().mount(&mut app, &self.settings, &theme, &emit);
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
}

#[test]
fn the_add_dialog_copies_the_install_command_and_closes_once_the_computer_joins() {
    let mut page = Page::open();
    page.click("settings-computer-add");
    assert!(page.shows("Add a computer"));
    page.act(|app| click(app, "settings-computer-copy"));
    assert!(
        page.shows("Add a computer"),
        "copying keeps the dialog open"
    );

    page.stubbed.join_account("studio", "Studio");
    page.stubbed.core.account_mut().refresh();
    page.stubbed
        .settle("the new computer to be listed", |core, _| {
            core.account()
                .machines()
                .iter()
                .any(|machine| machine.id == "studio")
        });
    page.settings.sync(&mut page.stubbed.core);

    assert!(page.shows("Studio"));
    assert!(!page.shows("Add a computer"));
}

#[test]
fn leaving_computers_closes_the_add_dialog() {
    let mut page = Page::open();
    page.click("settings-computer-add");

    page.stubbed
        .core
        .navigate(Screen::Settings(SettingsPage::General));
    page.settings.sync(&mut page.stubbed.core);
    page.stubbed
        .core
        .navigate(Screen::Settings(SettingsPage::Hosts));
    page.settings.sync(&mut page.stubbed.core);

    assert!(!page.shows("Add a computer"));
}
