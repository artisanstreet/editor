use aqua_core::Size;
use aqua_ui::element::Container;
use editor_aqua::core::{Screen, SettingsPage};
use editor_aqua::settings::{about::BuildInfo, controller::SettingsController, view};
use editor_aqua::shell::layout::TITLEBAR_HEIGHT;
use editor_aqua::shell::{host::ShellResources, wheel::keyed_node};
use editor_aqua::ui::{dialog::DialogHost, theme::ArtisanTheme};
use std::rc::Rc;

fn settings_panel_bounds(viewport: Size) -> aqua_core::Rect {
    let directory = tempfile::tempdir().unwrap();
    let mut core = test_support::editor::core::test_core(directory.path());
    core.navigate(Screen::Settings(SettingsPage::General));
    let mut resources = ShellResources::new(1.0).unwrap();
    let app = &mut resources.ui;
    app.set_viewport(viewport.w, viewport.h, 1.0);
    app.mount(|_| {
        Container::new()
            .width(viewport.w)
            .height(viewport.h)
            .build()
    })
    .unwrap();
    app.build_frame().unwrap();
    let owner = app.tree().root().unwrap();
    let page = view::build(
        &SettingsController::default(),
        &core,
        &ArtisanTheme::resolved(),
        &BuildInfo::default(),
        viewport,
        true,
        Rc::new(|_| {}),
    );
    let dialog = editor_aqua::shell::settings_frame::settings_dialog(
        &ArtisanTheme::resolved(),
        editor_aqua::shell::layout::Size {
            width: viewport.w,
            height: viewport.h,
        },
        Container::new().build(),
        page,
        Rc::new(|| {}),
    );
    let _host = DialogHost::open(app, owner, dialog).unwrap();
    app.build_frame().unwrap();
    let panel = keyed_node(app, "settings-dialog").unwrap();
    app.tree().visual_rect(panel).unwrap()
}

#[test]
fn the_settings_panel_never_reaches_into_the_window_controls_band() {
    for viewport in [
        Size::new(720.0, 480.0),
        Size::new(900.0, 600.0),
        Size::new(1100.0, 760.0),
        Size::new(1400.0, 900.0),
        Size::new(1280.0, 920.0),
        Size::new(2560.0, 1440.0),
    ] {
        let panel = settings_panel_bounds(viewport);
        assert!(
            panel.y >= TITLEBAR_HEIGHT,
            "at {viewport:?} the settings panel starts at {}, inside the {TITLEBAR_HEIGHT} px band that holds the window controls",
            panel.y
        );
        assert!(
            panel.y + panel.h <= viewport.h,
            "at {viewport:?} the settings panel runs past the window: {panel:?}"
        );
    }
}
