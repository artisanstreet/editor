use aqua_core::{InputEvent, Point, ScrollDelta, Size};
use aqua_ui::element::Container;
use editor_aqua::core::{Screen, SettingsPage};
use editor_aqua::settings::controller::SettingsController;
use editor_aqua::shell::{host::ShellResources, wheel::keyed_node};
use editor_aqua::ui::{dialog::DialogHost, theme::ArtisanTheme};
use std::rc::Rc;

fn wheel_notch(at: Point) -> InputEvent {
    InputEvent::Scroll {
        source: aqua_core::ScrollSource::Wheel,
        phase: aqua_core::ScrollPhase::NotReported,
        at,
        delta: ScrollDelta::Lines { x: 0.0, y: 1.0 },
    }
}

fn mount_settings(
    app: &mut aqua::UiApp,
    viewport: Size,
    scale: f32,
    controller: &SettingsController,
    core: &editor_aqua::core::Core,
) -> DialogHost {
    super::settings_frame::mount_dialog(app, viewport, scale, || {
        super::settings_frame::dialog_for(viewport, &ArtisanTheme::resolved(), controller, core)
    })
}

fn settings_scroll(viewport: Size, scale: f32) {
    let directory = tempfile::tempdir().unwrap();
    let mut core = test_support::editor::core::test_core(directory.path());
    core.navigate(Screen::Settings(SettingsPage::General));
    let controller = SettingsController::default();
    let mut resources = ShellResources::new(scale).unwrap();
    let app = &mut resources.ui;
    let dimensions = editor_aqua::shell::layout::Size {
        width: viewport.w,
        height: viewport.h,
    };
    let host = mount_settings(app, viewport, scale, &controller, &core);
    let scroller = keyed_node(app, "settings-main-scroll").unwrap();
    let bounds = app.tree().visual_rect(scroller).unwrap();
    let content = app.tree().content_size(scroller).unwrap();
    assert!(
        content.h > bounds.h,
        "settings content must exceed its viewport: {content:?}, {bounds:?}"
    );
    let close = keyed_node(app, "settings-close").unwrap();
    let header = app.tree().visual_rect(close).unwrap();
    app.handle_input(&InputEvent::Scroll {
        source: aqua_core::ScrollSource::Wheel,
        phase: aqua_core::ScrollPhase::NotReported,
        at: Point::new(bounds.x + bounds.w / 2.0, bounds.y + bounds.h / 2.0),
        delta: ScrollDelta::Pixels { x: 0.0, y: 120.0 },
    });
    app.build_frame().unwrap();
    assert!(
        app.tree().scroll_offset(scroller).unwrap().y > 0.0,
        "wheel input must move the settings page"
    );
    assert_eq!(app.tree().visual_rect(close).unwrap(), header);
    let offset = app.tree().scroll_offset(scroller).unwrap();
    let page = super::settings_frame::page(viewport, &ArtisanTheme::resolved(), &controller, &core);
    let dismiss: Rc<dyn Fn()> = Rc::new(|| {});
    host.refresh_content(
        app,
        editor_aqua::shell::settings_frame::settings_panel(
            &ArtisanTheme::resolved(),
            dimensions,
            Container::new().build(),
            page,
            &dismiss,
        ),
    )
    .unwrap();
    app.build_frame().unwrap();
    let scroller = keyed_node(app, "settings-main-scroll").unwrap();
    assert_eq!(
        app.tree().scroll_offset(scroller).unwrap(),
        offset,
        "background updates must not reset settings scroll"
    );
}

#[test]
fn general_settings_scroll_inside_the_dialog_without_moving_its_header() {
    for viewport in [
        Size::new(1100.0, 760.0),
        Size::new(900.0, 600.0),
        Size::new(720.0, 480.0),
    ] {
        for scale in [1.0, 2.0] {
            settings_scroll(viewport, scale);
        }
    }
}

#[test]
fn one_wheel_notch_glides_the_settings_page_as_far_as_a_thread() {
    use editor_aqua::shell::wheel::{Surface, WheelGlides};
    let viewport = Size::new(1100.0, 760.0);
    let directory = tempfile::tempdir().unwrap();
    let mut core = test_support::editor::core::test_core(directory.path());
    core.navigate(Screen::Settings(SettingsPage::General));
    let controller = SettingsController::default();
    let mut resources = ShellResources::new(1.0).unwrap();
    let app = &mut resources.ui;
    let _host = mount_settings(app, viewport, 1.0, &controller, &core);
    let scroller = keyed_node(app, "settings-main-scroll").unwrap();
    let bounds = app.tree().visual_rect(scroller).unwrap();
    let mut glides = WheelGlides::default();
    let mut now = aqua::Instant::ZERO;
    assert_eq!(
        glides.offer(
            app,
            &wheel_notch(Point::new(
                bounds.x + bounds.w / 2.0,
                bounds.y + bounds.h / 2.0
            )),
            now,
        ),
        Some(Surface::SettingsPage)
    );
    let first = {
        now += std::time::Duration::from_millis(16);
        glides.advance(app, now);
        app.build_frame().unwrap();
        app.tree().scroll_offset(scroller).unwrap().y
    };
    for _ in 0..60 {
        now += std::time::Duration::from_millis(16);
        let advance = glides.advance(app, now);
        app.build_frame().unwrap();
        if !advance.active {
            break;
        }
    }
    let rested = app.tree().scroll_offset(scroller).unwrap().y;
    assert!(
        first > 0.0 && first < rested,
        "the notch glides instead of jumping: {first} then {rested}"
    );
    assert!(
        (rested - ScrollDelta::NOTCH_PIXELS).abs() < 1.0,
        "one notch scrolls a full notch, got {rested}"
    );
    assert!(!glides.active());
}

fn prompt_settings(
    path: &std::path::Path,
    engines: Vec<artisan_api::PromptEngineState>,
) -> (editor_aqua::core::Core, SettingsController) {
    let mut core = test_support::editor::core::test_core(path);
    let (config, client) =
        test_support::editor::core::local_client("settings-host", "local", "local", "127.0.0.1:1");
    test_support::editor::core::connect_client(&mut core, &config, client);
    core.host_mut(&config.id).unwrap().global_prompt =
        Some(std::sync::Arc::new(artisan_api::GlobalPrompt {
            text: "Artisan prompt".to_owned(),
            version: 1,
            engines,
            candidates: Vec::new(),
        }));
    core.navigate(Screen::Settings(SettingsPage::GlobalPrompt));
    let mut controller = SettingsController::default();
    controller.sync(&mut core);
    (core, controller)
}

#[test]
fn a_short_global_prompt_keeps_save_visible_above_the_fold() {
    let directory = tempfile::tempdir().unwrap();
    let (core, controller) = prompt_settings(directory.path(), Vec::new());
    let mut resources = ShellResources::new(1.0).unwrap();
    let ui = &mut resources.ui;
    let _host = mount_settings(ui, Size::new(1100.0, 760.0), 1.0, &controller, &core);
    let bounds = |key: &str| ui.tree().visual_rect(keyed_node(ui, key).unwrap()).unwrap();
    let page = bounds("settings-main-scroll");
    let field = bounds("global-prompt-scroll");
    let save = bounds("settings-global-prompt-save");
    assert!(
        field.h > save.h && field.bottom() <= save.y && save.bottom() <= page.bottom(),
        "prompt field {field:?} or Save {save:?} extends past {page:?}"
    );
}

#[test]
fn drifted_global_prompt_page_scrolls_to_its_editor_and_save_button() {
    use editor_aqua::shell::wheel::{Surface, WheelGlides};

    let viewport = Size::new(1100.0, 760.0);
    let directory = tempfile::tempdir().unwrap();
    let external = (0..60)
        .map(|line| format!("# Rule {line}\nKeep line {line} clear and explicit."))
        .collect::<Vec<_>>()
        .join("\n");
    let (core, controller) = prompt_settings(
        directory.path(),
        vec![artisan_api::PromptEngineState {
            engine: artisan_api::EngineId::Claude,
            status: artisan_api::PromptEngineStatus::Drifted,
            file: None,
            external_text: Some(external),
            reason: None,
        }],
    );
    let mut resources = ShellResources::new(1.0).unwrap();
    let app = &mut resources.ui;
    let _host = mount_settings(app, viewport, 1.0, &controller, &core);
    let scroller = keyed_node(app, "settings-main-scroll").unwrap();
    let editor = keyed_node(app, "settings-global-prompt-editor").unwrap();
    let save = keyed_node(app, "settings-global-prompt-save").unwrap();
    let scroller_rect = app.tree().visual_rect(scroller).unwrap();
    let content = app.tree().content_size(scroller).unwrap();
    assert!(
        content.h > scroller_rect.h,
        "drifted global prompt page must scroll inside settings-main-scroll"
    );
    assert!(app.tree().rect(editor).unwrap().h > 0.0);
    assert!(app.tree().rect(save).unwrap().h > 0.0);
    let mut glides = WheelGlides::default();
    let mut now = aqua::Instant::ZERO;
    assert_eq!(
        glides.offer(
            app,
            &wheel_notch(Point::new(scroller_rect.x + 12.0, scroller_rect.y + 12.0)),
            now,
        ),
        Some(Surface::SettingsPage)
    );
    now += std::time::Duration::from_millis(16);
    glides.advance(app, now);
    app.build_frame().unwrap();
    assert!(app.tree().scroll_offset(scroller).unwrap().y > 0.0);
}

#[test]
fn settings_stay_centered_when_zoom_changes_with_the_dialog_open() {
    use editor_aqua::shell::{layout, settings_frame};
    let mut resources = ShellResources::new(1.5).unwrap();
    let app = &mut resources.ui;
    let theme = ArtisanTheme::resolved();
    let start = layout::Size {
        width: 960.0,
        height: 600.0,
    };
    app.set_viewport(start.width, start.height, 1.5);
    app.mount(|_| {
        Container::new()
            .width(start.width)
            .height(start.height)
            .build()
    })
    .unwrap();
    app.build_frame().unwrap();
    let owner = app.tree().root().unwrap();
    let empty = || Container::new().build();
    let dismiss: Rc<dyn Fn()> = Rc::new(|| {});
    let dialog =
        settings_frame::settings_dialog(&theme, start, empty(), empty(), Rc::clone(&dismiss));
    let host = DialogHost::open(app, owner, dialog).unwrap();
    app.build_frame().unwrap();
    for scale in [1.0, 1.25, 2.0, 1.5] {
        let viewport = layout::Size {
            width: 1440.0 / scale,
            height: 900.0 / scale,
        };
        app.set_viewport(viewport.width, viewport.height, scale);
        assert!(app.tree_mut().set_layout_pixel_scale(Some(scale)));
        let panel = settings_frame::settings_panel(&theme, viewport, empty(), empty(), &dismiss);
        host.refresh_content(app, panel).unwrap();
        app.build_frame().unwrap();
        let dialog = keyed_node(app, "settings-dialog").unwrap();
        let bounds = app.tree().visual_rect(dialog).unwrap();
        assert!(
            (bounds.x.mul_add(2.0, bounds.w) - viewport.width).abs() < 2.0,
            "{scale} {bounds:?}"
        );
        assert!(
            (bounds.y.mul_add(2.0, bounds.h) - viewport.height).abs() < 2.0,
            "{scale} {bounds:?}"
        );
        let close = keyed_node(app, "settings-close").unwrap();
        let button = app.tree().visual_rect(close).unwrap();
        assert!(
            button.right() <= bounds.right(),
            "{scale} {button:?} {bounds:?}"
        );
    }
}
