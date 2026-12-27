use aqua_core::{InputEvent, Key, KeyEvent, Modifiers, NamedKey};
use artisan_api::EngineId;
use editor_aqua::core::{Screen, SettingsPage, SettingsSection};
use editor_aqua::gallery::{GalleryViews, inventory};
use editor_aqua::shell::application::{NotificationStart, SectionViews, ShellApplication};
use editor_aqua::shell::root::RootViews;
use test_support::clock::ManualClock;
use test_support::editor::shell::{Motion, ThreadShell};
use test_support::editor::{
    shell::{headless, window_id},
    ui::click,
};

fn open() -> (
    ThreadShell,
    aqua::prelude::ObservedWindowState,
    GalleryViews,
) {
    let clock = ManualClock::starting_at(1_700_000_000_000);
    let mut opened = ThreadShell::open_at(
        "gallery-host",
        "gallery-thread",
        Motion::Reduced,
        clock.clock(),
    );
    let window = opened.window("gallery");
    let mut gallery = GalleryViews::new(RootViews::default(), true);
    let element = gallery
        .build(&mut opened.shell, &mut opened.resources.ui, &window)
        .expect("the gallery wraps the Editor root");
    opened
        .resources
        .ui
        .mount(|_| element)
        .expect("mount the gallery");
    opened
        .resources
        .ui
        .build_frame()
        .expect("lay out the gallery");
    (opened, window, gallery)
}

#[test]
fn the_panel_mounts_and_switches_representative_views() {
    let (opened, window, mut gallery) = open();
    let ThreadShell {
        mut shell,
        mut resources,
        ..
    } = opened;
    assert!(
        resources.ui.find_debug_selector("gallery-panel").is_some(),
        "the floating gallery selector is mounted"
    );
    for (entry, expected) in [
        ("view-marketplace", Some(Screen::Marketplace)),
        ("view-computers", Some(Screen::Computers)),
        ("view-usage", Some(Screen::Usage)),
        (
            "settings-appearance",
            Some(Screen::Settings(SettingsPage::Section(
                SettingsSection::Appearance,
            ))),
        ),
        (
            "settings-model-options",
            Some(Screen::Settings(SettingsPage::Section(
                SettingsSection::ModelOptions,
            ))),
        ),
        (
            "settings-notifications",
            Some(Screen::Settings(SettingsPage::Section(
                SettingsSection::Notifications,
            ))),
        ),
        (
            "settings-antigravity",
            Some(Screen::Settings(SettingsPage::Engine(
                EngineId::Antigravity,
            ))),
        ),
        ("view-home", None),
    ] {
        assert!(gallery.activate(&mut shell, entry), "{entry} activates");
        match expected {
            Some(expected) => {
                assert_eq!(shell.core.screen(), &expected, "{entry} opens its screen");
            }
            None => assert!(
                matches!(shell.core.screen(), Screen::Home | Screen::NewThread { .. }),
                "{entry} lands on Home or the new-thread page"
            ),
        }
        let element = gallery
            .build(&mut shell, &mut resources.ui, &window)
            .expect("the gallery rebuilds for the new screen");
        resources.ui.refresh(vec![element]).expect("refresh");
        resources.ui.build_frame().expect("lay out");
    }
    assert!(
        resources.ui.find_debug_selector("gallery-panel").is_some(),
        "the selector survives navigation"
    );
}

#[test]
fn overlays_and_the_catalog_reach_real_state() {
    let (opened, window, mut gallery) = open();
    let ThreadShell {
        mut shell,
        mut resources,
        ..
    } = opened;
    assert!(gallery.activate(&mut shell, "overlay-palette"));
    assert_eq!(gallery.shown().selected, Some("overlay-palette"));
    assert!(gallery.activate(&mut shell, "overlay-inspector"));
    assert_eq!(gallery.shown().selected, Some("overlay-inspector"));
    assert!(gallery.activate(&mut shell, "design-buttons"));
    assert_eq!(gallery.shown().catalog, Some("design-buttons"));
    let element = gallery
        .build(&mut shell, &mut resources.ui, &window)
        .expect("the catalog builds");
    resources.ui.refresh(vec![element]).expect("refresh");
    resources.ui.build_frame().expect("lay out");
    assert!(
        resources.ui.find_debug_selector("gallery-stage").is_some(),
        "the component catalog is shown"
    );
    assert!(gallery.activate(&mut shell, "view-marketplace"));
    let next = gallery
        .build(&mut shell, &mut resources.ui, &window)
        .unwrap();
    resources.ui.refresh(vec![next]).unwrap();
    resources.ui.build_frame().unwrap();
    assert_eq!(shell.core.screen(), &Screen::Marketplace);
    assert!(resources.ui.find_debug_selector("gallery-stage").is_none());
}

fn gallery_shell(
    directory: &tempfile::TempDir,
    resources: editor_aqua::shell::host::ShellResources,
    shell: editor_aqua::shell::host::Shell,
) -> ShellApplication<GalleryViews> {
    let mut app = ShellApplication::new(
        editor_aqua::core::EditorFiles {
            dir: directory.path().join("gallery"),
        },
        resources,
        GalleryViews::new(RootViews::default(), true),
    );
    app.shell = shell;
    app.initial = None;
    app.notifications_start = NotificationStart::Disabled;
    app
}

fn alt(key: Key) -> InputEvent {
    InputEvent::KeyDown(KeyEvent {
        key,
        modifiers: Modifiers::ALT,
        repeat: false,
    })
}

#[test]
fn a_resized_gallery_keeps_search_and_the_filtered_result_on_screen() {
    use test_support::editor::ui::layout_bounds;

    let (mut opened, mut window, mut gallery) = open();
    let ui = &mut opened.resources.ui;
    window.inner_size.width = 320.0;
    window.inner_size.height = 410.0;
    ui.set_viewport(320.0, 410.0, 1.0);
    let root = gallery.build(&mut opened.shell, ui, &window).unwrap();
    ui.refresh(vec![root]).unwrap();
    ui.build_frame().unwrap();
    let in_view = |bounds: aqua_core::Rect| {
        assert!(
            bounds.x >= 0.0
                && bounds.right() <= 320.0
                && bounds.y >= 0.0
                && bounds.bottom() <= 410.0,
            "gallery control is off screen after resizing: {bounds:?}"
        );
    };
    in_view(layout_bounds(ui, "gallery-hide"));
    in_view(layout_bounds(ui, "gallery-search"));
    click(ui, "gallery-search");
    gallery.pre_input(
        &mut opened.shell,
        ui,
        &InputEvent::TextInput {
            text: "marketplace".into(),
        },
        aqua::Instant::ZERO,
    );
    assert_eq!(gallery.shown().query, "marketplace");
    let filtered = gallery.build(&mut opened.shell, ui, &window).unwrap();
    ui.refresh(vec![filtered]).unwrap();
    ui.build_frame().unwrap();
    in_view(layout_bounds(ui, "gallery-entry-view-marketplace"));
    click(ui, "gallery-search-clear");
    assert!(gallery.shown().query.is_empty());
}

#[cfg(not(any(target_os = "macos", target_arch = "wasm32", target_os = "ios")))]
#[test]
fn the_gallery_leaves_the_window_controls_clear_in_a_short_window() {
    let (mut opened, mut window, mut gallery) = open();
    let ui = &mut opened.resources.ui;
    for (width, height) in [(320.0, 480.0), (720.0, 480.0), (845.0, 410.0)] {
        window.inner_size.width = f64::from(width);
        window.inner_size.height = f64::from(height);
        ui.set_viewport(width, height, 1.0);
        for (entry, key) in [
            ("view-thread", "gallery-hide"),
            ("design-buttons", "gallery-stage"),
        ] {
            assert!(gallery.activate(&mut opened.shell, entry));
            let root = gallery.build(&mut opened.shell, ui, &window).unwrap();
            ui.refresh(vec![root]).unwrap();
            ui.build_frame().unwrap();
            let close = ui
                .find_debug_selector("artisan-desktop-titlebar-close")
                .unwrap();
            let bar = ui.tree().visual_rect(close).unwrap();
            let panel = ui
                .tree()
                .visual_rect(test_support::editor::ui::node_with_key(ui, key))
                .unwrap();
            assert!(
                panel.y >= bar.bottom(),
                "{entry} at {width}×{height} covers Close: {panel:?} over {bar:?}"
            );
        }
    }
}

#[test]
fn resizing_the_gallery_leaves_whole_rows_above_the_footer() {
    use test_support::editor::ui::node_with_key;

    let (mut opened, mut window, mut gallery) = open();
    let ui = &mut opened.resources.ui;
    for height in [280_u16, 320, 390, 410, 480, 550, 720] {
        let height = f32::from(height);
        window.inner_size.width = 560.0;
        window.inner_size.height = f64::from(height);
        ui.set_viewport(560.0, height, 1.0);
        let root = gallery.build(&mut opened.shell, ui, &window).unwrap();
        ui.refresh(vec![root]).unwrap();
        ui.build_frame().unwrap();
        let bounds = |key: &str| ui.tree().visual_rect(node_with_key(ui, key)).unwrap();
        let list = bounds("gallery-list");
        let mut shown = 0;
        for entry in inventory::of_tab(inventory::Tab::Views, "") {
            let row = bounds(&format!("gallery-entry-{}", entry.id));
            if row.intersect(list).h > 0.0 {
                shown += 1;
                assert!(
                    row.y >= list.y && row.bottom() <= list.bottom(),
                    "gallery cuts {} at {height}: {row:?} in {list:?}",
                    entry.label
                );
            }
        }
        assert!(shown > 0);
    }
}

#[test]
fn keyboard_navigation_scrolls_the_gallery_to_the_highlight() {
    use test_support::editor::ui::node_with_key;

    let mut opened = ThreadShell::open("gallery-host", "gallery-thread", Motion::Reduced);
    let mut runtime = headless(opened.window("gallery"));
    let mut app = gallery_shell(&opened.directory, opened.resources, opened.shell);
    runtime.dispatch_start(&mut app, window_id());
    app.ui.ui_mut().build_frame().unwrap();
    for (step, direction) in [(1, NamedKey::Up), (2, NamedKey::Down)] {
        runtime.dispatch_input(&mut app, window_id(), &alt(Key::Named(direction)));
        runtime.dispatch_frame_completed(&mut app, window_id(), step);
        app.ui.ui_mut().build_frame().unwrap();
        let selected = app.views.shown().selected.expect("highlight a result");
        let ui = app.ui.ui();
        let bounds = |id: &str| ui.tree().visual_rect(node_with_key(ui, id)).unwrap();
        let list = bounds("gallery-list");
        let highlight = bounds(&format!("gallery-entry-{selected}"));
        assert!(
            highlight.y >= list.y && highlight.bottom() <= list.bottom(),
            "{selected} highlighted at {highlight:?} outside {list:?}"
        );
    }
}

#[test]
fn the_gallery_launcher_leaves_the_sign_in_card_unobstructed() {
    use test_support::editor::ui::node_with_key;
    let (mut opened, mut window, mut gallery) = open();
    let directory = tempfile::tempdir().unwrap();
    let (mut shell, _updates) = editor_aqua::shell::host::Shell::new(
        editor_aqua::core::EditorFiles {
            dir: directory.path().to_owned(),
        },
        opened.shell.images().clone(),
    );
    shell.entry.sync(&shell.core);
    let ui = &mut opened.resources.ui;
    click(ui, "gallery-hide");
    window.inner_size.width = 320.0;
    window.inner_size.height = 440.0;
    ui.set_viewport(320.0, 440.0, 1.0);
    let root = gallery.build(&mut shell, ui, &window).unwrap();
    ui.refresh(vec![root]).unwrap();
    ui.build_frame().unwrap();
    let bounds = |key: &str| ui.tree().visual_rect(node_with_key(ui, key)).unwrap();
    let button = bounds("gallery-open");
    let card = bounds("artisan-sign-in-card");
    assert!(
        !button.overlaps(card),
        "Gallery {button:?} covers sign-in {card:?}"
    );
    click(ui, "gallery-open");
    let root = gallery.build(&mut shell, ui, &window).unwrap();
    ui.refresh(vec![root]).unwrap();
    ui.build_frame().unwrap();
    assert!(ui.find_debug_selector("gallery-panel").is_some());
}

#[test]
fn the_collapsed_gallery_can_reopen_without_covering_send() {
    use test_support::editor::ui::node_with_key;

    let (mut opened, mut window, mut gallery) = open();
    let ui = &mut opened.resources.ui;
    assert!(gallery.activate(&mut opened.shell, "view-thread"));
    click(ui, "gallery-hide");
    window.inner_size.width = 320.0;
    window.inner_size.height = 550.0;
    ui.set_viewport(320.0, 550.0, 1.0);
    let root = gallery.build(&mut opened.shell, ui, &window).unwrap();
    ui.refresh(vec![root]).unwrap();
    ui.build_frame().unwrap();
    let gallery_button = ui
        .tree()
        .visual_rect(node_with_key(ui, "gallery-open"))
        .unwrap();
    let send = ui
        .tree()
        .visual_rect(ui.find_debug_selector("composer-send").unwrap())
        .unwrap();
    assert!(
        !gallery_button.overlaps(send),
        "Gallery {gallery_button:?} covers Send {send:?}"
    );
    click(ui, "gallery-open");
    let root = gallery.build(&mut opened.shell, ui, &window).unwrap();
    ui.refresh(vec![root]).unwrap();
    ui.build_frame().unwrap();
    assert!(
        ui.tree()
            .visual_rect(node_with_key(ui, "gallery-hide"))
            .is_some()
    );
}

#[test]
fn the_gallery_button_clears_the_shimmer_card_in_portrait_and_landscape() {
    use test_support::editor::ui::node_with_key;

    let (mut opened, mut window, mut gallery) = open();
    let ui = &mut opened.resources.ui;
    click(ui, "gallery-hide");
    assert!(gallery.activate(&mut opened.shell, "content-shimmer"));
    for (width, height) in [(320.0, 550.0), (845.0, 410.0)] {
        window.inner_size.width = f64::from(width);
        window.inner_size.height = f64::from(height);
        ui.set_viewport(width, height, 1.0);
        let root = gallery.build(&mut opened.shell, ui, &window).unwrap();
        ui.refresh(vec![root]).unwrap();
        ui.build_frame().unwrap();
        let bounds = |key: &str| ui.tree().visual_rect(node_with_key(ui, key)).unwrap();
        let card = bounds("gallery-shimmer-card");
        let button = bounds("gallery-open");
        assert!(card.bottom() <= height && button.bottom() <= height);
        assert!(
            button.bottom() <= card.y || button.y >= card.bottom(),
            "samples at {card:?} reach the button at {button:?}"
        );
    }
    click(ui, "gallery-open");
    let root = gallery.build(&mut opened.shell, ui, &window).unwrap();
    ui.refresh(vec![root]).unwrap();
    ui.build_frame().unwrap();
    assert!(
        ui.tree()
            .visual_rect(node_with_key(ui, "gallery-search"))
            .is_some()
    );
}

#[test]
fn the_narrow_catalog_keeps_the_last_button_and_key_inside_their_row() {
    use test_support::editor::ui::node_with_key;

    let (mut opened, mut window, mut gallery) = open();
    let ui = &mut opened.resources.ui;
    window.inner_size.width = 320.0;
    window.inner_size.height = 640.0;
    ui.set_viewport(320.0, 640.0, 1.0);
    for (entry, control) in [
        ("design-key", "specimen-key-wide"),
        ("design-buttons", "design-button-disabled-Primary"),
    ] {
        assert!(gallery.activate(&mut opened.shell, entry));
        let root = gallery.build(&mut opened.shell, ui, &window).unwrap();
        ui.refresh(vec![root]).unwrap();
        ui.build_frame().unwrap();
        let node = node_with_key(ui, control);
        let tree = ui.tree();
        let row = tree.get(node).unwrap().parent.unwrap();
        let container = tree.visual_rect(row).unwrap();
        let button = tree.visual_rect(node).unwrap();
        assert!(
            button.w > 0.0 && button.x >= container.x && button.right() <= container.right(),
            "{control} crosses the row edge: {button:?} in {container:?}"
        );
    }
}

#[test]
fn focused_gallery_search_opens_the_highlighted_result() {
    let mut opened = ThreadShell::open("gallery-host", "gallery-thread", Motion::Reduced);
    let mut runtime = headless(opened.window("gallery"));
    let mut app = gallery_shell(&opened.directory, opened.resources, opened.shell);
    runtime.dispatch_start(&mut app, window_id());
    app.ui.ui_mut().build_frame().unwrap();
    click(app.ui.ui_mut(), "gallery-search");
    for event in [
        alt(Key::Char('3')),
        alt(Key::Named(NamedKey::Down)),
        alt(Key::Named(NamedKey::Down)),
    ] {
        runtime.dispatch_input(&mut app, window_id(), &event);
    }
    let highlight = app.views.shown().selected.expect("a highlighted design");
    runtime.dispatch_input(&mut app, window_id(), &alt(Key::Named(NamedKey::Enter)));
    runtime.dispatch_frame_completed(&mut app, window_id(), 1);
    app.ui.ui_mut().build_frame().unwrap();
    assert_eq!(app.views.shown().catalog, Some(highlight));
    assert!(app.ui.ui().find_debug_selector("gallery-stage").is_some());

    runtime.dispatch_input(&mut app, window_id(), &alt(Key::Named(NamedKey::Escape)));
    click(app.ui.ui_mut(), "gallery-tab-Views");
    runtime.dispatch_input(&mut app, window_id(), &alt(Key::Named(NamedKey::Enter)));
    runtime.dispatch_frame_completed(&mut app, window_id(), 2);
    app.ui.ui_mut().build_frame().unwrap();
    assert_eq!(app.views.shown().tab, inventory::Tab::Views);
    assert!(app.ui.ui().find_debug_selector("gallery-stage").is_none());
}

#[test]
fn hiding_gallery_search_releases_typed_text() {
    let (mut opened, _, mut gallery) = open();
    let ui = &mut opened.resources.ui;
    click(ui, "gallery-search");
    let text = |s: &str| InputEvent::TextInput { text: s.into() };
    let now = aqua::Instant::ZERO;
    assert_eq!(
        gallery.pre_input(&mut opened.shell, ui, &text("icon"), now),
        Some(true)
    );
    click(ui, "gallery-hide");
    gallery.pre_input(&mut opened.shell, ui, &text("next"), now);
    assert_eq!(gallery.shown().query, "icon");
}

#[test]
fn the_gallery_only_reports_open_pickers_that_display_options() {
    use editor_aqua::composer::view::PopupKind;
    use test_support::editor::shell::recovered;

    for (entry, kind, option, anchor, menu) in [
        (
            "overlay-model-picker",
            PopupKind::Model,
            "Every setting",
            "composer-model",
            "composer-model-menu",
        ),
        (
            "overlay-project-picker",
            PopupKind::Project,
            "New project",
            "composer-project",
            "composer-project-menu",
        ),
    ] {
        let mut opened = ThreadShell::open("gallery-host", "gallery-thread", Motion::Reduced);
        let mut runtime = headless(opened.window("gallery"));
        let mut app = gallery_shell(&opened.directory, opened.resources, opened.shell);
        assert!(
            !app.views.activate(&mut app.shell, entry),
            "missing thread metadata"
        );
        app.shell.core.navigate(Screen::NewThread {
            host: opened.host.id.clone(),
            project: None,
        });
        let engine = test_support::editor::forge::every_setting_engine();
        let data = app.shell.core.host_mut(&opened.host.id).unwrap();
        data.engines.insert(engine.engine, engine);
        for seq in 0..=12 {
            let id = if seq == 0 {
                artisan_api::ProjectId::scratch()
            } else {
                artisan_api::ProjectId(format!("project-{seq}"))
            };
            data.projects.insert(
                id.clone(),
                artisan_api::Project {
                    id,
                    name: format!("Project {seq}"),
                    path: format!("/projects/{seq}"),
                    seq,
                    created_at: 0,
                    removed: false,
                },
            );
        }
        let workspace = app.shell.entry.workspace_mut().unwrap();
        workspace.sync_composer(&app.shell.core, app.ui.ui_mut());
        let composer = workspace.composer().unwrap();
        recovered(composer.controller.borrow().session.as_ref().unwrap());
        runtime.dispatch_start(&mut app, window_id());
        app.ui.ui_mut().build_frame().unwrap();
        assert!(app.views.activate(&mut app.shell, entry));
        runtime.dispatch_input(&mut app, window_id(), &alt(Key::Named(NamedKey::Enter)));
        runtime.dispatch_frame_completed(&mut app, window_id(), 1);
        app.ui.ui_mut().build_frame().unwrap();
        let owner = app.shell.entry.workspace().unwrap().composer().unwrap();
        let panel = owner
            .popup_root(kind, app.ui.ui())
            .unwrap_or_else(|| panic!("{entry} opens the requested menu"));
        let tree = app.ui.ui().tree();
        assert!(tree.traverse().into_iter().any(|node| tree.is_within(node, panel)
            && tree.get(node).is_some_and(|record| matches!(&record.kind, aqua_ui::tree::NodeKind::Text(text) if text.text()==option))),
            "{entry} displays {option}");
        assert!(
            app.ui.ui().find_debug_selector("gallery-panel").is_none(),
            "{entry} leaves the picker preview unobstructed"
        );
        assert_picker_resizes(&mut runtime, &mut app, anchor, menu);
    }
}

fn assert_picker_resizes(
    runtime: &mut aqua::Aqua,
    app: &mut ShellApplication<GalleryViews>,
    anchor_key: &str,
    menu_key: &str,
) {
    use aqua::prelude::{WindowEvent, WindowOptions};
    use test_support::editor::ui::node_with_key;
    let mut size = WindowOptions::default().inner_size;
    for (width, height) in [
        (720.0, 480.0),
        (568.0, 320.0),
        (390.0, 640.0),
        (320.0, 550.0),
        (844.0, 390.0),
        (1440.0, 968.0),
        (560.0, 280.0),
    ] {
        size.width = width;
        size.height = height;
        runtime.dispatch_window_event(app, window_id(), &WindowEvent::Resized(window_id(), size));
        runtime.dispatch_frame_completed(app, window_id(), 3);
        app.ui
            .ui_mut()
            .build_frame()
            .expect("paint the resized picker");
        let ui = app.ui.ui();
        if menu_key == "composer-host-menu" {
            for key in ["composer-model", "composer-project", "composer-host"] {
                assert_picker_label(ui, key);
            }
        }
        let menu = ui
            .tree()
            .visual_rect(node_with_key(ui, menu_key))
            .expect("the menu remains mounted");
        let anchor = ui
            .tree()
            .visual_rect(node_with_key(ui, anchor_key))
            .expect("the composer tab remains mounted");
        let button = ui
            .tree()
            .visual_rect(node_with_key(ui, "gallery-open"))
            .expect("the Gallery shortcut remains mounted");
        assert!(
            menu.y >= button.bottom()
                && menu.bottom() <= ui.viewport().h
                && (menu.bottom() <= anchor.y || menu.y >= anchor.bottom()),
            "{width}×{height}: {menu:?} must clear {button:?} and {anchor:?}"
        );
    }
}

fn assert_picker_label(ui: &aqua::UiApp, key: &str) {
    let tree = ui.tree();
    let picker = test_support::editor::ui::node_with_key(ui, key);
    let text = tree
        .traverse()
        .into_iter()
        .find(|&node| {
            tree.is_within(node, picker)
                && matches!(
                    tree.get(node).map(|record| &record.kind),
                    Some(aqua_ui::tree::NodeKind::Text(text)) if !text.text().is_empty()
                )
        })
        .expect("a picker with a label");
    let label = tree.visual_rect(text).expect("a visible picker label");
    assert!(
        label.w > label.h,
        "{key} at {label:?} must show more than an ellipsis"
    );
}

#[test]
fn machine_choices_scroll_past_the_first_screen() {
    use editor_aqua::composer::picker::Menu;
    use test_support::editor::core::{connect_client, local_client};
    use test_support::net::SilentListener;

    let mut opened = ThreadShell::open("gallery-host", "gallery-thread", Motion::Reduced);
    let mut runtime = headless(opened.window("gallery"));
    let mut app = gallery_shell(&opened.directory, opened.resources, opened.shell);
    let engine = test_support::editor::forge::every_setting_engine();
    app.shell
        .core
        .host_mut(&opened.host.id)
        .unwrap()
        .engines
        .insert(engine.engine, engine);
    let forge = SilentListener::bind();
    for n in 1..=5 {
        let name = format!("machine-{n}");
        let (config, client) = local_client(&name, &name, &name, &forge.address().to_string());
        connect_client(&mut app.shell.core, &config, client);
    }
    app.shell.core.navigate(Screen::NewThread {
        host: opened.host.id.clone(),
        project: None,
    });
    runtime.dispatch_start(&mut app, window_id());
    app.ui.ui_mut().build_frame().unwrap();
    let owner = app.shell.entry.workspace().unwrap().composer().unwrap();
    let host = app.shell.core.host(&opened.host.id).unwrap();
    owner.controller.borrow_mut().open_picker(Menu::Host, host);
    let last = app.shell.core.hosts().last().unwrap().1.id.clone();
    check_scrollable_picker(
        &mut runtime,
        &mut app,
        "composer-host",
        "composer-host-menu",
        &format!("composer-host-{last}"),
    );
}

#[test]
fn mentioned_threads_scroll_past_the_first_screen() {
    use test_support::editor::forge::{every_setting_engine, thread};

    let mut opened = ThreadShell::open("gallery-host", "gallery-thread", Motion::Reduced);
    let mut runtime = headless(opened.window("gallery"));
    let mut app = gallery_shell(&opened.directory, opened.resources, opened.shell);
    app.shell.core.navigate(Screen::NewThread {
        host: opened.host.id.clone(),
        project: None,
    });
    let engine = every_setting_engine();
    let host = app.shell.core.host_mut(&opened.host.id).unwrap();
    host.engines.insert(engine.engine, engine);
    for n in 1..=14 {
        let chat = thread(&format!("chat{n:02}"), n, n);
        host.threads.insert(chat.id.clone(), chat);
    }
    let workspace = app.shell.entry.workspace_mut().unwrap();
    workspace.sync_composer(&app.shell.core, app.ui.ui_mut());
    let composer = workspace.composer().unwrap();
    test_support::editor::shell::recovered(composer.controller.borrow().session.as_ref().unwrap());
    runtime.dispatch_start(&mut app, window_id());
    app.ui.ui_mut().build_frame().unwrap();
    {
        let owner = app.shell.entry.workspace().unwrap().composer().unwrap();
        let mut controller = owner.controller.borrow_mut();
        controller.editor.borrow_mut().set_text("@chat");
        controller.editor.borrow_mut().set_selection(5..5, false);
        controller.mentions.sync("@chat", 5);
        assert_eq!(controller.mentions.rows.len(), 14);
    }
    runtime.dispatch_input(&mut app, window_id(), &alt(Key::Char('2')));
    runtime.dispatch_frame_completed(&mut app, window_id(), 0);
    app.ui.ui_mut().build_frame().unwrap();
    check_scrollable_picker(
        &mut runtime,
        &mut app,
        "composer-tab-card-body",
        "composer-mention-menu",
        "composer-mention-row-13",
    );
}

fn check_scrollable_picker(
    runtime: &mut aqua::Aqua,
    app: &mut ShellApplication<GalleryViews>,
    anchor: &str,
    menu: &str,
    last: &str,
) {
    use test_support::editor::ui::node_with_key;

    runtime.dispatch_input(
        app,
        window_id(),
        &InputEvent::KeyDown(KeyEvent {
            key: Key::Char('g'),
            modifiers: Modifiers::CONTROL,
            repeat: false,
        }),
    );
    runtime.dispatch_frame_completed(app, window_id(), 1);
    app.ui
        .ui_mut()
        .build_frame()
        .expect("paint the open picker");
    assert_picker_resizes(runtime, app, anchor, menu);
    let ui = app.ui.ui_mut();
    let bounds = ui
        .tree()
        .visual_rect(node_with_key(ui, menu))
        .expect("the menu remains visible");
    let choice = node_with_key(ui, last);
    assert!(
        ui.tree()
            .visual_rect(choice)
            .expect("the last option is laid out")
            .bottom()
            > bounds.bottom(),
        "{last} starts outside the short menu"
    );
    ui.handle_input(&InputEvent::Scroll {
        source: aqua_core::ScrollSource::Wheel,
        phase: aqua_core::ScrollPhase::NotReported,
        at: bounds.center(),
        delta: aqua_core::ScrollDelta::Pixels { x: 0.0, y: 2000.0 },
    });
    ui.build_frame().expect("scroll the menu");
    let row = ui.tree().visual_rect(choice).expect("a final option");
    assert!(
        row.y >= bounds.y && row.bottom() <= bounds.bottom(),
        "{last} at {row:?} must be reachable in {bounds:?}"
    );
}

#[test]
fn the_inventory_separates_design_from_content() {
    let components = inventory::of_tab(inventory::Tab::Components, "");
    assert!(
        components
            .iter()
            .any(|entry| entry.group == "Design Components")
    );
    assert!(components.iter().any(|entry| entry.group == "Components"));
    let settings = inventory::of_tab(inventory::Tab::Views, "settings");
    assert!(settings.iter().all(|entry| entry.group == "Settings"));
    assert_eq!(
        inventory::of_tab(inventory::Tab::Views, "no such thing").len(),
        0
    );
}
