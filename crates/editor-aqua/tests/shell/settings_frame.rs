use aqua_core::Size;
use aqua_ui::element::Container;
use editor_aqua::core::{Screen, SettingsPage};
use editor_aqua::settings::{about::BuildInfo, controller::SettingsController, view};
use editor_aqua::shell::layout::TITLEBAR_HEIGHT;
use editor_aqua::shell::{host::ShellResources, wheel::keyed_node};
use editor_aqua::ui::{dialog::DialogHost, theme::ArtisanTheme};
use std::rc::Rc;

pub(super) fn mount_dialog(
    app: &mut aqua::UiApp,
    viewport: Size,
    scale: f32,
    build: impl FnOnce() -> editor_aqua::ui::dialog::Dialog,
) -> DialogHost {
    app.set_viewport(viewport.w, viewport.h, scale);
    app.mount(|_| {
        Container::new()
            .width(viewport.w)
            .height(viewport.h)
            .build()
    })
    .expect("mount settings owner");
    app.build_frame().expect("draw the dialog owner");
    let owner = app.tree().root().expect("the root owns settings");
    let host = DialogHost::open(app, owner, build()).expect("open settings");
    app.build_frame().expect("draw the settings dialog");
    host
}

fn mount_general(app: &mut aqua::UiApp, viewport: Size, scale: f32) -> DialogHost {
    mount_dialog(app, viewport, scale, || {
        general_dialog(
            viewport,
            &ArtisanTheme::resolved(),
            &SettingsController::default(),
        )
    })
}

fn general_dialog(
    viewport: Size,
    theme: &ArtisanTheme,
    controller: &SettingsController,
) -> editor_aqua::ui::dialog::Dialog {
    let directory = tempfile::tempdir().unwrap();
    let mut core = test_support::editor::core::test_core(directory.path());
    core.navigate(Screen::Settings(SettingsPage::General));
    dialog_for(viewport, theme, controller, &core)
}

pub(super) fn page(
    viewport: Size,
    theme: &ArtisanTheme,
    controller: &SettingsController,
    core: &editor_aqua::core::Core,
) -> aqua_ui::element::Element {
    view::build(
        controller,
        core,
        theme,
        &BuildInfo::default(),
        viewport,
        true,
        Rc::new(|_| {}),
    )
}

pub(super) fn dialog_for(
    viewport: Size,
    theme: &ArtisanTheme,
    controller: &SettingsController,
    core: &editor_aqua::core::Core,
) -> editor_aqua::ui::dialog::Dialog {
    let page = page(viewport, theme, controller, core);
    editor_aqua::shell::settings_frame::settings_dialog(
        theme,
        editor_aqua::shell::layout::Size {
            width: viewport.w,
            height: viewport.h,
        },
        Container::new().build(),
        page,
        Rc::new(|| {}),
    )
}

fn settings_panel_bounds(viewport: Size) -> aqua_core::Rect {
    let mut resources = ShellResources::new(1.0).unwrap();
    let app = &mut resources.ui;
    let _host = mount_general(app, viewport, 1.0);
    let panel = keyed_node(app, "settings-dialog").unwrap();
    app.tree().visual_rect(panel).unwrap()
}

#[test]
fn the_microphone_picker_leaves_the_whole_language_button_reachable() {
    use editor_aqua::ui::form::Form;
    use test_support::editor::ui::layout_bounds;

    let directory = tempfile::tempdir().unwrap();
    std::fs::write(
        directory.path().join("settings.json"),
        r#"{"speech_language":"no"}"#,
    )
    .unwrap();
    let mut core = test_support::editor::core::test_core(directory.path());
    core.navigate(Screen::Settings(SettingsPage::Speech));
    let viewport = Size::new(390.0, 844.0);
    let mut theme = ArtisanTheme::resolved();
    theme.form = Form::of(viewport.w, viewport.h);
    let mut resources = ShellResources::new(1.0).unwrap();
    let app = &mut resources.ui;
    let _host = mount_dialog(app, viewport, 1.0, || {
        dialog_for(viewport, &theme, &SettingsController::default(), &core)
    });
    let language = layout_bounds(app, "settings-speech-language");
    let microphone = layout_bounds(app, "settings-microphone");
    assert!(
        !language.overlaps(microphone),
        "the microphone picker {microphone:?} covers the language button {language:?}"
    );
}

#[test]
fn settings_search_page_links_keep_their_text_readable_in_the_dark() {
    use aqua_core::InputEvent;
    use editor_aqua::ui::theme::ThemeMode;
    use test_support::editor::{shell::render_region, ui::mounted};

    let viewport = Size::new(880.0, 640.0);
    let controller = SettingsController::default();
    let theme = ArtisanTheme::for_mode(ThemeMode::Dark);
    let search = view::search_editor(&controller, theme, Rc::new(|_| {}));
    let mut app = mounted(250.0, 40.0, search);
    assert!(app.focus_key("settings-search"));
    app.handle_input(&InputEvent::TextInput {
        text: "theme".into(),
    });
    let panel = general_dialog(viewport, theme, &controller).build_panel(viewport);
    let link = render_region(
        viewport,
        panel,
        r#"settings-search-open-General-Some("Appearance")"#,
    );
    let padding = link.rows().flat_map(|row| row.take(4));
    let mut samples: Vec<_> = padding.map(|pixel| pixel[1]).collect();
    let middle = samples.len() / 2;
    let background = *samples.select_nth_unstable(middle).1;
    let brightest = link.pixels().map(|pixel| pixel[1]).max().unwrap();
    assert!(
        brightest.saturating_sub(background) > 90,
        "the page link has pale text ({brightest}) over a light background ({background})"
    );
}

#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the pixel check needs a uniform margin around the speech controls"
)]
fn the_installed_speech_models_have_no_bright_specks_outside_their_buttons() {
    use editor_aqua::ui::carved::download::{Shown, Stage, download_button};
    use editor_aqua::ui::theme::ThemeMode;
    use test_support::editor::shell::render_region;

    let theme = ArtisanTheme::for_mode(ThemeMode::Dark);
    let stage = Stage::Kept {
        used: true,
        aimed: false,
    };
    let button = download_button(
        "model",
        theme,
        "Whisper",
        stage,
        Shown::resting(stage),
        |_| {},
        || {},
    );
    let panel = Container::column()
        .padding(16.0)
        .fill(theme.colors.background.to_paint())
        .child(button)
        .build();
    let image = render_region(Size::new(96.0, 96.0), panel, "model");
    let background = image[(0, 0)][1];
    let brightest = image
        .enumerate_pixels()
        .filter(|&(x, y, _)| x == 0 || y == 0 || x + 1 == image.width() || y + 1 == image.height())
        .map(|(_, _, pixel)| pixel[1])
        .max()
        .unwrap();
    assert!(
        brightest <= background.saturating_add(8),
        "bright spots ({brightest}) around a dark border on background {background}"
    );
}

#[test]
fn hovering_in_settings_leaves_the_rest_of_the_blurred_window_alone() {
    use aqua::render::damage::{DamagePlanner, LastLowering, Plan};
    use aqua_core::{InputEvent, PointerEvent, PointerKind};

    const SCALE: f32 = 2.0;
    let viewport = Size::new(1500.0, 900.0);
    let runtime = aqua::Aqua::new(aqua::AquaConfig {
        headless: true,
        ..aqua::AquaConfig::default()
    })
    .unwrap();
    let mut resources = ShellResources::for_runtime(&runtime, SCALE).unwrap();
    let app = &mut resources.ui;
    let _host = mount_general(app, viewport, SCALE);
    let mut planner = DamagePlanner::new();
    let runs = runtime.runs().clone();
    planner.plan(app.scene(), &runs, viewport, SCALE, LastLowering::SETTLED);
    planner.commit();
    let close = keyed_node(app, "settings-close").unwrap();
    let hovered = app.tree().visual_rect(close).unwrap();
    app.handle_input(&InputEvent::PointerMove(PointerEvent {
        detail: aqua_core::PointerDetail::NOT_REPORTED,
        position: hovered.center(),
        contact: 0,
        kind: PointerKind::Mouse,
        buttons: 0,
    }));
    editor_aqua::ui::kit::live::advance(app, std::time::Instant::now(), true);
    app.build_frame().unwrap();
    let plan = planner.plan(app.scene(), &runs, viewport, SCALE, LastLowering::SETTLED);
    let Plan::Regions(regions) = plan else {
        panic!("hovering one button repainted the whole window");
    };
    let hovered_area = hovered.w * hovered.h * SCALE * SCALE;
    let repainted: f32 = regions.iter().map(|region| region.w * region.h).sum();
    assert!(
        repainted >= hovered_area,
        "the hover never repainted: {regions:?}"
    );
    assert!(
        repainted < viewport.w * viewport.h * SCALE * SCALE * 0.1,
        "hovering one button repainted {regions:?}"
    );
}

#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the fixture provides a flat backdrop to isolate the panel shadow"
)]
fn the_settings_shadow_fades_onto_the_backdrop_below_the_panel() {
    use aqua_ui::{AlignItems, JustifyContent, style::Style};
    use editor_aqua::ui::theme::ThemeMode;
    use test_support::editor::shell::render_region;

    let size = Size::new(720.0, 480.0);
    let theme = ArtisanTheme::for_mode(ThemeMode::Light);
    let panel = general_dialog(size, theme, &SettingsController::default()).build_panel(size);
    let backdrop = Container::column()
        .width(size.w)
        .height(size.h)
        .fill(theme.colors.background.to_paint())
        .style(
            Style::new()
                .align(AlignItems::CENTER)
                .justify(JustifyContent::CENTER),
        )
        .child(panel)
        .child(
            Container::new()
                .width(2.0)
                .height(32.0)
                .build()
                .with_key("below-settings"),
        )
        .build();
    let strip = render_region(size, backdrop, "below-settings");
    let near = strip[(0, 1)];
    let far = strip[(0, strip.height() - 1)];
    assert!(
        near[0] < far[0],
        "the shadow stops at the frame, near {near:?}, far {far:?}"
    );
}

#[test]
fn scroll_fades_stay_inside_the_settings_page_and_behind_its_outline() {
    use editor_aqua::ui::{scroll_edge::Hidden, theme::ThemeMode};
    use test_support::editor::shell::render_region;

    let size = Size::new(720.0, 480.0);
    let theme = ArtisanTheme::for_mode(ThemeMode::Dark);
    let paint = |hidden| {
        let controller = SettingsController::default();
        controller.scroll_edges.restore(Hidden {
            above: hidden,
            below: hidden,
        });
        let panel = general_dialog(size, theme, &controller).build_panel(size);
        render_region(size, panel, "settings-main-scroll")
    };
    let idle = paint(0.0);
    let faded = paint(100.0);
    let (w, h) = idle.dimensions();
    let content = (w / 2, h - 6);
    assert_ne!(
        idle[content], faded[content],
        "the bottom fade must cover content"
    );
    for point in [
        (w - 1, 0),
        (0, h - 1),
        (w - 1, h - 1),
        (w - 24, 1),
        (w - 24, h - 2),
    ] {
        assert_eq!(
            idle[point], faded[point],
            "the scroll fade changed the page frame at {point:?}"
        );
    }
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

#[test]
fn a_loading_thread_does_not_rebuild_settings_behind_an_open_dropdown() {
    use aqua::Application;
    use editor_aqua::core::{EditorFiles, SettingsSection};
    use editor_aqua::shell::{
        application::{NotificationStart, ShellApplication},
        rebuild_stats::take_tally,
        root::RootViews,
    };
    use std::time::Duration;
    use test_support::clock::ManualClock;
    use test_support::editor::shell::{Motion, ThreadShell, headless, window_id};
    use test_support::editor::ui::click;

    let clock = ManualClock::starting_at(1_700_000_000_000);
    let mut opened = ThreadShell::open_at(
        "settings-host",
        "pending-thread",
        Motion::Full,
        clock.clock(),
    );
    let window = opened.window("Settings");
    let mut runtime = headless(window.clone());
    let mut app = ShellApplication::new(
        EditorFiles {
            dir: opened.directory.path().join("settings"),
        },
        opened.resources,
        RootViews::default(),
    );
    app.notifications_start = NotificationStart::Disabled;
    app.shell = opened.shell;
    app.shell
        .core
        .navigate(Screen::Settings(SettingsPage::Section(
            SettingsSection::Appearance,
        )));
    let id = window_id();
    runtime.dispatch_start(&mut app, id);
    for _ in 0..10 {
        runtime.dispatch_wake(&mut app, id);
        runtime.dispatch_window_requests(&mut app);
        runtime.draw_ready(&mut app, runtime.clock());
        app.build_scene(&window, runtime.clock());
        if app.ui.ui().find_debug_selector("settings-zoom").is_some() {
            break;
        }
    }
    runtime.dispatch_frame_completed(&mut app, id, 1);
    app.ui.ui_mut().build_frame().unwrap();
    assert!(
        app.ui
            .ui()
            .find_debug_selector("conversation-loading")
            .is_some()
    );
    click(app.ui.ui_mut(), "settings-zoom");
    runtime.dispatch_wake(&mut app, id);
    app.ui.ui_mut().build_frame().unwrap();
    assert!(
        app.zoom_popup
            .as_ref()
            .is_some_and(|popup| popup.is_open(app.ui.ui()))
    );
    clock.advance(Duration::from_secs(2));
    runtime.dispatch_frame_completed(&mut app, id, 2);
    take_tally();
    runtime.dispatch_frame_completed(&mut app, id, 3);
    let tally = take_tally();
    assert_eq!(
        tally.rebuilds, 0,
        "Settings rebuilt for {:?}",
        tally.reasons
    );
}
