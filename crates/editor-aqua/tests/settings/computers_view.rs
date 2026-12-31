use editor_aqua::core::{Screen, SettingsPage};
use editor_aqua::settings::{
    about::BuildInfo,
    controller::SettingsController,
    view::{RenameDialog, ViewAction, build, dispatch, gear_menu},
};
use editor_aqua::ui::theme::ArtisanTheme;
use std::{cell::RefCell, rc::Rc};
use test_support::editor::core::StubbedHost;
use test_support::editor::forge::empty_state;
use test_support::editor::ui::{click, click_text, mounted, painted_texts};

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
            actions: Rc::new(RefCell::new(Vec::new())),
        }
    }

    fn emit(&self) -> Rc<dyn Fn(ViewAction)> {
        let sink = Rc::clone(&self.actions);
        Rc::new(move |action| sink.borrow_mut().push(action))
    }

    fn render(&self) -> aqua::UiApp {
        let emit = self.emit();
        let mut app = mounted(
            900.0,
            900.0,
            build(
                &self.settings,
                &self.stubbed.core,
                &ArtisanTheme::resolved(),
                &BuildInfo::default(),
                aqua_core::Size::new(900.0, 900.0),
                true,
                Rc::clone(&emit),
            ),
        );
        RenameDialog::default().mount(
            &mut app,
            &self.settings,
            &self.stubbed.core,
            &ArtisanTheme::resolved(),
            &emit,
        );
        app.layout().expect("lay out the rename dialog");
        app
    }

    fn settle(&mut self) {
        let actions: Vec<ViewAction> = self.actions.borrow_mut().drain(..).collect();
        for action in actions {
            dispatch(&mut self.settings, &mut self.stubbed.core, action);
        }
    }

    fn open_rename(&mut self) {
        let gear = format!("settings-gear-computer-{}", self.stubbed.host.0);
        click(&mut self.render(), &gear);
        self.settle();
        let (_, menu) = gear_menu(
            &self.settings,
            &self.stubbed.core,
            &ArtisanTheme::resolved(),
            self.emit(),
        )
        .expect("the computer's menu opens");
        click_text(
            &mut mounted(400.0, 400.0, menu.into_parts().0),
            "Rename computer",
        );
        self.settle();
    }

    fn type_text(&mut self, text: &str) {
        let mut app = self.render();
        app.handle_input(&aqua_core::InputEvent::TextInput { text: text.into() });
        self.settle();
    }
}

#[test]
fn typing_a_new_name_replaces_the_old_one_in_the_list() {
    let mut page = Page::open();
    page.open_rename();
    page.type_text("Studio Mac");
    click(&mut page.render(), "settings-computer-rename-save");
    page.settle();
    page.stubbed.settle("the new name", |core, _| {
        core.account().machines()[0].label == "Studio Mac"
    });
    let texts = painted_texts(&page.render());
    assert!(texts.iter().any(|text| text == "Studio Mac"), "{texts:?}");
    assert!(
        !texts
            .iter()
            .any(|text| text == "Stub" || text == "Rename computer"),
        "{texts:?}"
    );
}

#[test]
fn a_blank_name_cannot_be_saved() {
    let mut page = Page::open();
    page.open_rename();
    page.type_text("   ");
    click(&mut page.render(), "settings-computer-rename-save");
    assert!(page.actions.borrow().is_empty());
}
