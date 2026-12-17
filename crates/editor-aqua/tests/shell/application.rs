use super::dialogs::started;
use aqua::Application;
use aqua::prelude::{InputEvent, ObservedWindowState, WindowOptions};
use aqua_core::{Key, KeyEvent, Modifiers, NamedKey};

fn observed(id: aqua::prelude::AquaWindowId) -> ObservedWindowState {
    let mut size = WindowOptions::default().inner_size;
    size.width = 800.0;
    size.height = 600.0;
    ObservedWindowState::new(id, "test".into(), size)
}

#[test]
fn the_accessibility_revision_holds_still_until_the_tree_changes() {
    let (mut aqua, mut app, id, _directory) = started();
    let window = observed(id);
    app.prepare_accessibility(&window, aqua.clock());
    app.build_scene(&window, aqua.clock());
    let settled = app
        .a11y_revision_for(id)
        .expect("the editor window reports an accessibility revision");
    app.prepare_accessibility(&window, aqua.clock());
    app.build_scene(&window, aqua.clock());
    assert_eq!(
        app.a11y_revision_for(id),
        Some(settled),
        "an unchanged frame skips the accessibility snapshot"
    );
    let tab = KeyEvent {
        key: Key::Named(NamedKey::Tab),
        modifiers: Modifiers::default(),
        repeat: false,
    };
    aqua.dispatch_input(&mut app, id, &InputEvent::KeyDown(tab));
    aqua.dispatch_input(&mut app, id, &InputEvent::KeyUp(tab));
    app.prepare_accessibility(&window, aqua.clock());
    app.build_scene(&window, aqua.clock());
    assert_ne!(
        app.a11y_revision_for(id),
        Some(settled),
        "moving focus publishes a fresh snapshot"
    );
}

#[test]
fn assistive_tech_hears_the_editor_window_in_english() {
    let (aqua, mut app, id, _directory) = started();
    let window = observed(id);
    app.prepare_accessibility(&window, aqua.clock());
    app.build_scene(&window, aqua.clock());
    let (root, _, nodes) = app.a11y_nodes_for(id).expect("editor semantic tree");
    let root = nodes
        .iter()
        .find(|node| node.semantic.node == root)
        .expect("the root is in the tree");
    assert_eq!(root.semantic.language.as_deref(), Some("en"));
}

#[test]
fn assistive_tech_reads_the_editor_window_by_name() {
    let (aqua, mut app, id, _directory) = started();
    let window = observed(id);
    app.prepare_accessibility(&window, aqua.clock());
    app.build_scene(&window, aqua.clock());
    let (root, _, nodes) = app.a11y_nodes_for(id).expect("editor semantic tree");
    let root = nodes
        .iter()
        .find(|node| node.semantic.node == root)
        .expect("the root is in the tree");
    assert_eq!(root.semantic.label, "Artisan Editor");
}

#[test]
fn closing_the_sidebar_keeps_a_frame_due_until_the_rail_is_in_place() {
    use editor_aqua::core::EditorFiles;
    use editor_aqua::frame::sidebar::{COLLAPSED_WIDTH, OPEN_WIDTH, RESIZE};
    use editor_aqua::frame::view::SIDEBAR;
    use editor_aqua::shell::application::{SectionViews, ShellApplication};
    use editor_aqua::shell::root::RootViews;
    use std::time::Duration;
    use test_support::clock::ManualClock;
    use test_support::editor::shell::{Motion, ThreadShell, headless};

    let clock = ManualClock::starting_at(1_700_000_000_000);
    let mut opened = ThreadShell::open_at("host", "thread", Motion::Full, clock.clock());
    opened.workspace().conversation_mut().landing = None;
    let mut window = opened.window("sidebar");
    window.inner_size.width = 1400.0;
    opened.resources.ui.set_viewport(1400.0, 700.0, 1.0);
    let mut runtime = headless(window.clone());
    let mut app = ShellApplication::new(
        EditorFiles {
            dir: opened.directory.path().join("editor"),
        },
        opened.resources,
        RootViews::default(),
    );
    app.shell = opened.shell;
    let ui = app.ui.ui_mut();
    let element = app.views.build(&mut app.shell, ui, &window).unwrap();
    ui.mount(|_| element).unwrap();
    ui.build_frame().unwrap();
    app.mounted = true;
    let width = |ui: &aqua::UiApp| {
        let node = editor_aqua::shell::wheel::keyed_node(ui, SIDEBAR).unwrap();
        ui.tree().visual_rect(node).unwrap().w
    };
    runtime.dispatch_input(
        &mut app,
        window.id,
        &InputEvent::KeyDown(KeyEvent {
            key: Key::Char('b'),
            modifiers: Modifiers::CONTROL,
            repeat: false,
        }),
    );
    let step = Duration::from_millis(40);
    clock.advance(step);
    let frame = runtime.clock() + step;
    runtime.draw_ready(&mut app, frame);
    app.prepare_accessibility(&window, frame);
    let next = app.build_scene(&window, frame);
    let middle = width(app.ui.ui());
    assert!(middle > COLLAPSED_WIDTH && middle < OPEN_WIDTH, "{middle}");
    assert!(
        next.is_some_and(|at| at <= frame),
        "sidebar stopped at {middle}"
    );
    let (_, _, controls) = app.a11y_nodes_for(window.id).unwrap();
    assert_eq!(
        controls
            .iter()
            .filter(|node| node.semantic.role == aqua_core::Role::Button
                && node.semantic.label == "Marketplace")
            .count(),
        1,
        "only one set of sidebar destinations should be available during collapse"
    );
    clock.advance(RESIZE.duration);
    let end = frame + RESIZE.duration;
    runtime.draw_ready(&mut app, end);
    app.build_scene(&window, end);
    assert!((width(app.ui.ui()) - COLLAPSED_WIDTH).abs() < 1.0);
    assert!(!app.views.glide_active());
}

#[test]
fn folding_and_closing_the_duo_keep_the_open_thread_and_its_reply_box_in_place() {
    use aqua::prelude::WindowEvent;
    use aqua_protocol::{Band, BarEdge, Bend, ControlBar, Fold, Posture, ViewInsets};
    use editor_aqua::core::EditorFiles;
    use editor_aqua::shell::application::{SectionViews, ShellApplication};
    use editor_aqua::shell::root::RootViews;
    use std::time::Duration;
    use test_support::clock::ManualClock;
    use test_support::editor::shell::{Motion, ThreadShell, headless};

    let posture = |bend| Posture {
        bar: Some(ControlBar {
            edge: BarEdge::Right,
            width: 84.0,
            clear: Band {
                start: 124.0,
                end: 635.0,
            },
        }),
        fold: Some(Fold::Upright(
            Band {
                start: 455.5,
                end: 495.5,
            },
            bend,
        )),
    };
    let closed = Posture {
        fold: None,
        ..posture(Bend::Flat)
    };
    let clock = ManualClock::starting_at(1_700_000_000_000);
    let mut opened = ThreadShell::open_at("host", "thread", Motion::Full, clock.clock());
    opened.workspace().conversation_mut().landing = None;
    let mut window = opened.window("duo");
    window.inner_size.width = 951.0;
    window.inner_size.height = 669.0;
    opened.resources.ui.set_viewport(951.0, 669.0, 1.0);
    let mut runtime = headless(window.clone());
    let mut app = ShellApplication::new(
        EditorFiles {
            dir: opened.directory.path().join("editor"),
        },
        opened.resources,
        RootViews::default(),
    );
    app.shell = opened.shell;
    let ui = app.ui.ui_mut();
    let element = app.views.build(&mut app.shell, ui, &window).unwrap();
    ui.mount(|_| element).unwrap();
    ui.build_frame().unwrap();
    app.mounted = true;
    runtime.dispatch_window_event(
        &mut app,
        window.id,
        &WindowEvent::InsetsChanged(
            window.id,
            ViewInsets {
                right: 84.0,
                bottom: 34.0,
                ..ViewInsets::NONE
            },
        ),
    );
    let mut frame = runtime.clock();
    let mut pose = |posture| {
        runtime.dispatch_window_event(
            &mut app,
            window.id,
            &WindowEvent::PostureChanged(window.id, posture),
        );
        let step = Duration::from_millis(16);
        clock.advance(step);
        frame += step;
        runtime.draw_ready(&mut app, frame);
        app.build_scene(&window, frame);
        ["thread-workspace", "composer-prompt-scroll"].map(|key| {
            let node = editor_aqua::shell::wheel::keyed_node(app.ui.ui(), key)
                .unwrap_or_else(|| panic!("{key} is on screen"));
            (node, app.ui.ui().tree().rect(node).unwrap().w)
        })
    };
    let flat = pose(posture(Bend::Flat));
    let bent = pose(posture(Bend::Bent));
    let shut = pose(closed);
    for ((flat, bent), shut) in flat.into_iter().zip(bent).zip(shut) {
        assert_eq!(flat.0, bent.0);
        assert_eq!(flat.0, shut.0);
        test_support::assert_near!(bent.1, flat.1);
    }
}
