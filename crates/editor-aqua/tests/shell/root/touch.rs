use super::{keyed, rebuild, replies, wide};
use aqua::touch::TouchGestures;
use aqua_core::{InputEvent, Point, PointerButton, PointerEvent, PointerKind};
use artisan_api::{EngineConfig, EngineId, ProjectId, Thread, ThreadId};
use editor_aqua::shell::application::SectionViews;
use editor_aqua::shell::host::Shell;
use editor_aqua::shell::root::RootViews;
use std::time::Duration;
use test_support::editor::forge::{StubForge, empty_state};
use test_support::editor::shell::{Motion, RootFrames, ThreadShell, headless, window_id};

struct Fingers<'a> {
    root: &'a mut RootViews,
    shell: &'a mut Shell,
    ui: &'a mut aqua::UiApp,
}

impl aqua::Application for Fingers<'_> {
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
        event: &InputEvent,
    ) {
        let pre = self.root.pre_input(self.shell, self.ui, event, ctx.now());
        let consumed = pre.unwrap_or_else(|| {
            aqua::Application::on_input(self.ui, ctx, id, event);
            self.ui.last_input_consumed()
        });
        self.root
            .input(self.shell, self.ui, ctx, id, event, consumed);
    }

    fn build_scene(
        &mut self,
        _: &aqua::prelude::ObservedWindowState,
        _: aqua::Instant,
    ) -> Option<aqua::Instant> {
        None
    }
}

fn after(millis: u64) -> aqua::Instant {
    aqua::Instant::ZERO + Duration::from_millis(millis)
}

fn touches(event: &InputEvent) -> bool {
    matches!(
        event,
        InputEvent::PointerDown(pointer, _)
        | InputEvent::PointerUp(pointer, _)
        | InputEvent::PointerMove(pointer)
            if pointer.kind == PointerKind::Touch
    )
}

fn hold(
    root: &mut RootViews,
    shell: &mut Shell,
    ui: &mut aqua::UiApp,
    window: &aqua::prelude::ObservedWindowState,
    at: Point,
) {
    let finger = |buttons| PointerEvent {
        detail: aqua_core::PointerDetail::NOT_REPORTED,
        contact: 7,
        kind: PointerKind::Touch,
        position: at,
        buttons,
    };
    let target = ui.touch_target(at);
    let mut gestures = TouchGestures::default();
    let mut recognized = gestures.input(
        &InputEvent::PointerDown(finger(1), PointerButton::Primary),
        after(0),
        |_| target,
    );
    recognized.extend(gestures.advance(after(150)));
    recognized.extend(gestures.advance(after(600)));
    recognized.extend(gestures.input(
        &InputEvent::PointerUp(finger(0), PointerButton::Primary),
        after(700),
        |_| target,
    ));
    for event in &recognized {
        if touches(event) {
            if root.pre_input(shell, ui, event, after(150)).is_none() {
                aqua_ui::events::dispatch_input(ui.tree_mut(), event);
            }
        } else {
            headless(window.clone()).dispatch_input(
                &mut Fingers { root, shell, ui },
                window_id(),
                event,
            );
        }
    }
    if ui.edit_menu() == Some(aqua_core::EditMenu::Reading) && gestures.take_edit_menu().is_some() {
        root.touch_selected();
    }
    headless(window.clone()).dispatch_frame_completed(
        &mut RootFrames { root, shell, ui },
        window_id(),
        1,
    );
    rebuild(root, shell, ui, window);
}

fn centre(bounds: aqua_core::Rect) -> Point {
    Point::new(bounds.x + bounds.w / 2.0, bounds.y + bounds.h / 2.0)
}

fn shown(ui: &aqua::UiApp, text: &str) -> aqua_core::Rect {
    let tree = ui.tree();
    let mut pending = vec![tree.root().expect("a mounted tree has a root")];
    while let Some(node) = pending.pop() {
        let record = tree.get(node).expect("a traversed node exists");
        if matches!(&record.kind, aqua_ui::tree::NodeKind::Text(content) if content.text() == text)
        {
            return tree.visual_rect(node).expect("shown text has bounds");
        }
        pending.extend(record.children.iter().copied());
    }
    panic!("{text:?} is not shown");
}

#[test]
fn holding_a_finger_on_a_thread_row_opens_its_menu() {
    let project = artisan_api::Project {
        id: ProjectId::new(),
        path: "/work/layout".into(),
        name: "layout".into(),
        seq: 0,
        created_at: 0,
        removed: false,
    };
    let listed = Thread {
        id: ThreadId::from("hold-thread"),
        project_id: project.id.clone(),
        title: Some("Review the layout".into()),
        config: EngineConfig::new(EngineId::Claude),
        activity_seq: 1,
        activity_at: artisan_api::now(),
        prompted_at: Some(artisan_api::now()),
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
    };
    let state = artisan_api::State {
        projects: vec![project],
        threads: vec![listed],
        ..empty_state()
    };
    let forge = editor_aqua::core::runtime::runtime()
        .block_on(StubForge::serve(state, axum::Router::new()));
    let mut opened = ThreadShell::open_stubbed(&forge, "hold-host", "hold-thread", Motion::Reduced);
    let window = wide(&mut opened, 1400.0);
    let ThreadShell {
        mut shell,
        mut resources,
        ..
    } = opened;
    shell.core.set_sidebar_visible(true);
    shell
        .entry
        .workspace_mut()
        .expect("the thread opens in a workspace")
        .drain_domains(&mut shell.core, &resources.images);
    let mut root = RootViews::default();
    let element = root.build(&mut shell, &mut resources.ui, &window).unwrap();
    resources.ui.mount(|_| element).unwrap();
    resources.ui.layout().unwrap();
    resources.ui.build_frame().unwrap();
    assert!(keyed(&resources.ui, "sidebar-menu").is_none());
    let at =
        centre(keyed(&resources.ui, "sidebar-thread-hold-thread").expect("the thread is listed"));
    hold(&mut root, &mut shell, &mut resources.ui, &window, at);
    assert!(
        keyed(&resources.ui, "sidebar-menu").is_some(),
        "a held finger opens the thread actions"
    );
}

#[test]
fn holding_a_finger_on_a_reply_selects_a_word_and_offers_to_copy_it() {
    let mut opened = ThreadShell::open("select-host", "select-thread", Motion::Reduced);
    replies(&mut opened, 1);
    opened.workspace().conversation_mut().landing = None;
    let window = wide(&mut opened, 1400.0);
    let ThreadShell {
        mut shell,
        mut resources,
        ..
    } = opened;
    let mut root = RootViews::default();
    let element = root.build(&mut shell, &mut resources.ui, &window).unwrap();
    resources.ui.mount(|_| element).unwrap();
    resources.ui.layout().unwrap();
    resources.ui.build_frame().unwrap();
    let reply = shown(&resources.ui, "Reply 0.");
    let at = Point::new(reply.x + 6.0, reply.y + reply.h / 2.0);
    hold(&mut root, &mut shell, &mut resources.ui, &window, at);
    assert_eq!(
        resources.ui.selected_text().as_deref().map(str::trim),
        Some("Reply")
    );
    assert!(
        keyed(&resources.ui, "copy-menu-rows").is_some(),
        "the selected word comes with the copy menu"
    );
}
