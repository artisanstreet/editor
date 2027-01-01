#[path = "root/computers.rs"]
mod computers;
#[path = "root/desktop_session.rs"]
mod desktop_session;
#[path = "root/project_icons.rs"]
mod project_icons;
#[path = "root/refreshes.rs"]
mod refreshes;
#[path = "root/touch.rs"]
mod touch;
#[path = "root/transcript.rs"]
mod transcript;

use artisan_api::ItemId;
use editor_aqua::conversation::fold::{Row, Slot};
use editor_aqua::conversation::presentation::BodyKey;
use editor_aqua::core::Screen;
use editor_aqua::shell::application::SectionViews;
use editor_aqua::shell::refresh::{Outcome, Section};
use editor_aqua::shell::root::RootViews;
use std::sync::Arc;
use test_support::clock::ManualClock;
use test_support::editor::shell::{Motion, RootFrames, ThreadShell, headless, window_id};
use test_support::editor::ui::text_opacity;
use test_support::items::{assistant_reply, item, user_message};

fn replies(opened: &mut ThreadShell, count: u64) {
    show_replies(opened, (0..count).map(|index| format!("Reply {index}.")));
}

fn show_replies(opened: &mut ThreadShell, texts: impl IntoIterator<Item = String>) {
    let thread = opened.thread.clone();
    let conversation = opened.workspace().conversation_mut();
    for (index, text) in (0..).zip(texts) {
        let reply = Arc::new(item(
            format!("reply-{index}"),
            thread.clone(),
            index + 1,
            assistant_reply(text),
        ));
        conversation.rows.make_mut().push((
            Row::Text {
                id: reply.id.clone(),
                slot: Slot::Prose,
                block: 0,
                run: None,
            },
            1,
        ));
        conversation
            .view
            .as_mut()
            .unwrap()
            .context
            .make_mut()
            .insert(reply.id.clone(), reply);
    }
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one landing scenario walked step by step"
)]
fn landing_completion_rebuilds_hidden_transcript_before_subtree_refresh() {
    for (motion, expire) in [
        (Motion::Reduced, false),
        (Motion::Full, false),
        (Motion::Full, true),
    ] {
        let clock = ManualClock::starting_at(1_700_000_000_000);
        let mut opened =
            ThreadShell::open_at("landing-host", "landing-thread", motion, clock.clock());
        let window = opened.window("landing");
        let item = Arc::new(item(
            "landing-message",
            opened.thread.clone(),
            1,
            user_message("Loaded transcript message"),
        ));
        let ThreadShell {
            mut shell,
            mut resources,
            ..
        } = opened;
        let workspace = shell.entry.workspace_mut().unwrap();
        workspace
            .conversation_mut()
            .view
            .as_mut()
            .unwrap()
            .apply_page(
                editor_aqua::conversation::viewport::Fetch::Tail,
                artisan_api::ItemsPage {
                    items: vec![item.as_ref().clone()],
                    runs: Vec::new(),
                    more: false,
                    work: Vec::new(),
                },
            );
        workspace.conversation_mut().rows.make_mut().push((
            Row::Text {
                id: item.id.clone(),
                slot: Slot::Text(editor_aqua::conversation::fold::TextSection::User),
                block: 0,
                run: None,
            },
            1,
        ));
        workspace.conversation_mut().landing =
            Some(editor_aqua::conversation::controller::Landing::Settling {
                since: shell.core.clock().now(),
            });
        let mut root = RootViews::default();
        let element = root.build(&mut shell, &mut resources.ui, &window).unwrap();
        resources.ui.mount(|_| element).unwrap();
        resources.ui.build_frame().unwrap();
        let transcript_opacity =
            |ui: &mut aqua::UiApp| text_opacity(ui, "Loaded transcript message");
        test_support::assert_near!(
            transcript_opacity(&mut resources.ui),
            0.0,
            "landing must initially hide loaded rows"
        );
        if expire {
            clock.advance(std::time::Duration::from_secs(60));
            let conversation = shell.entry.workspace_mut().unwrap().conversation_mut();
            assert!(conversation.expire_landing());
            assert!(conversation.is_landing());
        } else if motion == Motion::Full {
            clock.advance(std::time::Duration::from_millis(500));
        }
        let mut runtime = headless(window.clone());
        for frame in 1..=3 {
            runtime.dispatch_frame_completed(
                &mut RootFrames {
                    root: &mut root,
                    shell: &mut shell,
                    ui: &mut resources.ui,
                },
                window_id(),
                frame,
            );
            let conversation = shell.entry.workspace_mut().unwrap().conversation_mut();
            assert_eq!(conversation.is_landing(), frame < 3);
            if frame == 1 {
                resources.ui.set_viewport(913.0, 667.0, 1.0);
            }
            resources.ui.build_frame().unwrap();
            test_support::assert_near!(transcript_opacity(&mut resources.ui), 0.0);
        }
        assert_eq!(
            root.refresh(&mut shell, &mut resources.ui, &window, Section::Transcript),
            Outcome::Structural(Section::Page),
            "a landing transition must rebuild the page, not only the inner list"
        );
        let element = root.build(&mut shell, &mut resources.ui, &window).unwrap();
        resources.ui.refresh(vec![element]).unwrap();
        resources.ui.build_frame().unwrap();
        test_support::assert_near!(
            transcript_opacity(&mut resources.ui),
            1.0,
            "the next rebuilt scene must expose loaded rows"
        );
        assert_eq!(
            root.refresh(&mut shell, &mut resources.ui, &window, Section::Transcript),
            Outcome::Refreshed,
            "visible transcripts must still allow ordinary subtree refreshes"
        );
        resources.ui.build_frame().unwrap();
        test_support::assert_near!(
            transcript_opacity(&mut resources.ui),
            1.0,
            "later subtree refreshes must preserve visible scene text"
        );
        runtime.dispatch_frame_completed(
            &mut RootFrames {
                root: &mut root,
                shell: &mut shell,
                ui: &mut resources.ui,
            },
            window_id(),
            4,
        );
        let mut resized = window.clone();
        assert!(!root.resize_needs_rebuild(&shell, &resized));
        for (width, height) in [
            (980.0, 700.0),
            (960.0, 700.0),
            (960.0, 600.0),
            (1000.0, 700.0),
        ] {
            resized.inner_size.width = width;
            resized.inner_size.height = height;
            assert!(root.resize_needs_rebuild(&shell, &resized));
            resources.ui.set_viewport(
                test_support::float::narrow(width),
                test_support::float::narrow(height),
                1.0,
            );
            let element = root.build(&mut shell, &mut resources.ui, &resized).unwrap();
            resources.ui.refresh(vec![element]).unwrap();
            resources.ui.build_frame().unwrap();
            assert!(!root.resize_needs_rebuild(&shell, &resized));
            test_support::assert_near!(transcript_opacity(&mut resources.ui), 1.0);
        }
    }
}

#[test]
fn mounted_root_prepares_only_realized_bodies_and_releases_sources_on_navigation() {
    let mut opened = ThreadShell::open("root-host", "root-thread", Motion::Full);
    let workspace = opened.workspace();
    let document = workspace.selections().conversation();
    let markdown = std::rc::Rc::clone(workspace.markdown());
    replies(&mut opened, 1000);
    let window = opened.window("root");
    let ThreadShell {
        mut shell,
        mut resources,
        ..
    } = opened;
    let mut root = RootViews::default();
    let element = root.build(&mut shell, &mut resources.ui, &window).unwrap();
    test_support::editor::ui::mount(&mut resources.ui, element);
    let key = |index| BodyKey {
        item: ItemId(format!("reply-{index}")),
        slot: Slot::Prose,
    };
    assert!(markdown.borrow().projected_range(&key(0), 0).is_some());
    assert!(markdown.borrow().projected_range(&key(999), 0).is_none());
    let mounted = |ui: &aqua::UiApp| {
        ui.tree()
            .traverse()
            .into_iter()
            .filter_map(|node| {
                let aqua_ui::tree::NodeKind::Text(text) = &ui.tree().get(node)?.kind else {
                    return None;
                };
                text.selection_source
                    .as_ref()
                    .filter(|binding| binding.document == document)
                    .map(|binding| binding.slice.source)
            })
            .collect::<Vec<_>>()
    };
    let sources = mounted(&resources.ui);
    assert_ne!(
        sources,
        <[aqua_text::document::SelectionSourceId; 0]>::default()
    );
    assert!(sources.len() < 100);
    shell
        .entry
        .workspace_mut()
        .unwrap()
        .conversation_mut()
        .landing = None;
    rebuild(&mut root, &mut shell, &mut resources.ui, &window);
    assert_eq!(
        mounted(&resources.ui),
        sources,
        "revealing the thread should preserve the mounted text until scrolling"
    );
    let removed = ItemId("reply-0".into());
    let workspace = shell.entry.workspace_mut().unwrap();
    workspace
        .conversation_mut()
        .view
        .as_mut()
        .unwrap()
        .context
        .remove(&removed);
    workspace.conversation_mut().rows.make_mut().remove(0);
    rebuild(&mut root, &mut shell, &mut resources.ui, &window);
    assert!(markdown.borrow().projected_range(&key(0), 0).is_none());
    assert!(markdown.borrow().projected_range(&key(1), 0).is_some());
    shell.core.navigate(Screen::Home);
    let element = root.build(&mut shell, &mut resources.ui, &window).unwrap();
    resources.ui.refresh(vec![element]).unwrap();
    assert!(markdown.borrow().projected_range(&key(1), 0).is_none());
    for source in sources {
        assert!(
            !resources
                .ui
                .unregister_selection_source_in(document, source)
        );
    }
}

fn selection_work_of_leaving(lines: usize) -> (usize, usize) {
    use aqua_core::{InputEvent, Key, KeyEvent, Modifiers};

    let code: Vec<_> = (0..lines)
        .map(|line| format!("let value_{line} = {line};"))
        .collect();
    let mut opened = ThreadShell::open("code-host", "code-thread", Motion::Reduced);
    show_replies(&mut opened, [format!("```rust\n{}\n```", code.join("\n"))]);
    opened.workspace().conversation_mut().landing = None;
    let window = opened.window("code");
    let ThreadShell {
        mut shell,
        mut resources,
        ..
    } = opened;
    let ui = &mut resources.ui;
    ui.set_editing_conventions(aqua_core::EditingConventions::Mac);
    let mut root = RootViews::default();
    let element = root.build(&mut shell, ui, &window).unwrap();
    ui.mount(|_| element).unwrap();
    ui.build_frame().unwrap();

    let line = ui
        .tree()
        .traverse()
        .into_iter()
        .find(|node| {
            matches!(
                ui.tree().get(*node).map(|record| &record.kind),
                Some(aqua_ui::tree::NodeKind::Text(text)) if text.text().contains("value_0 ")
            )
        })
        .expect("the first line of code is on screen");
    assert!(ui.select_text(line, 0..3));
    ui.handle_input(&InputEvent::KeyDown(KeyEvent {
        key: Key::Char('a'),
        modifiers: Modifiers::LOGO,
        repeat: false,
    }));
    let copied = ui
        .selected_text()
        .expect("the whole code block is selected");
    assert_eq!(copied.lines().count(), lines);
    ui.build_frame().unwrap();

    shell.core.navigate(Screen::Home);
    let element = root.build(&mut shell, ui, &window).unwrap();
    ui.refresh(vec![element]).unwrap();
    ui.build_frame().unwrap();
    assert_eq!(ui.selected_text(), None);
    let work = ui.frame_work();
    (work.selection_order_updates, work.selection_paints)
}

#[test]
fn leaving_a_thread_releases_thousands_of_code_lines_in_one_pass() {
    let long = selection_work_of_leaving(4_000);
    assert_eq!(long.0, 1);
    assert_eq!(long, selection_work_of_leaving(1));
}

fn short_settings() -> (
    aqua::Aqua,
    editor_aqua::shell::application::ShellApplication<RootViews>,
    tempfile::TempDir,
) {
    use editor_aqua::core::{EditorFiles, SettingsPage};
    use editor_aqua::shell::application::{NotificationStart, ShellApplication};
    let mut opened = ThreadShell::open("settings-host", "settings-thread", Motion::Reduced);
    opened
        .shell
        .core
        .navigate(Screen::Settings(SettingsPage::General));
    let mut window = opened.window("settings");
    window.inner_size.height = 390.0;
    let mut runtime = headless(window);
    let mut app = ShellApplication::new(
        EditorFiles {
            dir: opened.directory.path().join("editor"),
        },
        editor_aqua::shell::host::ShellResources::for_runtime(&runtime, 1.0).unwrap(),
        RootViews::default(),
    );
    app.notifications_start = NotificationStart::Disabled;
    app.shell = opened.shell;
    app.initial = None;
    runtime.dispatch_start(&mut app, window_id());
    app.ui.ui_mut().build_frame().unwrap();
    runtime.dispatch_frame_completed(&mut app, window_id(), 1);
    app.ui.ui_mut().build_frame().unwrap();
    (runtime, app, opened.directory)
}

#[test]
fn settings_open_with_the_first_frame_of_a_window_that_starts_on_them() {
    use aqua_core::{Point, Rect, Size};
    use test_support::editor::shell::{crop, render_frame};
    use test_support::editor::ui::node_with_key;
    let (mut runtime, mut app, _directory) = short_settings();
    assert!(keyed(app.ui.ui(), "settings-dialog").is_some());
    let rail = node_with_key(app.ui.ui(), "settings-dialog-nav");
    let bounds = app.ui.ui().tree().visual_rect(rail).unwrap();
    let light = |runtime: &aqua::Aqua, ui: &aqua::UiApp, top| {
        let pixels = render_frame(runtime, ui, Size::new(1000.0, 390.0));
        let band = Rect::from_edges(bounds.x, top, bounds.right(), top + 4.0);
        crop(&pixels, band)
            .pixels()
            .map(|pixel| pixel[1])
            .max()
            .unwrap()
    };
    let row = bounds.y + 16.0;
    let normal = light(&runtime, app.ui.ui(), row);
    let ui = app.ui.ui_mut();
    ui.host_mut()
        .motion_mut()
        .set_reduced_motion(aqua_ui::motion::ReducedMotion::Reduce, 0.0);
    assert!(
        ui.tree_mut()
            .scroll_to(rail, Point::new(0.0, row - bounds.y))
    );
    ui.build_frame().unwrap();
    runtime.dispatch_frame_completed(&mut app, window_id(), 2);
    app.ui.ui_mut().build_frame().unwrap();
    let clipped = light(&runtime, app.ui.ui(), bounds.y);
    assert!(
        clipped < normal / 2,
        "navigation text stayed bright at the cut edge ({clipped} of {normal})"
    );
}

#[test]
fn tab_keeps_the_focused_settings_page_clear_of_both_scroll_fades() {
    use aqua_core::{InputEvent, Key, KeyEvent, Modifiers, NamedKey, Size};
    use test_support::editor::shell::{crop, render_frame};
    use test_support::editor::ui::node_with_key;
    let (mut runtime, mut app, _directory) = short_settings();
    let ui = app.ui.ui_mut();
    ui.host_mut()
        .motion_mut()
        .set_reduced_motion(aqua_ui::motion::ReducedMotion::Reduce, 0.0);
    assert!(ui.focus_key("settings-search"));
    let rail = node_with_key(ui, "settings-dialog-nav");
    let general = node_with_key(ui, "sidebar-settings-general");
    let memory = node_with_key(ui, "sidebar-settings-memory");
    let paint = |runtime: &aqua::Aqua, ui: &aqua::UiApp, bounds| {
        crop(&render_frame(runtime, ui, Size::new(1000.0, 390.0)), bounds)
    };
    let idle = paint(&runtime, ui, ui.tree().visual_rect(general).unwrap());
    let mut modifiers = Modifiers::NONE;
    for sequence in 2..=40 {
        let tab = KeyEvent {
            key: Key::Named(NamedKey::Tab),
            modifiers,
            repeat: false,
        };
        runtime.dispatch_input(&mut app, window_id(), &InputEvent::KeyDown(tab));
        runtime.dispatch_input(&mut app, window_id(), &InputEvent::KeyUp(tab));
        app.ui.ui_mut().build_frame().unwrap();
        runtime.dispatch_frame_completed(&mut app, window_id(), sequence);
        app.ui.ui_mut().build_frame().unwrap();
        let ui = app.ui.ui();
        let tree = ui.tree();
        let focused = tree.focused().expect("Tab keeps focus within Settings");
        let rect = tree.visual_rect(focused).unwrap();
        let clip = tree.visual_rect(rail).unwrap();
        assert!(
            rect.y >= clip.y && rect.bottom() <= clip.bottom(),
            "focused page {rect:?} extends outside {clip:?}"
        );
        if focused == memory || focused == general {
            let outline = paint(&runtime, ui, rect);
            let (w, h) = outline.dimensions();
            let top = outline[(w / 2, 0)];
            assert_ne!(
                top,
                idle[(w / 2, 0)],
                "missing focus border on the first page"
            );
            assert_eq!(
                top,
                outline[(w / 2, h - 1)],
                "the scroll fade covered a focus border at {rect:?}"
            );
            if focused == memory {
                modifiers = Modifiers::SHIFT;
            } else if modifiers == Modifiers::SHIFT {
                return;
            }
        }
    }
    panic!("Tab and Shift+Tab never completed a round trip from General to Memory");
}

#[test]
fn tail_controls_rebuild_the_page_only_when_visibility_changes() {
    let mut opened = ThreadShell::open("root-host", "root-thread", Motion::Reduced);
    opened.workspace().conversation_mut().landing = None;
    replies(&mut opened, 40);
    let window = opened.window("root");
    let ThreadShell {
        mut shell,
        mut resources,
        ..
    } = opened;
    let mut root = RootViews::default();
    let element = root.build(&mut shell, &mut resources.ui, &window).unwrap();
    test_support::editor::ui::mount(&mut resources.ui, element);
    let key = aqua_ui::tree::hash_key(aqua_ui::element::Key::from("jump-latest"));
    assert!(resources.ui.tree().sole_node_with_key(key).is_none());
    assert_eq!(
        root.refresh(&mut shell, &mut resources.ui, &window, Section::Transcript),
        Outcome::Refreshed
    );
    let workspace = shell.entry.workspace_mut().unwrap();
    workspace.conversation_mut().viewport(
        &shell.core,
        editor_aqua::conversation::viewport::Input::ScrolledAway {
            anchor: 1,
            through: 20,
        },
    );
    assert_eq!(
        root.refresh(&mut shell, &mut resources.ui, &window, Section::Transcript),
        Outcome::Structural(Section::Page)
    );
    rebuild(&mut root, &mut shell, &mut resources.ui, &window);
    assert!(resources.ui.tree().sole_node_with_key(key).is_some());
    let workspace = shell.entry.workspace_mut().unwrap();
    workspace.conversation_mut().viewport(
        &shell.core,
        editor_aqua::conversation::viewport::Input::ScrolledAway {
            anchor: 2,
            through: 21,
        },
    );
    assert_eq!(
        root.refresh(&mut shell, &mut resources.ui, &window, Section::Transcript),
        Outcome::Refreshed
    );
    let workspace = shell.entry.workspace_mut().unwrap();
    workspace.conversation_mut().viewport(
        &shell.core,
        editor_aqua::conversation::viewport::Input::BottomReached,
    );
    assert_eq!(
        root.refresh(&mut shell, &mut resources.ui, &window, Section::Transcript),
        Outcome::Structural(Section::Page)
    );
    rebuild(&mut root, &mut shell, &mut resources.ui, &window);
    assert!(resources.ui.tree().sole_node_with_key(key).is_none());
}

struct Keys<'a> {
    root: &'a mut RootViews,
    shell: &'a mut editor_aqua::shell::host::Shell,
    ui: &'a mut aqua::UiApp,
}

impl aqua::Application for Keys<'_> {
    fn on_start(&mut self, ctx: &mut aqua::AppCtx<'_>, id: aqua::prelude::AquaWindowId) {
        self.root.mounted(self.shell, self.ui, ctx, id);
    }

    fn on_window_event(
        &mut self,
        _: &mut aqua::AppCtx<'_>,
        _: aqua::prelude::AquaWindowId,
        _: &aqua::prelude::WindowEvent,
    ) {
    }

    fn on_input(
        &mut self,
        ctx: &mut aqua::AppCtx<'_>,
        id: aqua::prelude::AquaWindowId,
        event: &aqua::prelude::InputEvent,
    ) {
        self.root.input(self.shell, self.ui, ctx, id, event, false);
        self.root.animate(self.shell, self.ui, ctx, id);
    }

    fn build_scene(
        &mut self,
        _: &aqua::prelude::ObservedWindowState,
        _: aqua::Instant,
    ) -> Option<aqua::Instant> {
        None
    }
}

fn wide(opened: &mut ThreadShell, width: f32) -> aqua::prelude::ObservedWindowState {
    let mut window = opened.window("wide");
    window.inner_size.width = width.into();
    opened.resources.ui.set_viewport(width, 700.0, 1.0);
    window
}

fn press(
    root: &mut RootViews,
    shell: &mut editor_aqua::shell::host::Shell,
    ui: &mut aqua::UiApp,
    window: &aqua::prelude::ObservedWindowState,
    key: char,
    modifiers: aqua_core::Modifiers,
) {
    let mut runtime = headless(window.clone());
    runtime.dispatch_input(
        &mut Keys { root, shell, ui },
        window_id(),
        &aqua::prelude::InputEvent::KeyDown(aqua_core::KeyEvent {
            key: aqua_core::Key::Char(key),
            modifiers,
            repeat: false,
        }),
    );
}

fn rebuild(
    root: &mut RootViews,
    shell: &mut editor_aqua::shell::host::Shell,
    ui: &mut aqua::UiApp,
    window: &aqua::prelude::ObservedWindowState,
) {
    let element = root.build(shell, ui, window).unwrap();
    ui.refresh(vec![element]).unwrap();
    ui.layout().unwrap();
}

fn keyed(ui: &aqua::UiApp, key: &str) -> Option<aqua_core::Rect> {
    let node = ui
        .tree()
        .sole_node_with_key(aqua_ui::tree::hash_key(aqua_ui::element::Key::from(key)))?;
    ui.tree().visual_rect(node)
}

#[test]
fn the_first_layout_lands_at_the_tail_and_prepending_keeps_the_readers_line() {
    let page = |first: u64| artisan_api::ItemsPage {
        items: (first..first + 40)
            .map(|index| {
                let text = "Check the renderer at this display scale. "
                    .repeat(usize::try_from(index % 5 + 1).unwrap());
                item(
                    format!("prompt-{index}"),
                    "thread",
                    index,
                    user_message(format!("{index} {text}")),
                )
            })
            .collect(),
        runs: Vec::new(),
        work: Vec::new(),
        more: true,
    };
    assert_stable_prepend(page, 350.0, Motion::Reduced);
}

#[test]
fn a_clamped_scroll_into_a_partial_run_keeps_the_visible_chain_in_place() {
    use artisan_api::{EngineId, ItemKind, Phase, Run, RunOutcome, RunState, Seat, Usage};
    use test_support::items::read_tool;

    let run = Run {
        config: None,
        id: "work".into(),
        thread_id: "thread".into(),
        engine: EngineId::Claude,
        model: None,
        input_cutoff: 0,
        state: RunState::Finished {
            outcome: RunOutcome::Interrupted,
            error: None,
            ended_at: 4000,
        },
        usage: Usage::default(),
        session_id: None,
        seq: 1,
        started_at: 0,
        continuation: None,
        seat: Seat::Primary,
    };
    let page = |first: u64| artisan_api::ItemsPage {
        items: (first..first + 40)
            .map(|index| {
                let kind = if index % 5 == 3 {
                    let text = format!(
                        "I have checked {index} paths. The next step is to compare the \
                         layout at both scales before rerunning the checks."
                    );
                    ItemKind::AssistantMessage {
                        text: text.into(),
                        phase: Phase::Commentary,
                    }
                } else {
                    read_tool("file")
                };
                let mut step = item(format!("step-{index}"), "thread", index, kind);
                step.run_id = Some(run.id.clone());
                step
            })
            .collect(),
        runs: vec![run.clone()],
        work: Vec::new(),
        more: true,
    };
    assert_stable_prepend(page, 0.0, Motion::Full);
}

fn label_positions(ui: &aqua::UiApp, key: aqua_ui::tree::KeyHash) -> Vec<(String, f32)> {
    let tree = ui.tree();
    let mut pending = vec![tree.last_node_with_key(key).expect("the group is mounted")];
    let mut positions = Vec::new();
    while let Some(node) = pending.pop() {
        let row = tree.get(node).unwrap();
        if let aqua_ui::tree::NodeKind::Text(text) = &row.kind {
            positions.push((
                text.text().to_owned(),
                tree.pre_transform_rect(node).unwrap().x,
            ));
        }
        pending.extend(row.children.iter().copied());
    }
    positions
}

#[expect(
    clippy::too_many_lines,
    reason = "one window from first layout through a history prepend"
)]
fn assert_stable_prepend(
    page: impl Fn(u64) -> artisan_api::ItemsPage,
    offset: f32,
    motion: Motion,
) {
    use editor_aqua::conversation::view::transcript::row_key_hash;
    use test_support::editor::forge::{StubForge, empty_state};
    use test_support::wait::{LIVENESS, wait_until};

    let forge = editor_aqua::core::runtime::runtime()
        .block_on(StubForge::serve(empty_state(), axum::Router::new()));
    let mut opened = ThreadShell::open_stubbed(&forge, "host", "thread", motion);
    let window = wide(&mut opened, 1120.0);
    let ThreadShell {
        mut shell,
        mut resources,
        ..
    } = opened;
    forge
        .take("GET", "/threads/thread/transcript")
        .respond(page(201));
    let conversation = shell.entry.workspace_mut().unwrap().conversation_mut();
    wait_until("the latest messages", LIVENESS, || {
        conversation.drain(&mut shell.core)
    });
    let row = &conversation.rows.last().unwrap().0;
    let tail = row_key_hash(&row.key());
    let chain = matches!(row.semantic(), Row::Chain { .. });
    let mut root = RootViews::default();
    let ui = &mut resources.ui;
    let element = root.build(&mut shell, ui, &window).unwrap();
    ui.mount(|_| element).unwrap();
    let mut runtime = headless(window.clone());
    runtime.dispatch_start(
        &mut Keys {
            root: &mut root,
            shell: &mut shell,
            ui,
        },
        window_id(),
    );
    ui.build_frame().unwrap();
    let bounds = |ui: &aqua::UiApp, key| {
        ui.tree()
            .last_node_with_key(key)
            .and_then(|node| ui.tree().pre_transform_rect(node))
    };
    let first = bounds(ui, tail).expect("the latest message is mounted on the very first frame");
    let initial_label = chain.then(|| label_positions(ui, tail));
    let clip = keyed(ui, "conversation-transcript").unwrap();
    test_support::assert_near!(first.y + first.h, clip.y + clip.h);
    for frame in 1..=4 {
        runtime.dispatch_frame_completed(
            &mut RootFrames {
                root: &mut root,
                shell: &mut shell,
                ui,
            },
            window_id(),
            frame,
        );
        rebuild(&mut root, &mut shell, ui, &window);
        ui.build_frame().unwrap();
        test_support::assert_near!(bounds(ui, tail).unwrap().y, first.y);
    }
    assert!(
        !shell
            .entry
            .workspace_mut()
            .unwrap()
            .conversation_mut()
            .is_landing()
    );
    assert!(ui.pause_collection_following_tail("conversation-transcript"));
    assert!(ui.scroll_collection_to(
        "conversation-transcript",
        aqua_core::Point::new(0.0, offset)
    ));
    root.reader_moved_transcript();
    ui.build_frame().unwrap();
    runtime.dispatch_frame_completed(
        &mut RootFrames {
            root: &mut root,
            shell: &mut shell,
            ui,
        },
        window_id(),
        5,
    );
    let conversation = shell.entry.workspace_mut().unwrap().conversation_mut();
    let (anchor, before) = conversation
        .rows
        .iter()
        .find_map(|(row, _)| {
            let key = row_key_hash(&row.key());
            let rect = bounds(ui, key)?;
            (matches!(row.semantic(), Row::Chain { .. } | Row::Text { .. })
                && rect.y < clip.y + clip.h
                && rect.y + rect.h > clip.y)
                .then_some((key, rect.y))
        })
        .expect("a message or chain is visible");
    let earlier = forge.take("GET", "/threads/thread/transcript");
    assert!(earlier.query().unwrap().contains("before=201"));
    earlier.respond(page(161));
    wait_until("the earlier messages", LIVENESS, || {
        conversation.drain(&mut shell.core)
    });
    for frame in 6..=9 {
        let element = root.build(&mut shell, ui, &window).unwrap();
        ui.refresh(vec![element]).unwrap();
        root.advance_glides(
            &mut shell,
            ui,
            aqua::Instant::from_nanos(frame * 16_000_000),
        );
        ui.build_frame().unwrap();
        test_support::assert_near!(bounds(ui, anchor).unwrap().y, before);
        runtime.dispatch_frame_completed(
            &mut RootFrames {
                root: &mut root,
                shell: &mut shell,
                ui,
            },
            window_id(),
            frame,
        );
    }
    if let Some(initial) = initial_label {
        assert_ne!(initial, <[(String, f32); 0]>::default());
        assert!(ui.scroll_collection_to("conversation-transcript", aqua_core::Point::ZERO));
        ui.build_frame().unwrap();
        assert!(
            bounds(ui, tail).is_none(),
            "the tail unmounts once the reader is far above it"
        );
        assert!(editor_aqua::conversation::scroll::enter_tail(ui));
        ui.build_frame().unwrap();
        assert_eq!(
            label_positions(ui, tail),
            initial,
            "the remounted count must use the same glyph positions as the first frame"
        );
    }
}

#[test]
fn a_delayed_image_holds_the_landing_until_its_size_or_retry_control_is_ready() {
    use artisan_api::{BlobHash, ItemKind, ItemsPage};
    use editor_aqua::conversation::controller::Landing;
    use test_support::editor::forge::{StubForge, empty_state, png};
    use test_support::wait::{LIVENESS, wait_until};

    for succeeds in [false, true] {
        let forge = editor_aqua::core::runtime::runtime()
            .block_on(StubForge::serve(empty_state(), axum::Router::new()));
        let mut opened = ThreadShell::open_stubbed(&forge, "host", "thread", Motion::Reduced);
        let window = opened.window("pending image");
        let ThreadShell {
            mut shell,
            mut resources,
            ..
        } = opened;
        forge
            .take("GET", "/threads/thread/transcript")
            .respond(ItemsPage {
                items: vec![item(
                    "image",
                    "thread",
                    1,
                    ItemKind::Image {
                        blob: BlobHash("picture".into()),
                        caption: None,
                        source: artisan_api::ImageSource::Reply,
                    },
                )],
                runs: Vec::new(),
                work: Vec::new(),
                more: false,
            });
        let conversation = shell.entry.workspace_mut().unwrap().conversation_mut();
        wait_until("the image row", LIVENESS, || {
            conversation.drain(&mut shell.core)
        });
        conversation.landing = Some(Landing::Measuring);
        let mut root = RootViews::default();
        let ui = &mut resources.ui;
        let element = root.build(&mut shell, ui, &window).unwrap();
        ui.mount(|_| element).unwrap();
        let mut runtime = headless(window.clone());
        runtime.dispatch_start(
            &mut Keys {
                root: &mut root,
                shell: &mut shell,
                ui,
            },
            window_id(),
        );
        let mut scene = RootFrames {
            root: &mut root,
            shell: &mut shell,
            ui,
        };
        for frame in 1..=4 {
            scene.ui.build_frame().unwrap();
            runtime.dispatch_frame_completed(&mut scene, window_id(), frame);
            assert!(
                scene
                    .shell
                    .entry
                    .workspace_mut()
                    .unwrap()
                    .conversation_mut()
                    .is_landing()
            );
            rebuild(scene.root, scene.shell, scene.ui, &window);
        }
        let request = forge.take("GET", "/blobs/picture");
        if succeeds {
            request.respond_bytes("image/png", png(24));
        } else {
            request.fail(
                axum::http::StatusCode::NOT_FOUND,
                "not_found",
                "no such blob",
            );
        }
        let mut frame = 4;
        wait_until("landing after image preparation", LIVENESS, || {
            frame += 1;
            scene.shell.core.drain_with(|_, _| {});
            rebuild(scene.root, scene.shell, scene.ui, &window);
            scene.ui.build_frame().unwrap();
            runtime.dispatch_frame_completed(&mut scene, window_id(), frame);
            !scene
                .shell
                .entry
                .workspace_mut()
                .unwrap()
                .conversation_mut()
                .is_landing()
        });
        rebuild(scene.root, scene.shell, scene.ui, &window);
        assert_eq!(keyed(scene.ui, "retry-image-picture").is_some(), !succeeds);
    }
}

#[test]
fn a_short_work_only_tail_waits_for_an_upward_wheel_and_stays_put_as_history_arrives() {
    use aqua_core::{InputEvent, ScrollDelta};
    use editor_aqua::conversation::view::transcript::row_key_hash;
    use test_support::editor::forge::{StubForge, empty_state};
    use test_support::items::read_tool;
    use test_support::wait::{LIVENESS, wait_until};

    let forge = editor_aqua::core::runtime::runtime()
        .block_on(StubForge::serve(empty_state(), axum::Router::new()));
    let mut opened = ThreadShell::open_stubbed(&forge, "host", "thread", Motion::Reduced);
    let window = opened.window("scroll at the top");
    let ThreadShell {
        mut shell,
        mut resources,
        ..
    } = opened;
    forge
        .take("GET", "/threads/thread/transcript")
        .respond(artisan_api::ItemsPage {
            items: vec![item("tail", "thread", 50, read_tool("file"))],
            runs: Vec::new(),
            work: Vec::new(),
            more: true,
        });
    let workspace = shell.entry.workspace_mut().unwrap();
    wait_until("the short work page", LIVENESS, || {
        workspace.conversation_mut().drain(&mut shell.core)
    });
    let mut root = RootViews::default();
    let element = root.build(&mut shell, &mut resources.ui, &window).unwrap();
    resources.ui.mount(|_| element).unwrap();
    let mut runtime = headless(window.clone());
    let mut scene = RootFrames {
        root: &mut root,
        shell: &mut shell,
        ui: &mut resources.ui,
    };
    for frame in 1..=2 {
        scene.ui.build_frame().unwrap();
        runtime.dispatch_frame_completed(&mut scene, window_id(), frame);
    }
    let conversation = scene
        .shell
        .entry
        .workspace_mut()
        .unwrap()
        .conversation_mut();
    assert!(!conversation.is_landing());
    assert!(!conversation.view.as_ref().unwrap().viewport.in_flight);
    let tail = row_key_hash(&conversation.rows.last().unwrap().0.key());
    let bottom = |ui: &aqua::UiApp| {
        let node = ui.tree().last_node_with_key(tail).unwrap();
        let bounds = ui.tree().pre_transform_rect(node).unwrap();
        bounds.y + bounds.h
    };
    rebuild(scene.root, scene.shell, scene.ui, &window);
    let clip = keyed(scene.ui, "conversation-transcript").unwrap();
    let at = clip.center();
    let original = bottom(scene.ui);
    for y in [48.0, -48.0] {
        runtime.dispatch_input(
            &mut Keys {
                root: scene.root,
                shell: scene.shell,
                ui: scene.ui,
            },
            window_id(),
            &InputEvent::Scroll {
                source: aqua_core::ScrollSource::Wheel,
                phase: aqua_core::ScrollPhase::NotReported,
                at,
                delta: ScrollDelta::Pixels { x: 0.0, y },
            },
        );
        let conversation = scene
            .shell
            .entry
            .workspace_mut()
            .unwrap()
            .conversation_mut();
        assert_eq!(
            conversation.view.as_ref().unwrap().viewport.in_flight,
            y < 0.0
        );
    }
    let older = forge.take("GET", "/threads/thread/transcript");
    assert!(older.query().unwrap().contains("before=50"));
    older.respond(artisan_api::ItemsPage {
        items: vec![item("prompt", "thread", 49, user_message("Read the file."))],
        runs: Vec::new(),
        work: Vec::new(),
        more: false,
    });
    let workspace = scene.shell.entry.workspace_mut().unwrap();
    wait_until("the first message", LIVENESS, || {
        workspace.conversation_mut().drain(&mut scene.shell.core)
    });
    rebuild(scene.root, scene.shell, scene.ui, &window);
    scene.ui.build_frame().unwrap();
    test_support::assert_near!(bottom(scene.ui), original);
    test_support::assert_near!(original, clip.y + clip.h);
}

#[test]
fn every_workspace_route_mounts_its_screen() {
    let mut opened = ThreadShell::open("routes-host", "routes-thread", Motion::Reduced);
    let window = opened.window("routes");
    let ThreadShell {
        mut shell,
        mut resources,
        host,
        ..
    } = opened;
    let mut root = RootViews::default();
    let element = root.build(&mut shell, &mut resources.ui, &window).unwrap();
    resources.ui.mount(|_| element).unwrap();
    for (query, screen, mounted) in [
        ("market", Screen::Marketplace, "marketplace-list"),
        ("RDP", Screen::Computers, "computers-grid"),
        ("remote desktop", Screen::Computers, "computers-grid"),
        ("computers", Screen::Computers, "computers-grid"),
        ("usage", Screen::Usage, "usage-screen"),
    ] {
        let mut palette = editor_aqua::shell::palette::Palette::default();
        palette.set_query(query.into());
        palette.refresh(Some(&host.id), false, &[]);
        assert_eq!(
            palette.selected(),
            Some(&screen),
            "the palette offers {query}"
        );
        shell.navigate(screen.clone());
        rebuild(&mut root, &mut shell, &mut resources.ui, &window);
        assert!(
            keyed(&resources.ui, mounted).is_some(),
            "{screen:?} mounts its content"
        );
    }
    shell.core.remove_host(&host.id).unwrap();
    shell.core.navigate(Screen::Home);
    assert_eq!(shell.core.workspace_screen(), &Screen::Home);
    rebuild(&mut root, &mut shell, &mut resources.ui, &window);
    assert!(
        test_support::editor::ui::painted_texts(&resources.ui)
            .iter()
            .any(|text| text == "Choose a Forge"),
        "Home mounts its Forge picker"
    );
}

#[test]
fn the_sidebar_toggle_keeps_its_focus_outline_clear_of_the_letters() {
    use aqua_core::Size;
    use editor_aqua::shell::host::ShellResources;
    use test_support::editor::shell::{crop, mount_open, render_frame};
    let mut opened = ThreadShell::open("host", "thread", Motion::Reduced);
    let window = opened.window("sidebar");
    let runtime = headless(window.clone());
    let mut resources = ShellResources::for_runtime(&runtime, 1.0).unwrap();
    resources.ui.set_viewport(1000.0, 700.0, 1.0);
    let app = mount_open(&opened.directory, resources, opened.shell, &window);
    let ui = app.ui.ui();
    let mark = ui.find_debug_selector("artisan-sidebar-wordmark").unwrap();
    let rect = ui.tree().visual_rect(mark).unwrap();
    let frame = render_frame(&runtime, ui, Size::new(1000.0, 700.0));
    let area = crop(&frame, rect);
    let (w, h) = area.dimensions();
    let mut letters = area
        .enumerate_pixels()
        .filter(|(_, _, p)| p[0] > 120 && p[1] > 120 && p[2] > 120)
        .peekable();
    assert!(letters.peek().is_some(), "the wordmark has visible text");
    for (x, y, _) in letters {
        assert!(
            x > 0 && x + 1 < w && y > 0 && y + 1 < h,
            "the focus outline crosses the wordmark at ({x}, {y})"
        );
    }
}

#[test]
fn leaving_the_sidebar_wordmark_restores_it_without_a_later_input() {
    use aqua::prelude::{InputEvent, Point, PointerEvent};
    use editor_aqua::frame::wordmark::LEAVE_DELAY;
    use test_support::editor::{shell::mount_open, ui::painted_texts};

    let clock = ManualClock::starting_at(1_700_000_000_000);
    let mut opened = ThreadShell::open_at("host", "thread", Motion::Reduced, clock.clock());
    let window = opened.window("sidebar");
    let mut runtime = headless(window.clone());
    let mut app = mount_open(&opened.directory, opened.resources, opened.shell, &window);
    let ui = app.ui.ui();
    let mark = ui.find_debug_selector("artisan-sidebar-wordmark").unwrap();
    let center = ui.tree().visual_rect(mark).unwrap().center();
    let mut frame = |sequence, position, elapsed| {
        if let Some(position) = position {
            runtime.dispatch_input(
                &mut app,
                window_id(),
                &InputEvent::PointerMove(PointerEvent {
                    detail: aqua_core::PointerDetail::NOT_REPORTED,
                    contact: 0,
                    kind: aqua_core::PointerKind::Mouse,
                    position,
                    buttons: 0,
                }),
            );
        }
        clock.advance(elapsed);
        runtime.draw_ready(&mut app, runtime.clock() + elapsed);
        runtime.dispatch_frame_completed(&mut app, window_id(), sequence);
        app.ui.ui_mut().build_frame().unwrap();
        painted_texts(app.ui.ui()).concat()
    };
    let now = std::time::Duration::ZERO;
    assert!(frame(1, Some(center), now).contains("TOGGLE"));
    assert!(frame(2, Some(Point::new(700.0, 200.0)), now).contains("TOGGLE"));
    assert!(frame(3, None, LEAVE_DELAY).contains("ARTISAN"));
}

#[test]
fn ctrl_b_collapses_the_rendered_sidebar() {
    let mut opened = ThreadShell::open("sidebar-host", "sidebar-thread", Motion::Reduced);
    let window = wide(&mut opened, 1400.0);
    let ThreadShell {
        mut shell,
        mut resources,
        ..
    } = opened;
    let mut root = RootViews::default();
    let element = root.build(&mut shell, &mut resources.ui, &window).unwrap();
    test_support::editor::ui::mount(&mut resources.ui, element);
    let sidebar = editor_aqua::frame::view::SIDEBAR;
    let open = keyed(&resources.ui, sidebar).unwrap().w;
    press(
        &mut root,
        &mut shell,
        &mut resources.ui,
        &window,
        'b',
        aqua_core::Modifiers::CONTROL,
    );
    rebuild(&mut root, &mut shell, &mut resources.ui, &window);
    let collapsed = keyed(&resources.ui, sidebar).unwrap().w;
    assert!(
        collapsed < open,
        "Ctrl+B narrows the sidebar from {open} to {collapsed}"
    );
    press(
        &mut root,
        &mut shell,
        &mut resources.ui,
        &window,
        'b',
        aqua_core::Modifiers::CONTROL,
    );
    rebuild(&mut root, &mut shell, &mut resources.ui, &window);
    test_support::assert_near!(keyed(&resources.ui, sidebar).unwrap().w, open);
}

#[test]
fn ctrl_alt_b_swaps_the_overview_for_the_full_inspector() {
    let mut opened = ThreadShell::open("inspector-host", "inspector-thread", Motion::Reduced);
    let window = wide(&mut opened, 1800.0);
    let ThreadShell {
        mut shell,
        mut resources,
        ..
    } = opened;
    let mut root = RootViews::default();
    let element = root.build(&mut shell, &mut resources.ui, &window).unwrap();
    test_support::editor::ui::mount(&mut resources.ui, element);
    assert!(keyed(&resources.ui, "artisan-thread-overview").is_some());
    assert!(keyed(&resources.ui, "artisan-thread-inspector").is_none());
    let both = aqua_core::Modifiers::CONTROL.union(aqua_core::Modifiers::ALT);
    press(&mut root, &mut shell, &mut resources.ui, &window, 'b', both);
    rebuild(&mut root, &mut shell, &mut resources.ui, &window);
    assert!(keyed(&resources.ui, "artisan-thread-overview").is_none());
    assert!(keyed(&resources.ui, "artisan-thread-inspector").is_some());
    press(&mut root, &mut shell, &mut resources.ui, &window, 'b', both);
    rebuild(&mut root, &mut shell, &mut resources.ui, &window);
    assert!(keyed(&resources.ui, "artisan-thread-overview").is_some());
}

#[test]
fn the_context_meter_starts_empty_then_respects_the_configured_compaction_window() {
    use artisan_api::{EngineConfig, EngineId, ProjectId, Run, RunId, RunState, Thread, Usage};

    const OPUS: &str = "claude-opus-5-5";
    const SONNET: &str = "claude-sonnet-5-5";
    const CONFIGURED: Option<&str> = Some("context_window");

    let mut opened = ThreadShell::open("context-host", "context-thread", Motion::Reduced);
    opened.workspace().conversation_mut().landing = None;
    let window = wide(&mut opened, 1800.0);
    let ThreadShell {
        mut shell,
        mut resources,
        host,
        thread,
        ..
    } = opened;
    let mut root = RootViews::default();
    let element = root.build(&mut shell, &mut resources.ui, &window).unwrap();
    resources.ui.mount(|_| element).unwrap();

    let context_percent = |ui: &aqua::UiApp| {
        ui.tree()
            .emit_semantics()
            .into_iter()
            .filter(|node| node.role == aqua_core::Role::ProgressIndicator)
            .find_map(|node| node.numeric_range)
            .expect("the overview shows the numeric thread context meter")
            .value
    };
    resources.ui.layout().unwrap();
    test_support::assert_near!(context_percent(&resources.ui), 0.0);

    for (option, saved_model, config_in_run, reported, expected) in [
        (CONFIGURED, OPUS, false, Some(1_000_000), 80.0),
        (
            Some("compaction_window"),
            OPUS,
            false,
            Some(1_000_000),
            80.0,
        ),
        (CONFIGURED, OPUS, false, None, 80.0),
        (CONFIGURED, OPUS, false, Some(400_000), 100.0),
        (None, OPUS, false, Some(1_000_000), 40.0),
        (CONFIGURED, SONNET, false, Some(1_000_000), 40.0),
        (CONFIGURED, SONNET, true, Some(1_000_000), 80.0),
    ] {
        let mut config = EngineConfig::new(EngineId::Claude);
        config.model = Some(OPUS.into());
        config
            .options
            .extend(option.map(|key| (key.into(), 500_000.into())));
        let mut saved_config = config.clone();
        saved_config.model = Some(saved_model.into());

        let host = shell.core.host_mut(&host.id).unwrap();
        host.threads.insert(
            thread.clone(),
            Thread {
                id: thread.clone(),
                project_id: ProjectId("context-project".into()),
                title: None,
                config: saved_config,
                activity_seq: 1,
                activity_at: 0,
                prompted_at: Some(0),
                read_seq: 1,
                marked_unread: false,
                settled_seq: 0,
                seq: 1,
                created_at: 0,
                updated_at: 0,
                archived: false,
                parent_thread_id: None,
                spawned_by: None,
                parked_until: None,
                background_work: false,
                queued: Vec::new(),
            },
        );
        host.runs.insert(
            thread.clone(),
            Run {
                config: config_in_run.then_some(config),
                id: RunId("context-run".into()),
                thread_id: thread.clone(),
                engine: EngineId::Claude,
                model: Some(OPUS.into()),
                input_cutoff: 0,
                state: RunState::Running,
                usage: Usage {
                    context_used: Some(400_000),
                    context_window: reported,
                    ..Usage::default()
                },
                session_id: None,
                seq: 1,
                started_at: 0,
                continuation: None,
                seat: artisan_api::Seat::Primary,
            },
        );
        rebuild(&mut root, &mut shell, &mut resources.ui, &window);
        test_support::assert_near!(context_percent(&resources.ui), expected);
    }
}

#[test]
fn the_overview_shows_as_soon_as_the_chat_keeps_its_full_reading_column() {
    struct Measured {
        overview: bool,
        thread: f32,
        transcript: f32,
        composer: f32,
    }
    let full_chat = editor_aqua::conversation::view::FULL_CHAT_WIDTH;
    let mut opened = ThreadShell::open("fit-host", "fit-thread", Motion::Reduced);
    let window = wide(&mut opened, 1800.0);
    let ThreadShell {
        mut shell,
        mut resources,
        ..
    } = opened;
    let mut root = RootViews::default();
    let element = root.build(&mut shell, &mut resources.ui, &window).unwrap();
    test_support::editor::ui::mount(&mut resources.ui, element);
    let full_composer = keyed(&resources.ui, "composer").unwrap().w;
    let transcript_inset = keyed(&resources.ui, "thread-workspace").unwrap().w
        - keyed(
            &resources.ui,
            editor_aqua::conversation::view::TRANSCRIPT_FRAME,
        )
        .unwrap()
        .w;
    let mut measure = |width: f32| {
        let mut resized = window.clone();
        resized.inner_size.width = f64::from(width);
        resources.ui.set_viewport(width, 700.0, 1.0);
        rebuild(&mut root, &mut shell, &mut resources.ui, &resized);
        let width_of = |key: &str| keyed(&resources.ui, key).unwrap().w;
        Measured {
            overview: keyed(&resources.ui, "artisan-thread-overview").is_some(),
            thread: width_of("thread-workspace"),
            transcript: width_of(editor_aqua::conversation::view::TRANSCRIPT_FRAME),
            composer: width_of("composer"),
        }
    };
    let coarse = (0..50_u16).map(|step| 10.0_f32.mul_add(f32::from(step), 1300.0));
    let mut hidden_at = None;
    let mut shown_at = None;
    for width in coarse {
        let measured = measure(width);
        match (measured.overview, shown_at) {
            (false, None) => hidden_at = Some(width),
            (true, None) => shown_at = Some(width),
            (true, Some(_)) => {}
            (false, Some(shown)) => {
                panic!("the overview hid again at {width}px after showing at {shown}px")
            }
        }
    }
    let (hidden, shown) = hidden_at.zip(shown_at).expect(
        "the overview is hidden at 1300px and shows by 1790px, so the sweep crosses the fit threshold",
    );
    let threshold = (1..=10_u16)
        .map(|offset| hidden + f32::from(offset))
        .find(|&width| width >= shown || measure(width).overview)
        .expect("invariant: the overview shows at the coarse width");
    for (width, expect_overview) in [(threshold - 1.0, false), (threshold, true)] {
        let measured = measure(width);
        assert_eq!(
            measured.overview, expect_overview,
            "at {width}px the overview should be shown: {expect_overview}"
        );
        assert!(
            measured.thread >= full_chat,
            "at {width}px the chat is {}px, under the {full_chat}px it needs",
            measured.thread
        );
        assert!(
            measured.transcript >= full_chat - transcript_inset - 0.5,
            "at {width}px the transcript is {}px, narrower than the {full_chat}px chat less its {transcript_inset}px edge",
            measured.transcript
        );
        assert!(
            measured.composer >= full_composer - 0.5,
            "at {width}px the composer narrows from {full_composer}px to {}px",
            measured.composer
        );
        if expect_overview {
            assert!(
                measured.thread < full_chat + 1.0,
                "the overview first showed at {width}px with {}px of chat, more than the {full_chat}px it needs",
                measured.thread
            );
        }
    }
}

#[test]
fn a_reveal_whose_row_disappeared_does_not_hold_back_jumping_to_the_latest_message() {
    use editor_aqua::conversation::adapter::{ScrollResolution, resolve_scroll};
    use editor_aqua::conversation::controller::ScrollAction;
    use editor_aqua::conversation::scroll::{following_tail, leave_tail};

    let mut opened = ThreadShell::open("scroll-host", "scroll-thread", Motion::Reduced);
    opened.workspace().conversation_mut().landing = None;
    replies(&mut opened, 40);
    let window = opened.window("scroll");
    let ThreadShell {
        mut shell,
        mut resources,
        ..
    } = opened;
    let mut root = RootViews::default();
    let element = root.build(&mut shell, &mut resources.ui, &window).unwrap();
    test_support::editor::ui::mount(&mut resources.ui, element);
    leave_tail(&mut resources.ui);
    assert!(!following_tail(&resources.ui));

    let conversation = shell.entry.workspace_mut().unwrap().conversation_mut();
    let last = conversation.rows[39].0.key();
    conversation.reveal_row(39);
    conversation.rows.make_mut().truncate(30);
    assert_eq!(
        resolve_scroll(conversation, &ScrollAction::Row(last), true),
        ScrollResolution::Cancelled
    );
    rebuild(&mut root, &mut shell, &mut resources.ui, &window);
    root.advance_glides(&mut shell, &mut resources.ui, aqua::Instant::ZERO);

    let conversation = shell.entry.workspace_mut().unwrap().conversation_mut();
    conversation.jump(
        &shell.core,
        editor_aqua::conversation::viewport::Jump::Latest,
    );
    root.advance_glides(&mut shell, &mut resources.ui, aqua::Instant::ZERO);
    rebuild(&mut root, &mut shell, &mut resources.ui, &window);
    root.advance_glides(&mut shell, &mut resources.ui, aqua::Instant::ZERO);
    assert!(
        following_tail(&resources.ui),
        "jumping to the latest message follows the tail"
    );
}

#[test]
fn a_turns_work_animates_and_refolds_without_waiting_for_identical_frames_to_present() {
    use editor_aqua::conversation::adapter::{Action, ScopedAction};
    use editor_aqua::conversation::fold::{self, RowKey};
    use editor_aqua::conversation::stored::StoredConversation;
    use editor_aqua::conversation::view::transcript::row_key_hash;
    use editor_aqua::core::EditorFiles;
    use editor_aqua::shell::application::{NotificationStart, ShellApplication};
    use std::time::Duration;

    let commentary = |text: &str| artisan_api::ItemKind::AssistantMessage {
        text: text.into(),
        phase: artisan_api::Phase::Commentary,
    };
    let clock = ManualClock::starting_at(1_700_000_000_000);
    let mut opened = ThreadShell::open_at("tools", "reads", Motion::Full, clock.clock());
    let window = opened.window("reads");
    let mut runtime = headless(window.clone());
    let mut app = ShellApplication::new(
        EditorFiles {
            dir: opened.directory.path().join("editor"),
        },
        opened.resources,
        RootViews::default(),
    );
    app.notifications_start = NotificationStart::Disabled;
    app.shell = opened.shell;
    let conversation = app.shell.entry.workspace_mut().unwrap().conversation_mut();
    conversation.landing = None;
    let view = conversation.view.as_mut().unwrap();
    let run = artisan_api::RunId::from("run");
    for (seq, id) in [(1, "first"), (2, "second")] {
        assert!(view.apply_item(
            artisan_api::Item {
                run_id: Some(run.clone()),
                ..item(id, opened.thread.clone(), seq, commentary(id))
            },
            None
        ));
    }
    let folded = fold::fold(view, None, None);
    *conversation.rows.make_mut() = fold::expanded(view, folded.rows, &folded.runs);
    let id = ItemId::from("first");
    for (open, reduce_motion) in [(false, true), (true, false)] {
        let run = run.clone();
        assert!(
            ScopedAction::new(conversation, Action::ToggleWork { run, open })
                .unwrap()
                .dispatch(
                    conversation,
                    &mut StoredConversation::default(),
                    &app.shell.core,
                    reduce_motion,
                    app.shell.core.clock().now(),
                )
        );
    }
    let ui = app.ui.ui_mut();
    let element = app.views.build(&mut app.shell, ui, &window).unwrap();
    ui.mount(|_| element).unwrap();
    ui.build_frame().unwrap();
    app.mounted = true;
    runtime.dispatch_frame_completed(&mut app, window_id(), 1);
    let first = row_key_hash(&RowKey::Item(id));
    let height = |ui: &aqua::UiApp| {
        let node = ui.tree().sole_node_with_key(first).unwrap();
        ui.tree().rect(node).unwrap().h
    };
    let start = runtime.clock();
    let mut elapsed = Duration::ZERO;
    let mut tick = |millis| {
        let step = Duration::from_millis(millis);
        clock.advance(step);
        elapsed += step;
        runtime.draw_ready(&mut app, start + elapsed);
        app.ui.ui_mut().build_frame().unwrap();
        height(app.ui.ui())
    };
    let closed = tick(0);
    let opening = tick(75);
    let open = tick(350);
    assert!(
        closed < opening && opening < open,
        "expected gradual expansion, got {closed}, {opening}, {open}"
    );
    test_support::assert_near!(tick(20), open);
    test_support::assert_near!(tick(20), open);
    assert!(
        !app.shell
            .entry
            .workspace_mut()
            .unwrap()
            .conversation_mut()
            .disclosures
            .active(),
        "a settled disclosure must release automatic scrolling"
    );
}

#[test]
fn jumping_to_a_reply_keeps_gliding_when_the_first_sample_has_no_damage() {
    use editor_aqua::shell::wheel::kept_offset;
    use std::time::Duration;

    let mut opened = ThreadShell::open("jump-host", "jump-thread", Motion::Full);
    opened.workspace().conversation_mut().landing = None;
    replies(&mut opened, 60);
    let window = opened.window("jump");
    let ThreadShell {
        mut shell,
        mut resources,
        ..
    } = opened;
    let ui = &mut resources.ui;
    let mut root = RootViews::default();
    let element = root.build(&mut shell, ui, &window).unwrap();
    ui.mount(|_| element).unwrap();
    ui.build_frame().unwrap();
    assert!(ui.scroll_collection_to("conversation-transcript", aqua_core::Point::new(0.0, 400.0)));
    ui.build_frame().unwrap();
    let offset = |ui: &aqua::UiApp| kept_offset(ui, "conversation-transcript").y;
    let start = offset(ui);
    assert!(start > 0.0);
    shell
        .entry
        .workspace_mut()
        .unwrap()
        .conversation_mut()
        .reveal_row(0);
    let frame = aqua::Instant::from_nanos(5_000_000_000);
    root.advance_glides(&mut shell, ui, frame);
    headless(window).dispatch_frame_completed(
        &mut RootFrames {
            root: &mut root,
            shell: &mut shell,
            ui,
        },
        window_id(),
        1,
    );
    test_support::assert_near!(offset(ui), start);
    root.advance_glides(&mut shell, ui, frame + Duration::from_millis(30));
    ui.build_frame().unwrap();
    let middle = offset(ui);
    assert!(
        middle > 0.0 && middle < start,
        "expected a partial glide from {start}, got {middle}"
    );
    assert!(root.glide_active());
    for elapsed in [500, 1_000, 1_500] {
        root.advance_glides(&mut shell, ui, frame + Duration::from_millis(elapsed));
        ui.build_frame().unwrap();
    }
    test_support::assert_near!(offset(ui), 0.0);
    assert!(!root.glide_active());
}

#[test]
fn a_wheel_notch_moves_on_the_input_frame_and_keeps_gliding_without_a_presentation() {
    use aqua::Application;
    use aqua::prelude::InputEvent;
    use aqua_core::{Point, ScrollDelta};
    use editor_aqua::shell::wheel::kept_offset;
    use std::time::Duration;

    let mut opened = ThreadShell::open("wheel-host", "wheel-thread", Motion::Full);
    opened.workspace().conversation_mut().landing = None;
    replies(&mut opened, 80);
    let window = opened.window("wheel");
    let mut app = test_support::editor::shell::mount_open(
        &opened.directory,
        opened.resources,
        opened.shell,
        &window,
    );
    let ui = app.ui.ui_mut();
    let transcript = keyed(ui, "conversation-transcript").unwrap();
    let offset = |ui: &aqua::UiApp| kept_offset(ui, "conversation-transcript").y;
    let start = offset(ui);
    let notch = InputEvent::Scroll {
        source: aqua_core::ScrollSource::Wheel,
        phase: aqua_core::ScrollPhase::NotReported,
        at: Point::new(
            transcript.x + transcript.w / 2.0,
            transcript.y + transcript.h / 2.0,
        ),
        delta: ScrollDelta::Pixels {
            x: 0.0,
            y: if start > 0.0 { -16.0 } else { 16.0 },
        },
    };
    let frame = aqua::Instant::from_nanos(5_000_000_000);
    let input = frame + Duration::from_micros(100);
    assert_eq!(
        app.views.pre_input(&mut app.shell, ui, &notch, input),
        Some(true)
    );
    aqua::run_headless_externals(&mut app, &window, frame);
    app.build_scene(&window, frame);
    let first = (offset(app.ui.ui()) - start).abs();
    assert!(first >= 1.0, "the input frame did not visibly scroll");
    aqua::run_headless_externals(&mut app, &window, frame);
    let next = app.build_scene(&window, frame);
    test_support::assert_near!((offset(app.ui.ui()) - start).abs(), first);
    assert!(
        next.is_some_and(|at| at <= frame),
        "a repeated sample must schedule the next frame"
    );
    let step = frame + Duration::from_millis(16);
    aqua::run_headless_externals(&mut app, &window, step);
    app.build_scene(&window, step);
    let middle = (offset(app.ui.ui()) - start).abs();
    let paused = input + Duration::from_millis(150);
    aqua::run_headless_externals(&mut app, &window, paused);
    app.build_scene(&window, paused);
    let distance = (offset(app.ui.ui()) - start).abs();
    assert!(
        first < middle && middle < distance,
        "the wheel must glide through intermediate positions"
    );
    assert!(!app.views.glide_active(), "the page is still catching up");
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one scenario from warm thread through expiry and dismissal"
)]
fn cache_warning_appears_on_expiry_and_stays_away_once_dismissed_or_turned_off() {
    use artisan_api::{
        EngineConfig, EngineId, ProjectId, Run, RunId, RunOutcome, RunState, Thread, Usage,
    };
    use editor_aqua::shell::refresh::Invalidation;
    use std::time::Duration;
    use test_support::editor::ui::painted_texts;

    enum Drive {
        Wake,
        Animate,
    }

    struct Driver<'a> {
        root: &'a mut RootViews,
        shell: &'a mut editor_aqua::shell::host::Shell,
        ui: &'a mut aqua::UiApp,
        mode: Drive,
        changed: Invalidation,
    }

    impl aqua::Application for Driver<'_> {
        fn on_window_event(
            &mut self,
            _: &mut aqua::AppCtx<'_>,
            _: aqua::prelude::AquaWindowId,
            _: &aqua::prelude::WindowEvent,
        ) {
        }

        fn on_input(
            &mut self,
            _: &mut aqua::AppCtx<'_>,
            _: aqua::prelude::AquaWindowId,
            _: &aqua::prelude::InputEvent,
        ) {
        }

        fn build_scene(
            &mut self,
            _: &aqua::prelude::ObservedWindowState,
            _: aqua::Instant,
        ) -> Option<aqua::Instant> {
            None
        }

        fn on_wake(&mut self, ctx: &mut aqua::AppCtx<'_>, id: aqua::prelude::AquaWindowId) {
            self.changed = match self.mode {
                Drive::Wake => self.root.wake(self.shell, self.ui, ctx, id),
                Drive::Animate => self.root.animate(self.shell, self.ui, ctx, id),
            };
        }
    }

    let started_at = 1_700_000_000_000;
    let clock = ManualClock::starting_at(started_at);
    let mut opened =
        ThreadShell::open_at("cache-host", "cache-thread", Motion::Reduced, clock.clock());
    opened.workspace().conversation_mut().landing = None;
    let host_id = opened.host.id.clone();
    let project = ProjectId("cache-project".into());
    let host = opened.shell.core.host_mut(&host_id).unwrap();
    host.threads.insert(
        opened.thread.clone(),
        Thread {
            id: opened.thread.clone(),
            project_id: project,
            title: Some("Overnight thread".into()),
            config: EngineConfig::new(EngineId::Claude),
            activity_seq: 1,
            activity_at: started_at,
            prompted_at: Some(started_at),
            read_seq: 1,
            marked_unread: false,
            settled_seq: 1,
            seq: 1,
            created_at: started_at - 10_000,
            updated_at: started_at,
            archived: false,
            parent_thread_id: None,
            spawned_by: None,
            parked_until: None,
            background_work: false,
            queued: Vec::new(),
        },
    );
    host.runs.insert(
        opened.thread.clone(),
        Run {
            config: None,
            id: RunId("cache-run".into()),
            thread_id: opened.thread.clone(),
            engine: EngineId::Claude,
            model: Some("claude-opus-5-5".into()),
            input_cutoff: 0,
            state: RunState::Finished {
                outcome: RunOutcome::Done,
                error: None,
                ended_at: started_at,
            },
            usage: Usage {
                context_used: Some(226_884),
                context_window: Some(1_000_000),
                cache_ttl_seconds: Some(300),
                ..Usage::default()
            },
            session_id: Some("session-1".into()),
            seq: 1,
            started_at: started_at - 10_000,
            continuation: None,
            seat: artisan_api::Seat::Primary,
        },
    );
    let window = opened.window("cache");
    let thread_id = opened.thread.clone();
    let ThreadShell {
        mut shell,
        mut resources,
        ..
    } = opened;
    let mut root = RootViews::default();
    let element = root.build(&mut shell, &mut resources.ui, &window).unwrap();
    resources.ui.mount(|_| element).unwrap();
    resources.ui.build_frame().unwrap();
    assert!(
        !painted_texts(&resources.ui)
            .iter()
            .any(|text| text.contains("Token cache has expired")),
        "warm threads must not show the cache warning"
    );

    let mut runtime = headless(window.clone());
    let mut driver = Driver {
        root: &mut root,
        shell: &mut shell,
        ui: &mut resources.ui,
        mode: Drive::Wake,
        changed: Invalidation::default(),
    };
    runtime.dispatch_wake(&mut driver, window_id());
    assert!(
        driver.changed.is_empty(),
        "arming a warm watch must not rebuild"
    );

    clock.advance(Duration::from_secs(300));
    driver.mode = Drive::Animate;
    runtime.dispatch_wake(&mut driver, window_id());
    let refresh = driver.changed.refresh();
    assert!(
        refresh.covers(Section::Page) && !refresh.covers(Section::Workspace),
        "crossing cache TTL must rebuild the page and no more: {refresh:?}"
    );

    rebuild(&mut root, &mut shell, &mut resources.ui, &window);
    let texts = painted_texts(&resources.ui);
    assert!(texts.iter().any(|text| text == "Token cache has expired"));
    assert!(texts.iter().any(|text| text.contains("227K")), "{texts:?}");
    assert!(!texts.iter().any(|text| text == "Start new thread"));
    let mut wide_window = window.clone();
    wide_window.inner_size.width = 1700.0;
    resources.ui.set_viewport(1700.0, 700.0, 1.0);
    rebuild(&mut root, &mut shell, &mut resources.ui, &wide_window);
    let warning = keyed(&resources.ui, "uncached-thread-banner").unwrap();
    let overview = keyed(&resources.ui, "artisan-thread-overview").unwrap();
    assert!(warning.bottom() <= overview.y);
    assert!(warning.x >= overview.x && warning.right() <= overview.right());

    let park = |shell: &mut editor_aqua::shell::host::Shell, until| {
        let threads = &mut shell.core.host_mut(&host_id).unwrap().threads;
        let mut thread = threads.get(&thread_id).unwrap().clone();
        thread.parked_until = until;
        threads.insert(thread_id.clone(), thread);
    };
    park(&mut shell, Some(started_at + 3_600_000));
    rebuild(&mut root, &mut shell, &mut resources.ui, &wide_window);
    test_support::editor::ui::click(&mut resources.ui, "show-cache-warning");
    let mut driver = Driver {
        root: &mut root,
        shell: &mut shell,
        ui: &mut resources.ui,
        mode: Drive::Wake,
        changed: Invalidation::default(),
    };
    runtime.dispatch_wake(&mut driver, window_id());
    rebuild(&mut root, &mut shell, &mut resources.ui, &wide_window);
    let restart = keyed(&resources.ui, "restart-banner").unwrap();
    let warning = keyed(&resources.ui, "uncached-thread-banner").unwrap();
    let overview = keyed(&resources.ui, "artisan-thread-overview").unwrap();
    let overview_inset = overview.right() - warning.right();
    let above_warning = warning.y - restart.bottom();
    let below_warning = overview.y + overview_inset - warning.bottom();
    assert!(
        (above_warning - below_warning).abs() < 0.01,
        "the cards must be evenly spaced: {above_warning} above the warning, {below_warning} below"
    );
    park(&mut shell, None);
    rebuild(&mut root, &mut shell, &mut resources.ui, &wide_window);

    test_support::editor::ui::click(&mut resources.ui, "uncached-thread-banner-dismiss");
    let mut driver = Driver {
        root: &mut root,
        shell: &mut shell,
        ui: &mut resources.ui,
        mode: Drive::Wake,
        changed: Invalidation::default(),
    };
    runtime.dispatch_wake(&mut driver, window_id());
    let refresh = driver.changed.refresh();
    assert!(
        refresh.covers(Section::Page) && !refresh.covers(Section::Workspace),
        "dismissing the warning must rebuild the page and no more: {refresh:?}"
    );
    let warned = |root: &mut RootViews,
                  shell: &mut editor_aqua::shell::host::Shell,
                  ui: &mut aqua::UiApp| {
        rebuild(root, shell, ui, &window);
        keyed(ui, "uncached-thread-banner").is_some()
    };
    resources.ui.set_viewport(1100.0, 700.0, 1.0);
    assert!(
        !warned(&mut root, &mut shell, &mut resources.ui),
        "a dismissed warning must stay away"
    );
    let runs = &mut shell.core.host_mut(&host_id).unwrap().runs;
    let mut later = runs.get(&thread_id).unwrap().clone();
    later.id = RunId("later-run".into());
    runs.insert(thread_id, later);
    assert!(
        warned(&mut root, &mut shell, &mut resources.ui),
        "dismissing one expiry must not hide the next"
    );
    shell
        .core
        .set_setting("cache_warnings", serde_json::json!(false))
        .unwrap();
    assert!(
        !warned(&mut root, &mut shell, &mut resources.ui),
        "the setting must turn the warning off"
    );
}

#[cfg(not(target_os = "macos"))]
#[test]
fn a_zoomed_window_keeps_its_window_controls_at_native_size() {
    let close_at = |percent: u16| {
        let mut opened = ThreadShell::open("zoom-host", "zoom-thread", Motion::Reduced);
        let zoom = f32::from(percent) / 100.0;
        let mut window = opened.window("zoom");
        window.inner_size.width = f64::from(1400.0 / zoom);
        window.inner_size.height = f64::from(700.0 / zoom);
        window.scale_factor = f64::from(zoom);
        window.zoom = f64::from(zoom);
        let ThreadShell {
            mut shell,
            mut resources,
            ..
        } = opened;
        resources.ui.set_viewport(1400.0 / zoom, 700.0 / zoom, zoom);
        let mut root = RootViews::default();
        let element = root.build(&mut shell, &mut resources.ui, &window).unwrap();
        test_support::editor::ui::mount(&mut resources.ui, element);
        let close = keyed(&resources.ui, "artisan-desktop-titlebar-close").unwrap();
        let center = aqua_core::Point::new(close.x + close.w / 2.0, close.y + close.h / 2.0);
        let close_node = resources
            .ui
            .tree()
            .sole_node_with_key(aqua_ui::tree::hash_key(aqua_ui::element::Key::from(
                "artisan-desktop-titlebar-close",
            )));
        let mut hit = aqua_ui::events::hit_test(resources.ui.tree(), center);
        while hit.is_some() && hit != close_node {
            hit = hit.and_then(|node| resources.ui.tree().get(node)?.parent);
        }
        assert!(
            hit.is_some(),
            "the close button takes a click at {percent}% where it is painted"
        );
        [close.w * zoom, close.h * zoom, close.right() * zoom]
    };
    let actual = close_at(100);
    for percent in [67, 150, 200] {
        let zoomed = close_at(percent);
        for (axis, (left, right)) in actual.iter().zip(zoomed).enumerate() {
            assert!(
                (left - right).abs() < 0.5,
                "close button axis {axis}: {left} px at 100%, {right} px at {percent}%"
            );
        }
    }
}
fn corner_forge() -> test_support::editor::forge::StubForge {
    use test_support::editor::forge::{StubForge, empty_state, thread};

    let mut state = empty_state();
    let selected = thread("corner-thread", 1, 1);
    state.projects.push(artisan_api::Project {
        id: selected.project_id.clone(),
        path: "/corner".into(),
        web_url: None,
        name: "corner".into(),
        seq: 1,
        created_at: 0,
        removed: false,
    });
    state.threads.push(selected);
    state.head = 1;
    editor_aqua::core::runtime::runtime().block_on(StubForge::serve(state, axum::Router::new()))
}

fn sheet_corners(
    ui: &aqua::UiApp,
    sheet: aqua_core::Rect,
    width: f32,
) -> Vec<(&'static str, aqua_core::Rect)> {
    use aqua_core::Rect;
    const CORNER: f32 = 20.0;
    if width < 500.0 {
        let active = ui.find_debug_selector("artisan-active-thread-tab").unwrap();
        let tab = ui.tree().visual_rect(active).unwrap();
        let bend = editor_aqua::frame::strip::RADIUS.px();
        return [
            ("left tab", tab.x - bend),
            ("right tab", tab.right() + bend),
        ]
        .into_iter()
        .map(|(name, x)| {
            (
                name,
                Rect::from_edges(x - 4.0, sheet.y - 3.0, x + 4.0, sheet.y + 1.0),
            )
        })
        .collect();
    }
    let right = sheet.right() - CORNER;
    let bottom = sheet.bottom() - CORNER;
    [
        ("top right", right, sheet.y),
        ("bottom right", right, bottom),
        ("bottom left", sheet.x, bottom),
    ]
    .into_iter()
    .map(|(name, x, y)| (name, Rect::from_edges(x, y, x + CORNER, y + CORNER)))
    .collect()
}

#[test]
fn scrolling_a_thread_leaves_the_rounded_corners_of_its_sheet_alone() {
    use aqua_core::{Rect, Size};
    use test_support::editor::shell::{crop, render_frame};

    const SHEET_MARGIN: f32 = 12.0;
    let forge = corner_forge();
    let corners = |width: f32, count: u64| {
        let mut opened =
            ThreadShell::open_stubbed(&forge, "corner-host", "corner-thread", Motion::Reduced);
        opened
            .shell
            .entry
            .workspace_mut()
            .unwrap()
            .drain_domains(&mut opened.shell.core, &opened.resources.images);
        opened.workspace().conversation_mut().landing = None;
        replies(&mut opened, count);
        let mut window = opened.window("corner");
        window.inner_size.width = width.into();
        let ThreadShell { mut shell, .. } = opened;
        let mut runtime = headless(window.clone());
        let mut ui = editor_aqua::shell::host::ShellResources::for_runtime(&runtime, 1.0)
            .unwrap()
            .ui;
        ui.host_mut()
            .motion_mut()
            .set_reduced_motion(aqua_ui::motion::ReducedMotion::Reduce, 0.0);
        ui.set_viewport(width, 700.0, 1.0);
        let mut root = RootViews::default();
        let element = root.build(&mut shell, &mut ui, &window).unwrap();
        ui.mount(|_| element).unwrap();
        for frame in 1..=3 {
            ui.build_frame().unwrap();
            runtime.dispatch_frame_completed(
                &mut RootFrames {
                    root: &mut root,
                    shell: &mut shell,
                    ui: &mut ui,
                },
                window_id(),
                frame,
            );
        }
        ui.build_frame().unwrap();
        let fade = ui
            .tree()
            .sole_node_with_key(aqua_ui::tree::hash_key(aqua_ui::element::Key::from(
                "conversation-edge-top",
            )))
            .and_then(|node| ui.tree().paint(node))
            .unwrap()
            .opacity
            .unwrap_or(1.0);
        let thread = keyed(&ui, "thread-workspace").unwrap();
        let sheet = Rect {
            w: keyed(&ui, "artisan-thread-outline").unwrap().w - SHEET_MARGIN,
            ..thread
        };
        let image = render_frame(&runtime, &ui, Size::new(width, 700.0));
        let shots = sheet_corners(&ui, sheet, width)
            .into_iter()
            .map(|(name, rect)| (name, crop(&image, rect)))
            .collect::<Vec<_>>();
        if count > 1 && width >= 500.0 {
            let card = keyed(&ui, "composer-card").unwrap();
            let below = Rect::from_edges(card.x, card.bottom(), card.right(), sheet.bottom());
            let transcript =
                editor_aqua::shell::wheel::keyed_node(&ui, "conversation-transcript").unwrap();
            assert!(ui.tree_mut().scroll_to(transcript, aqua_core::Point::ZERO));
            ui.build_frame().unwrap();
            let above = render_frame(&runtime, &ui, Size::new(width, 700.0));
            assert!(
                crop(&above, below) == crop(&image, below),
                "a strip of the transcript shows below the composer in a {width}px window"
            );
        }
        (fade, shots)
    };
    for width in [320.0, 430.0, 1000.0, 1800.0] {
        let (resting, expected) = corners(width, 1);
        let (scrolled, painted) = corners(width, 40);
        test_support::assert_near!(resting, 0.0);
        test_support::assert_near!(scrolled, 1.0);
        for ((name, expected), (_, painted)) in expected.iter().zip(&painted) {
            assert!(
                expected == painted,
                "scrolling the thread repainted the {name} corner of the sheet in a {width}px window"
            );
        }
    }
}
