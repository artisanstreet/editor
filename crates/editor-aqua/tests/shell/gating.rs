use aqua::prelude::{
    AquaWindowId, InputEvent, ObservedWindowState, Point, PointerEvent, WindowEvent, WindowOptions,
};
use aqua::{AppCtx, Aqua, AquaConfig, UiApp};
use aqua_core::PointerKind;
use aqua_ui::element::{Container, Element, Text};
use editor_aqua::core::EditorFiles;
use editor_aqua::shell::{
    application::{SectionViews, ShellApplication},
    host::{Shell, ShellResources},
    refresh::{Cause, Invalidation, Outcome, Section},
};
use std::{cell::Cell, rc::Rc};

#[derive(Default)]
struct Fixture {
    builds: Rc<Cell<usize>>,
    change: Rc<Cell<bool>>,
    focused: Rc<Cell<bool>>,
}

fn settled(core: &editor_aqua::core::Core) -> bool {
    let account = core.account();
    core.pending_work() == 0
        && !account.reading_local_forge()
        && matches!(
            account.phase(),
            editor_aqua::core::AccountPhase::Authenticated { verified: true, .. }
        )
}

#[test]
fn update_reasons_are_collected_without_profiling_and_drained_once() {
    use editor_aqua::shell::rebuild_stats;
    rebuild_stats::take_notes();
    assert!(!rebuild_stats::note("ignored", false));
    rebuild_stats::note("anim_clock", true);
    rebuild_stats::note("anim_clock", true);
    let causes = rebuild_stats::take_notes();
    assert_eq!(causes, ["anim_clock"]);
    assert_eq!(rebuild_stats::take_notes(), <[&str; 0]>::default());
}

#[derive(Default)]
struct RefreshFixture {
    builds: usize,
    refreshed: Vec<Section>,
    causes: Vec<Cause>,
    transcript: Option<Outcome>,
}

impl SectionViews for RefreshFixture {
    fn input(
        &mut self,
        _: &mut Shell,
        _: &mut UiApp,
        _: &mut AppCtx<'_>,
        _: AquaWindowId,
        _: &InputEvent,
        _: bool,
    ) -> Invalidation {
        Invalidation::default()
    }

    fn wake(
        &mut self,
        _: &mut Shell,
        _: &mut UiApp,
        _: &mut AppCtx<'_>,
        _: AquaWindowId,
    ) -> Invalidation {
        Invalidation::default()
    }

    fn build(
        &mut self,
        _: &mut Shell,
        _: &mut UiApp,
        _: &ObservedWindowState,
    ) -> Result<Element, editor_aqua::shell::application::BuildError> {
        self.builds += 1;
        Ok(Container::new()
            .width(180.0)
            .height(32.0)
            .build()
            .with_key("composer-model"))
    }

    fn refresh(
        &mut self,
        _: &mut Shell,
        _: &mut UiApp,
        _: &ObservedWindowState,
        section: Section,
    ) -> Outcome {
        self.refreshed.push(section);
        self.transcript
            .filter(|_| section == Section::Transcript)
            .unwrap_or(Outcome::Refreshed)
    }

    fn frame_completed(
        &mut self,
        _: &mut Shell,
        _: &mut UiApp,
        _: &mut AppCtx<'_>,
        _: AquaWindowId,
        _: u64,
    ) -> Invalidation {
        let mut invalidation = Invalidation::default();
        for cause in self.causes.drain(..) {
            invalidation.note(cause, true);
        }
        invalidation
    }
}

#[test]
fn opening_the_model_picker_keeps_the_workspace_mounted_across_frames() {
    use editor_aqua::composer::{picker::Menu, view::PopupKind};
    use test_support::editor::shell::{Motion, ThreadShell, headless, window_id};
    let mut opened = ThreadShell::open("picker-host", "picker-thread", Motion::Full);
    let mut runtime = headless(opened.window("picker"));
    let mut app = ShellApplication::new(
        EditorFiles {
            dir: opened.directory.path().join("picker"),
        },
        opened.resources,
        RefreshFixture::default(),
    );
    app.shell = opened.shell;
    app.initial = None;
    app.notifications_start = editor_aqua::shell::application::NotificationStart::Disabled;
    app.shell
        .core
        .navigate(editor_aqua::core::Screen::NewThread {
            host: opened.host.id.clone(),
            project: None,
        });
    let workspace = app.shell.entry.workspace_mut().unwrap();
    workspace.sync_composer(&app.shell.core, app.ui.ui_mut());
    let id = window_id();
    runtime.dispatch_start(&mut app, id);
    app.ui.ui_mut().build_frame().unwrap();
    let composer = app.shell.entry.workspace().unwrap().composer().unwrap();
    composer.controller.borrow_mut().picker.menu = Some(Menu::Model);
    app.views.causes = vec![Cause::ComposerState];
    runtime.dispatch_frame_completed(&mut app, id, 1);
    app.ui.ui_mut().build_frame().unwrap();
    let picker = |app: &ShellApplication<RefreshFixture>| {
        app.shell
            .entry
            .workspace()
            .unwrap()
            .composer()
            .unwrap()
            .popup_root(PopupKind::Model, app.ui.ui())
            .expect("the model picker is open")
    };
    let popup = picker(&app);
    let layout = app.ui.ui().tree().layout_version();
    let builds = app.views.builds;
    for sequence in 2..=4 {
        runtime.dispatch_frame_completed(&mut app, id, sequence);
        assert_eq!(picker(&app), popup);
        assert_eq!(
            app.ui.ui().tree().layout_version(),
            layout,
            "the opening animation should only change paint"
        );
        assert_eq!(
            app.views.builds, builds,
            "moving a popup should leave the workspace alone"
        );
    }
}

#[test]
fn section_updates_avoid_window_rebuilds_and_structural_ones_name_what_to_rebuild() {
    let directory = tempfile::tempdir().unwrap();
    let files = EditorFiles {
        dir: directory.path().to_owned(),
    };
    let resources = ShellResources::new(1.0).unwrap();
    let mut app = ShellApplication::new(files.clone(), resources, RefreshFixture::default());
    let mut core = test_support::editor::core::test_core(&files.dir);
    core.set_image_assets(app.shell.images().clone());
    app.shell.core = core;
    app.shell.entry.sync(&app.shell.core);
    let mut aqua = Aqua::new(AquaConfig {
        headless: true,
        ..AquaConfig::default()
    })
    .unwrap();
    let id = AquaWindowId::new(1).unwrap();
    aqua.add_headless_window(ObservedWindowState::new(
        id,
        "refresh".into(),
        WindowOptions::default().inner_size,
    ));
    aqua.dispatch_start(&mut app, id);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !settled(&app.shell.core) {
        assert!(std::time::Instant::now() < deadline);
        aqua.dispatch_wake(&mut app, id);
        std::thread::yield_now();
    }
    app.views.refreshed.clear();
    let base = app.views.builds;
    let mut frame = 0;
    let mut complete = |app: &mut ShellApplication<RefreshFixture>, causes: Vec<Cause>| {
        frame += 1;
        app.views.causes = causes;
        aqua.dispatch_frame_completed(app, id, frame);
        std::mem::take(&mut app.views.refreshed)
    };
    for (causes, sections) in [
        (
            vec![Cause::SidebarTick, Cause::AfterLayout, Cause::LayoutMotion],
            vec![Section::Transcript, Section::Sidebar],
        ),
        (vec![Cause::SidebarResize], vec![Section::SidebarFrame]),
        (
            vec![Cause::SidebarResize, Cause::WorkClock],
            vec![Section::SidebarFrame, Section::Transcript],
        ),
        (
            vec![Cause::Viewport, Cause::Rows],
            vec![Section::Transcript],
        ),
        (vec![Cause::Titlebar], vec![Section::Header]),
    ] {
        assert_eq!(complete(&mut app, causes.clone()), sections, "{causes:?}");
        assert_eq!(app.views.builds, base, "{causes:?} rebuilt the window");
    }
    for (answer, sections, builds) in [
        (Outcome::NotMounted, vec![Section::Transcript], base),
        (
            Outcome::Structural(Section::Page),
            vec![Section::Transcript, Section::Page],
            base,
        ),
        (
            Outcome::Structural(Section::Workspace),
            vec![Section::Transcript],
            base + 1,
        ),
    ] {
        app.views.transcript = Some(answer);
        assert_eq!(complete(&mut app, vec![Cause::AfterLayout]), sections);
        assert_eq!(app.views.builds, builds, "{answer:?}");
    }
}

impl SectionViews for Fixture {
    fn build(
        &mut self,
        _: &mut Shell,
        _: &mut UiApp,
        _: &ObservedWindowState,
    ) -> Result<Element, editor_aqua::shell::application::BuildError> {
        self.builds.set(self.builds.get() + 1);
        Ok(Container::new()
            .child(
                Text::new("Search")
                    .build()
                    .with_key("marketplace-search")
                    .debug_selector("marketplace-search")
                    .focusable(true),
            )
            .build())
    }

    fn input(
        &mut self,
        _: &mut Shell,
        _: &mut UiApp,
        _: &mut AppCtx<'_>,
        _: AquaWindowId,
        _: &InputEvent,
        _: bool,
    ) -> Invalidation {
        let mut invalidation = Invalidation::default();
        invalidation.note(Cause::WindowGeometry, self.change.replace(false));
        invalidation
    }

    fn wake(
        &mut self,
        _: &mut Shell,
        ui: &mut UiApp,
        _: &mut AppCtx<'_>,
        _: AquaWindowId,
    ) -> Invalidation {
        self.focused.set(
            ui.find_debug_selector("marketplace-search")
                .is_some_and(|node| ui.tree().focused() == Some(node)),
        );
        Invalidation::default()
    }
}

#[test]
fn rebuilds_follow_state_changes_and_effect_only_focus_is_applied() {
    let directory = tempfile::tempdir().unwrap();
    let files = EditorFiles {
        dir: directory.path().to_owned(),
    };
    let builds = Rc::new(Cell::new(0));
    let change = Rc::new(Cell::new(false));
    let focused = Rc::new(Cell::new(false));
    let views = Fixture {
        builds: Rc::clone(&builds),
        change: Rc::clone(&change),
        focused: Rc::clone(&focused),
    };
    let resources = ShellResources::new(1.0).unwrap();
    let mut app = ShellApplication::new(files.clone(), resources, views);
    let mut core = test_support::editor::core::test_core(&files.dir);
    core.set_image_assets(app.shell.images().clone());
    app.shell.core = core;
    app.shell.entry.sync(&app.shell.core);
    let mut aqua = Aqua::new(AquaConfig {
        headless: true,
        ..AquaConfig::default()
    })
    .unwrap();
    let id = AquaWindowId::new(1).unwrap();
    let mut size = WindowOptions::default().inner_size;
    size.width = 800.0;
    size.height = 600.0;
    aqua.add_headless_window(ObservedWindowState::new(id, "test".into(), size));
    aqua.dispatch_start(&mut app, id);
    assert_eq!(builds.get(), 1);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !settled(&app.shell.core) {
        assert!(
            std::time::Instant::now() < deadline,
            "Core startup did not settle"
        );
        aqua.dispatch_wake(&mut app, id);
        std::thread::yield_now();
    }
    builds.set(1);
    let pointer = InputEvent::PointerMove(PointerEvent {
        detail: aqua_core::PointerDetail::NOT_REPORTED,
        contact: 0,
        kind: PointerKind::Mouse,
        position: Point::new(700.0, 500.0),
        buttons: 0,
    });
    for iteration in 0..4 {
        aqua.dispatch_input(&mut app, id, &pointer);
        assert_eq!(builds.get(), 1, "pointer input {iteration} rebuilt");
        aqua.dispatch_wake(&mut app, id);
        assert_eq!(builds.get(), 1, "empty wake {iteration} rebuilt");
    }
    assert_eq!(builds.get(), 1);
    app.shell.entry.workspace().unwrap().marketplace_emit()(
        editor_aqua::marketplace::view::ViewAction::FocusSearch,
    );
    aqua.dispatch_wake(&mut app, id);
    assert_eq!(builds.get(), 1);
    aqua.dispatch_wake(&mut app, id);
    assert!(focused.get());
    assert_eq!(builds.get(), 1);
    change.set(true);
    aqua.dispatch_input(&mut app, id, &pointer);
    assert_eq!(builds.get(), 2);
    app.shell
        .core
        .set_setting("font_set", serde_json::json!("system"))
        .expect("the font setting saves");
    aqua.dispatch_wake(&mut app, id);
    assert_eq!(builds.get(), 3);
    app.shell
        .core
        .set_setting("font_set", serde_json::json!("system"))
        .expect("the font setting saves");
    aqua.dispatch_wake(&mut app, id);
    assert_eq!(builds.get(), 3);
    size.width = 900.0;
    aqua.dispatch_window_event(&mut app, id, &WindowEvent::Resized(id, size));
    assert_eq!(builds.get(), 4);
}

struct ShortcutFixture {
    root: editor_aqua::shell::root::RootViews,
    editor: editor_aqua::ui::text::mount::EditorController,
    clear_focus: Rc<Cell<bool>>,
}

impl SectionViews for ShortcutFixture {
    fn build(
        &mut self,
        shell: &mut Shell,
        _: &mut UiApp,
        _: &ObservedWindowState,
    ) -> Result<Element, editor_aqua::shell::application::BuildError> {
        Ok(self.editor.element_with_notice_keyed(
            "shortcut-editor",
            editor_aqua::ui::text::Mode::SingleLine,
            &shell.preferences.theme(),
            "",
            false,
            false,
        ))
    }

    fn mounted(&mut self, _: &mut Shell, ui: &mut UiApp, _: &mut AppCtx<'_>, _: AquaWindowId) {
        ui.focus_key("shortcut-editor");
    }

    fn input(
        &mut self,
        shell: &mut Shell,
        ui: &mut UiApp,
        ctx: &mut AppCtx<'_>,
        window: AquaWindowId,
        input: &InputEvent,
        consumed: bool,
    ) -> Invalidation {
        self.root.input(shell, ui, ctx, window, input, consumed)
    }

    fn wake(
        &mut self,
        shell: &mut Shell,
        ui: &mut UiApp,
        ctx: &mut AppCtx<'_>,
        window: AquaWindowId,
    ) -> Invalidation {
        if self.clear_focus.replace(false) {
            ui.tree_mut().set_focused(None);
        }
        self.root.wake(shell, ui, ctx, window)
    }
}

#[test]
fn editor_word_left_consumes_alt_left_before_workspace_back() {
    let directory = tempfile::tempdir().unwrap();
    let files = EditorFiles {
        dir: directory.path().to_owned(),
    };
    let clear_focus = Rc::new(Cell::new(false));
    let editor = editor_aqua::ui::text::mount::EditorController::new(
        editor_aqua::ui::text::Editor::new("", editor_aqua::ui::text::Mode::SingleLine),
        |_| {},
    );
    let views = ShortcutFixture {
        root: editor_aqua::shell::root::RootViews::default(),
        editor,
        clear_focus: Rc::clone(&clear_focus),
    };
    let mut app = ShellApplication::new(files.clone(), ShellResources::new(1.0).unwrap(), views);
    let mut core = test_support::editor::core::test_core(&files.dir);
    core.set_image_assets(app.shell.images().clone());
    core.navigate(editor_aqua::core::Screen::Usage);
    app.shell.core = core;
    app.shell.entry.sync(&app.shell.core);
    let mut aqua = Aqua::new(AquaConfig {
        headless: true,
        ..AquaConfig::default()
    })
    .unwrap();
    let id = AquaWindowId::new(2).unwrap();
    let size = WindowOptions::default().inner_size;
    aqua.add_headless_window(ObservedWindowState::new(id, "test".into(), size));
    aqua.dispatch_start(&mut app, id);
    let key = InputEvent::KeyDown(aqua_core::KeyEvent {
        key: aqua_core::Key::Named(aqua_core::NamedKey::Left),
        modifiers: aqua_core::Modifiers::ALT,
        repeat: false,
    });
    aqua.dispatch_input(&mut app, id, &key);
    assert_eq!(app.shell.core.screen(), &editor_aqua::core::Screen::Usage);
    clear_focus.set(true);
    aqua.dispatch_wake(&mut app, id);
    aqua.dispatch_input(&mut app, id, &key);
    assert_eq!(app.shell.core.screen(), &editor_aqua::core::Screen::Home);
}

#[derive(Default)]
struct HoverFixture {
    visible: bool,
    refresh: bool,
}

fn hover_row(theme: &editor_aqua::ui::theme::ArtisanTheme, key: &str) -> Element {
    use editor_aqua::ui::kit::{Hover, live};
    live::track(
        Container::new()
            .width(200.0)
            .height(40.0)
            .child(live::layer(Hover::Neutral, theme, 8.0, false))
            .build()
            .with_key(key.to_owned()),
    )
}

impl SectionViews for HoverFixture {
    fn build(
        &mut self,
        shell: &mut Shell,
        _: &mut UiApp,
        _: &ObservedWindowState,
    ) -> Result<Element, editor_aqua::shell::application::BuildError> {
        let theme = shell.preferences.theme();
        Ok(Container::new()
            .width(200.0)
            .height(200.0)
            .layout("column")
            .child(hover_row(&theme, "hover-first"))
            .child(hover_row(&theme, "hover-second"))
            .build())
    }

    fn mounted(&mut self, _: &mut Shell, ui: &mut UiApp, _: &mut AppCtx<'_>, _: AquaWindowId) {
        ui.set_viewport(800.0, 600.0, 1.0);
        ui.build_frame().unwrap();
    }

    fn input(
        &mut self,
        _: &mut Shell,
        ui: &mut UiApp,
        ctx: &mut AppCtx<'_>,
        _: AquaWindowId,
        _: &InputEvent,
        _: bool,
    ) -> Invalidation {
        ui.host_mut().motion_mut().set_reduced_motion(
            aqua_ui::motion::ReducedMotion::Reduce,
            ctx.now().as_secs_f64(),
        );
        Invalidation::default()
    }

    fn wake(
        &mut self,
        _: &mut Shell,
        ui: &mut UiApp,
        _: &mut AppCtx<'_>,
        _: AquaWindowId,
    ) -> Invalidation {
        ui.build_frame().unwrap();
        let row = ui
            .tree()
            .sole_node_with_key(aqua_ui::tree::hash_key(aqua_ui::element::Key::from(
                "hover-first",
            )))
            .unwrap();
        let target = ui.tree().rect(row).unwrap().inflate(-1.0);
        self.visible = ui.scene().ordered().any(|(_, item)| {
            matches!(item, aqua_core::DisplayItem::Vector { bounds, .. } if *bounds == target)
        });
        let mut invalidation = Invalidation::default();
        invalidation.note(Cause::WindowGeometry, std::mem::take(&mut self.refresh));
        invalidation
    }
}

#[test]
fn hover_input_updates_without_any_render_completion() {
    let directory = tempfile::tempdir().unwrap();
    let files = EditorFiles {
        dir: directory.path().to_owned(),
    };
    let resources = ShellResources::new(1.0).unwrap();
    let mut app = ShellApplication::new(files.clone(), resources, HoverFixture::default());
    let mut core = test_support::editor::core::test_core(&files.dir);
    core.set_image_assets(app.shell.images().clone());
    app.shell.core = core;
    app.shell.entry.sync(&app.shell.core);
    let mut aqua = Aqua::new(AquaConfig {
        headless: true,
        ..AquaConfig::default()
    })
    .unwrap();
    let id = AquaWindowId::new(1).unwrap();
    aqua.add_headless_window(ObservedWindowState::new(
        id,
        "hover".into(),
        WindowOptions::default().inner_size,
    ));
    aqua.dispatch_start(&mut app, id);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !settled(&app.shell.core) {
        assert!(
            std::time::Instant::now() < deadline,
            "Core startup did not settle"
        );
        aqua.dispatch_wake(&mut app, id);
        std::thread::yield_now();
    }
    aqua.dispatch_wake(&mut app, id);
    let pointer = |y| {
        InputEvent::PointerMove(PointerEvent {
            detail: aqua_core::PointerDetail::NOT_REPORTED,
            contact: 0,
            kind: PointerKind::Mouse,
            position: Point::new(20.0, y),
            buttons: 0,
        })
    };
    aqua.dispatch_input(&mut app, id, &pointer(20.0));
    aqua.dispatch_wake(&mut app, id);
    assert!(
        app.views.visible,
        "first hover must paint without a completion callback"
    );
    app.views.refresh = true;
    aqua.dispatch_wake(&mut app, id);
    aqua.dispatch_wake(&mut app, id);
    assert!(
        app.views.visible,
        "a refresh under a stationary pointer must preserve the highlight"
    );
    aqua.dispatch_input(&mut app, id, &pointer(60.0));
    aqua.dispatch_wake(&mut app, id);
    assert!(
        !app.views.visible,
        "moving rows must hide the old highlight"
    );
    aqua.dispatch_input(&mut app, id, &pointer(120.0));
    aqua.dispatch_wake(&mut app, id);
    assert!(
        !app.views.visible,
        "leaving must hide without a completion callback"
    );
    aqua.dispatch_input(&mut app, id, &pointer(20.0));
    aqua.dispatch_wake(&mut app, id);
    assert!(
        app.views.visible,
        "reentering must paint without a completion callback"
    );
}

#[test]
fn the_reduce_motion_setting_outlasts_a_system_preference_change() {
    use aqua::prelude::{OsPreferences, PrefState};
    use aqua_ui::motion::ReducedMotion;

    let directory = tempfile::tempdir().unwrap();
    let files = EditorFiles {
        dir: directory.path().to_owned(),
    };
    let resources = ShellResources::new(1.0).unwrap();
    let mut app = ShellApplication::new(files.clone(), resources, Fixture::default());
    app.shell.core = test_support::editor::core::test_core(&files.dir);
    let mut aqua = Aqua::new(AquaConfig {
        headless: true,
        ..AquaConfig::default()
    })
    .unwrap();
    let id = AquaWindowId::new(1).unwrap();
    let size = WindowOptions::default().inner_size;
    aqua.add_headless_window(ObservedWindowState::new(id, "test".into(), size));
    aqua.dispatch_start(&mut app, id);
    let mut motion_with = |setting: serde_json::Value, system: PrefState| {
        app.shell
            .core
            .set_setting("reduced_motion", setting)
            .expect("the motion setting saves");
        aqua.dispatch_wake(&mut app, id);
        let preferences = OsPreferences {
            reduce_motion: system,
            ..OsPreferences::fallback()
        };
        aqua.dispatch_window_event(
            &mut app,
            id,
            &WindowEvent::PreferencesChanged(id, preferences),
        );
        app.ui.ui().host().motion().reduced_motion()
    };

    assert_eq!(
        motion_with(true.into(), PrefState::Off),
        ReducedMotion::Reduce
    );
    assert_eq!(
        motion_with(false.into(), PrefState::On),
        ReducedMotion::Full
    );
    assert_eq!(
        motion_with(serde_json::Value::Null, PrefState::On),
        ReducedMotion::Reduce
    );
    assert_eq!(
        motion_with(serde_json::Value::Null, PrefState::Off),
        ReducedMotion::Full
    );
}
