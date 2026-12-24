use aqua::prelude::{
    Application as _, AquaWindowId, InputEvent, ObservedWindowState, WindowOptions,
};
use aqua::{AppCtx, Aqua, AquaConfig, UiApp};
use aqua_core::{EditMenu, EditingConventions, Key, KeyEvent, Modifiers};
use aqua_ui::element::{Container, Element, Text};
use editor_aqua::core::EditorFiles;
use editor_aqua::shell::{
    application::{BuildError, SectionViews, ShellApplication},
    host::{Shell, ShellResources},
    refresh::Invalidation,
};

#[derive(Default)]
struct Draft {
    selected: Option<String>,
}

impl SectionViews for Draft {
    fn build(
        &mut self,
        _: &mut Shell,
        _: &mut UiApp,
        _: &ObservedWindowState,
    ) -> Result<Element, BuildError> {
        Ok(Container::new()
            .child(
                Text::new("half a thought")
                    .editable(true)
                    .build()
                    .with_key("draft")
                    .focusable(true),
            )
            .build())
    }

    fn wake(
        &mut self,
        _: &mut Shell,
        ui: &mut UiApp,
        _: &mut AppCtx<'_>,
        _: AquaWindowId,
    ) -> Invalidation {
        ui.focus_key("draft");
        Invalidation::default()
    }

    fn input(
        &mut self,
        _: &mut Shell,
        ui: &mut UiApp,
        _: &mut AppCtx<'_>,
        _: AquaWindowId,
        _: &InputEvent,
        _: bool,
    ) -> Invalidation {
        self.selected = ui.selected_text();
        Invalidation::default()
    }
}

#[test]
fn the_platforms_select_all_shortcut_reaches_the_focused_field() {
    let directory = tempfile::tempdir().unwrap();
    let files = EditorFiles {
        dir: directory.path().to_owned(),
    };
    let mut app = ShellApplication::new(files, ShellResources::new(1.0).unwrap(), Draft::default());
    app.on_editing_conventions(EditingConventions::Mac);
    let mut aqua = Aqua::new(AquaConfig {
        headless: true,
        ..AquaConfig::default()
    })
    .unwrap();
    let id = AquaWindowId::new(1).unwrap();
    aqua.add_headless_window(ObservedWindowState::new(
        id,
        "shortcuts".into(),
        WindowOptions::default().inner_size,
    ));
    aqua.dispatch_start(&mut app, id);
    aqua.dispatch_wake(&mut app, id);
    assert_eq!(
        app.edit_menu(id),
        Some(EditMenu::Field {
            selected: false,
            filled: true,
            secret: false,
        })
    );
    aqua.dispatch_input(
        &mut app,
        id,
        &InputEvent::KeyDown(KeyEvent {
            key: Key::Char('a'),
            modifiers: Modifiers::LOGO,
            repeat: false,
        }),
    );
    assert_eq!(app.views.selected.as_deref(), Some("half a thought"));
    assert_eq!(
        app.edit_menu(id),
        Some(EditMenu::Field {
            selected: true,
            filled: true,
            secret: false,
        })
    );
}
