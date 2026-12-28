use artisan_api::{
    DirListing, EngineConfig, EngineId, Project, ProjectId, RunStatus, Thread, ThreadId,
};
use editor_aqua::sidebar::geometry::{
    Entries, Entry, OlderThreads, PageDirection, PageLoad, PageState, PaneDistances, page_direction,
};
use editor_aqua::sidebar::list::{HostSnapshot, Lists, RowData, RowState, Scene};
use editor_aqua::sidebar::picker::FolderPicker;

pub(super) struct Host {
    pub(super) id: editor_core::HostId,
    pub(super) projects: Vec<Project>,
    pub(super) repository: Option<&'static str>,
    pub(super) threads: Vec<Thread>,
    pub(super) waiting: Vec<ThreadId>,
    pub(super) working: Vec<ThreadId>,
}

impl Host {
    pub(super) fn new(project: Project, threads: Vec<Thread>) -> Self {
        Self {
            id: editor_core::HostId(project.path.clone()),
            projects: vec![project],
            repository: Some("https://github.com/owner/repository/"),
            threads,
            waiting: Vec::new(),
            working: Vec::new(),
        }
    }

    fn listed(&self, open: Option<&ThreadId>, now: i64) -> Lists {
        Lists::of(
            &[self],
            Scene {
                selected: open.map(|thread| (&self.id, thread)),
                query: "",
                now,
            },
        )
    }
}

pub(super) fn threads(entries: &Entries) -> Vec<&RowData> {
    entries
        .iter()
        .filter_map(|entry| match entry {
            Entry::Thread(row) => Some(row.as_ref()),
            Entry::Project(_) | Entry::Heading(_) | Entry::Hit(_) => None,
        })
        .collect()
}

#[test]
fn production_thread_visuals_ellipsize_and_scope_working_pulse() {
    for selected in [false, true] {
        check_thread_visuals(selected);
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "one scene walk checks every visual layer of a thread row in order"
)]
fn check_thread_visuals(selected: bool) {
    use aqua::{UiApp, prelude::DisplayItem};
    use aqua_text::{RunId, SharedFonts, SharedRuns};
    use aqua_ui::element::Container;
    use editor_aqua::sidebar::{controller::Sidebar, list::Title};
    use editor_aqua::ui::theme::ArtisanTheme;

    let sidebar = Sidebar::new();
    let row = RowData {
        host: editor_core::HostId("test".into()),
        group: std::rc::Rc::new(editor_sidebar::grouping::Group {
            key: editor_sidebar::grouping::GroupKey::folder(
                &editor_core::HostId("test".into()),
                &ProjectId::scratch(),
            ),
            label: "project".into(),
            remote: false,
        }),
        remote: false,
        engine: EngineId::Claude,
        activity: (0, 0),
        id: ThreadId::new(),
        title: Title::Named(
            "A long conversation title that should be shortened for the sidebar".into(),
        ),
        project: ProjectId::new(),
        state: RowState::Working,
        selected,
        settleable: false,
        matched: Vec::new(),
    };
    let factory = sidebar.thread_visual_factory(&ArtisanTheme::resolved(), false);
    let visuals = factory(&row, row.title.as_str());
    let runs = SharedRuns::new();
    let fonts = SharedFonts::new();
    editor_aqua::ui::fonts::register_bundled_fonts(&fonts);
    let mut app = UiApp::new(fonts, runs.clone());
    app.mount(|_| {
        Container::new()
            .width(90.0)
            .layout("column")
            .child(visuals.title)
            .child(visuals.dot.expect("a working thread has a status dot"))
            .build()
    })
    .expect("mount the thread title and working dot");
    app.set_viewport(90.0, 100.0, 1.0);
    app.build_frame().expect("lay out the narrow thread row");
    let run = app
        .scene()
        .ordered()
        .find_map(|(_, item)| {
            if let DisplayItem::Text { run, .. } = item {
                Some(run.clone())
            } else {
                None
            }
        })
        .expect("the thread title is painted");
    let registry = runs.lock();
    let layout = registry
        .resolve_expected(RunId(run.id), run.revision)
        .expect("resolve the painted thread title")
        .layout;
    assert!(
        layout.display_text().ends_with('…'),
        "the narrow row should truncate its title (selected = {selected})"
    );
    assert_eq!(
        layout.source_len(),
        row.title.as_str().len(),
        "truncation should preserve the full title (selected = {selected})"
    );
    drop(registry);
    let scene = app.tree_mut().emit_scene();
    assert!(
        scene
            .iter()
            .any(|(_, item)| matches!(item, DisplayItem::PushQuadPulse(_))),
        "the working dot should pulse (selected = {selected})"
    );
    assert!(
        scene
            .iter()
            .any(|(_, item)| matches!(item, DisplayItem::PopQuadPulse)),
        "the pulse should end after the working dot (selected = {selected})"
    );

    for (policy, host_reduced) in [
        (editor_ui::theme::Motion::Full, true),
        (editor_ui::theme::Motion::Reduced, false),
    ] {
        let mut theme = ArtisanTheme::resolved();
        theme.interaction.motion = policy;
        let reduced = sidebar.thread_visual_factory(&theme, host_reduced)(&row, row.title.as_str());
        let dot = reduced.dot.expect("reduced motion keeps the working dot");
        let mut app = UiApp::new(SharedFonts::new(), SharedRuns::new());
        app.set_viewport(90.0, 100.0, 1.0);
        app.mount(|_| Container::new().child(dot).build())
            .expect("replace the working row after a motion preference change");
        app.build_frame().expect("lay out the reduced motion dot");
        assert!(
            !app.tree_mut().emit_scene().iter().any(|(_, item)| matches!(
                item,
                DisplayItem::PushQuadPulse(_) | DisplayItem::PopQuadPulse
            )),
            "the working dot should stop for {policy:?}, host reduced = {host_reduced}, selected = {selected}"
        );
    }
}

#[test]
fn dispatch_reports_visible_changes_and_ignores_idempotent_actions() {
    use editor_aqua::sidebar::{
        controller::Sidebar,
        view::{ViewAction, dispatch},
    };

    let directory = tempfile::tempdir().unwrap();
    let mut core = test_support::editor::core::test_core(&directory.path().join("editor"));
    let mut sidebar = Sidebar::new();
    sidebar.sync(&core, 0);
    assert!(!dispatch(&mut sidebar, &mut core, ViewAction::DismissError));
    assert!(!dispatch(
        &mut sidebar,
        &mut core,
        ViewAction::NewThread(None)
    ));
    assert!(!sidebar.drain(&mut core, 0));
}

impl HostSnapshot for Host {
    fn host_id(&self) -> &editor_core::HostId {
        &self.id
    }
    fn threads(&self) -> impl Iterator<Item = &Thread> {
        self.threads.iter()
    }
    fn thread(&self, id: &ThreadId) -> Option<&Thread> {
        self.threads.iter().find(|thread| thread.id == *id)
    }
    fn project(&self, id: &ProjectId) -> Option<&Project> {
        self.projects.iter().find(|project| project.id == *id)
    }
    fn repository_url(&self, _: &ProjectId) -> Option<&str> {
        self.repository
    }
    fn is_waiting(&self, id: &ThreadId) -> bool {
        self.waiting.contains(id)
    }
    fn is_working(&self, id: &ThreadId) -> bool {
        self.working.contains(id)
    }
    fn run_status(&self, _: &ThreadId) -> Option<RunStatus> {
        Some(RunStatus::Failed)
    }
}

pub(super) fn thread(project: &ProjectId, seq: u64, age: i64) -> Thread {
    Thread {
        id: ThreadId::new(),
        project_id: project.clone(),
        title: Some(format!("thread {seq}")),
        config: EngineConfig::new(EngineId::Claude),
        activity_seq: seq,
        activity_at: 1_000_000_000 - age,
        read_seq: seq,
        marked_unread: false,
        settled_seq: 0,
        seq,
        created_at: 0,
        updated_at: 0,
        archived: false,
        parent_thread_id: None,
        spawned_by: None,
        parked_until: None,
        background_work: false,
    }
}

#[test]
fn project_threads_merge_across_forges_without_losing_ownership() {
    use editor_aqua::sidebar::faces::Face;
    let forge = |path: &str, seq, age| {
        let project = Project {
            id: ProjectId::new(),
            path: path.into(),
            name: "repository".into(),
            seq: 0,
            created_at: 0,
            removed: false,
            web_url: None,
        };
        let mut work = thread(&project.id, seq, age);
        work.id = ThreadId::from("shared-id");
        let mut done = thread(&project.id, seq - 1, age + 10);
        done.settled_seq = done.activity_seq;
        Host::new(project, vec![work, done])
    };
    let desktop = forge("/desktop", 800, 200);
    let mini = forge("/mini", 10, 100);
    let scene = |query| Scene {
        selected: Some((&mini.id, &mini.threads[0].id)),
        query,
        now: 1_000_000_000,
    };
    let combined = Lists::of(&[&desktop, &mini], scene(""));
    let working = combined.entries(&desktop, Face::Working);
    let labels: Vec<_> = working
        .sections()
        .map(|section| section.group.label.as_str())
        .collect();
    assert_eq!(labels, ["owner/repository"], "one repository, one group");
    let rows = threads(&working);
    let [newest, older] = rows.as_slice() else {
        panic!("expected both machines' rows: {rows:?}");
    };
    assert_eq!((&newest.host, newest.selected), (&mini.id, true));
    assert_eq!((&older.host, older.selected), (&desktop.id, false));
    assert_ne!(working.key(1), working.key(2));
    assert_eq!(threads(&combined.entries(&mini, Face::Working)), rows);
    assert_eq!(threads(&combined.entries(&desktop, Face::Settled)).len(), 2);
    let filtered = Lists::of(&[&desktop, &mini], scene("thread 800"));
    let found = filtered.entries(&mini, Face::Working);
    assert_eq!(
        threads(&found)
            .iter()
            .map(|row| &row.host)
            .collect::<Vec<_>>(),
        [&desktop.id]
    );
}

#[test]
fn long_thread_titles_leave_the_whole_working_dot_inside_the_sidebar() {
    use aqua_core::DisplayItem;
    use editor_aqua::core::CoreEvent;
    use editor_aqua::shell::application::SectionViews;
    use editor_aqua::shell::root::RootViews;
    use test_support::editor::shell::{Motion, ThreadShell};

    let mut opened = ThreadShell::open("desktop", "open", Motion::Full);
    let mut window = opened.window("sidebar");
    window.scale_factor = 1.25;
    let ui = &mut opened.resources.ui;
    ui.set_viewport(1000.0, 700.0, 1.25);
    ui.tree_mut().set_layout_pixel_scale(Some(1.25));
    let shell = &mut opened.shell;
    let host = shell.core.host_mut(&opened.host.id).unwrap();
    let project = Project {
        id: ProjectId::scratch(),
        name: "No project".into(),
        path: "/scratch".into(),
        seq: 1,
        created_at: 0,
        removed: false,
        web_url: None,
    };
    for (seq, title) in [
        (3, "Review the conversation spacing and alignment"),
        (2, "Review"),
    ] {
        let mut work = thread(&project.id, seq, 0);
        work.title = Some(title.into());
        work.background_work = true;
        host.threads.insert(work.id.clone(), work);
    }
    host.projects.insert(project.id.clone(), project);
    shell.core.set_sidebar_visible(true);
    let workspace = shell.entry.workspace_mut().unwrap();
    workspace.handle_event(&shell.core, &CoreEvent::ScreenChanged, false);
    workspace.finish_events(&mut shell.core, ui);
    workspace.drain_domains(&mut shell.core, &opened.resources.images);
    let mut root = RootViews::default();
    let element = root.build(shell, ui, &window).unwrap();
    ui.mount(|_| element).unwrap();
    ui.build_frame().unwrap();

    let scene = ui.tree_mut().emit_scene();
    let dots = scene
        .split(|(_, item)| matches!(item, DisplayItem::PushQuadPulse(_)))
        .skip(1)
        .map(|pulse| {
            let (node, _) = pulse
                .iter()
                .take_while(|(_, item)| !matches!(item, DisplayItem::PopQuadPulse))
                .find(|(_, item)| matches!(item, DisplayItem::BackgroundPaint { .. }))
                .expect("the working dot is painted");
            let dot = ui.tree().visual_rect(*node).unwrap();
            let clip = ui.tree().observe_clip(*node);
            assert!(
                !dot.is_empty() && dot.right() <= clip.right(),
                "{dot:?} exceeds {clip:?}"
            );
            dot.x
        })
        .collect::<Vec<_>>();
    let [long, short] = dots.as_slice() else {
        panic!("expected two working dots, found {dots:?}");
    };
    test_support::assert_near!(*long, *short);
}

#[test]
fn live_state_outranks_age_and_settled_threads_leave_the_working_list() {
    use editor_aqua::sidebar::faces::Face;

    let project = work_project(&ProjectId::new(), 0, false);
    let day = 86_400_000;
    let mut waiting = thread(&project.id, 5, day * 2);
    waiting.parked_until = Some(1_000_000_001);
    waiting.marked_unread = true;
    let mut settled = thread(&project.id, 4, 0);
    settled.settled_seq = 4;
    let older = thread(&project.id, 3, day * 2);
    let live = waiting.id.clone();
    let mut host = Host::new(project, vec![older, settled.clone(), waiting]);
    host.waiting.push(live.clone());
    host.working.push(live.clone());
    let lists = host.listed(None, 1_000_000_000);
    let working = lists.entries(&host, Face::Working);
    let [row] = threads(&working)[..] else {
        panic!("the older idle thread is not listed: {working:?}");
    };
    assert_eq!((&row.id, row.state), (&live, RowState::Waiting));
    assert_eq!(row.group.label, "owner/repository");
    let done = lists.entries(&host, Face::Settled);
    assert_eq!(
        threads(&done).iter().map(|row| &row.id).collect::<Vec<_>>(),
        [&settled.id]
    );
    assert_eq!(
        lists.next_tick(),
        None,
        "none of these rows moves with time"
    );
}

mod grouping;
mod picker;

#[test]
fn paging_retries_only_after_scroll_and_hidden_threads_stop_older_loading() {
    let mut distances = PaneDistances {
        viewport_height: 400.0,
        above: 700.0,
        below: 0.0,
    };
    let mut state = PageState {
        load: PageLoad::Failed { scrolled: false },
        at_latest: true,
        has_older: true,
        older: OlderThreads::Shown,
    };
    assert_eq!(page_direction(distances, state), None);
    state.load = PageLoad::Failed { scrolled: true };
    assert_eq!(page_direction(distances, state), Some(PageDirection::Older));
    state.older = OlderThreads::Hidden;
    assert_eq!(page_direction(distances, state), None);
    state.at_latest = false;
    distances.above = 0.0;
    assert_eq!(page_direction(distances, state), Some(PageDirection::Newer));
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one host-recreation scenario walked step by step"
)]
fn removed_and_recreated_host_rejects_delayed_sidebar_completions() {
    use editor_aqua::core::Screen;
    use editor_aqua::sidebar::controller::Sidebar;
    use test_support::editor::core::{Delivered, connect, stub_host};

    let directory = tempfile::tempdir().unwrap();
    let mut core = test_support::editor::core::test_core(&directory.path().join("editor"));
    let forge = stub_forge();
    let config = stub_host("same-host", "Forge", &forge);
    let id = config.id.clone();
    connect(&mut core, &config);
    core.navigate(Screen::NewThread {
        host: id.clone(),
        project: None,
    });
    let first = core.host(&id).unwrap().instance();
    let mut sidebar = Sidebar::new();
    sidebar.sync(&core, 0);
    sidebar.add_project(&core);
    picker::legacy(&forge);
    forge.take("GET", "/fs/list").respond(folder("/root"));
    drain_until(
        &mut sidebar,
        &mut core,
        "the first folder listing",
        |sidebar| {
            sidebar
                .picker
                .as_ref()
                .is_some_and(|picker| picker.current().is_some())
        },
    );
    let create = add_this_folder(&sidebar, &core);
    editor_aqua::sidebar::view::dispatch(&mut sidebar, &mut core, create);
    assert!(sidebar.picker.as_ref().unwrap().creating());
    let late_create = forge.take("POST", "/projects");
    let old_project = Project {
        id: ProjectId::new(),
        path: "/old".into(),
        name: "old".into(),
        seq: 0,
        created_at: 0,
        removed: false,
        web_url: None,
    };
    core.remove_host(&id).unwrap();
    assert!(core.host_if_instance(&id, first).is_none());
    sidebar.drain(&mut core, 0);
    assert!(sidebar.error.is_none());
    assert!(sidebar.picker.is_none());
    connect(&mut core, &config);
    let replacement = core.host(&id).unwrap().instance();
    assert_ne!(first, replacement);
    core.navigate(Screen::NewThread {
        host: id.clone(),
        project: None,
    });
    sidebar.sync(&core, 0);
    assert!(sidebar.picker.is_none());
    let drag = editor_aqua::core::DraggedThread {
        host: id.clone(),
        thread: ThreadId::new(),
        title: "drag".into(),
    };
    assert!(!editor_aqua::sidebar::view::dispatch(
        &mut sidebar,
        &mut core,
        editor_aqua::sidebar::view::ViewAction::ThreadDragStarted {
            payload: drag.clone(),
            instance: first,
            offset: aqua_core::Point::new(1.0, 2.0),
        }
    ));
    assert!(sidebar.drain_effects().is_empty());
    assert_eq!(sidebar.drag_instance(&core, &drag), None);
    assert!(!editor_aqua::sidebar::view::dispatch(
        &mut sidebar,
        &mut core,
        editor_aqua::sidebar::view::ViewAction::ThreadDragStarted {
            payload: drag.clone(),
            instance: replacement,
            offset: aqua_core::Point::new(1.0, 2.0),
        }
    ));
    assert!(matches!(
        sidebar.drain_effects().as_slice(),
        [editor_aqua::sidebar::controller::SidebarEffect::ShowDragPreview { .. }]
    ));
    assert_eq!(sidebar.drag_instance(&core, &drag), Some(replacement));
    let mut other = drag.clone();
    other.thread = ThreadId::new();
    assert_eq!(sidebar.drag_instance(&core, &other), None);
    assert!(!editor_aqua::sidebar::view::dispatch(
        &mut sidebar,
        &mut core,
        editor_aqua::sidebar::view::ViewAction::ThreadDragEnded {
            host: id.clone(),
            instance: first,
            thread: drag.thread.clone(),
        }
    ));
    assert!(sidebar.drain_effects().is_empty());
    assert!(!editor_aqua::sidebar::view::dispatch(
        &mut sidebar,
        &mut core,
        editor_aqua::sidebar::view::ViewAction::ThreadDragEnded {
            host: id.clone(),
            instance: replacement,
            thread: drag.thread.clone(),
        }
    ));
    assert!(matches!(
        sidebar.drain_effects().as_slice(),
        [editor_aqua::sidebar::controller::SidebarEffect::HideDragPreview]
    ));
    assert_eq!(sidebar.drag_instance(&core, &drag), None);
    assert!(!editor_aqua::sidebar::view::dispatch(
        &mut sidebar,
        &mut core,
        editor_aqua::sidebar::view::ViewAction::OpenThread {
            host: id.clone(),
            instance: first,
            thread: ThreadId::new(),
        },
    ));
    sidebar.add_project(&core);
    picker::legacy(&forge);
    forge.take("GET", "/fs/list").respond(folder("/new"));
    drain_until(
        &mut sidebar,
        &mut core,
        "the replacement's folder listing",
        |sidebar| sidebar.picker.as_ref().and_then(FolderPicker::current) == Some("/new"),
    );
    let new_rename = ThreadId::new();
    sidebar.rename = Some(editor_aqua::sidebar::controller::ThreadTarget {
        host: id.clone(),
        instance: replacement,
        thread: new_rename.clone(),
    });
    sidebar.rename_generation = 2;
    assert!(!editor_aqua::sidebar::view::dispatch(
        &mut sidebar,
        &mut core,
        editor_aqua::sidebar::view::ViewAction::DismissRenameFor {
            host: id.clone(),
            instance: replacement,
            thread: new_rename.clone(),
            generation: 1,
        },
    ));
    assert!(!editor_aqua::sidebar::view::dispatch(
        &mut sidebar,
        &mut core,
        editor_aqua::sidebar::view::ViewAction::DismissRenameFor {
            host: id.clone(),
            instance: first,
            thread: new_rename.clone(),
            generation: 2,
        },
    ));
    sidebar.error = Some(editor_aqua::core::Problem::new("new host error"));
    let delivered = Delivered::watch(sidebar.wake_mailbox().unwrap());
    late_create.respond(&old_project);
    delivered.wait("the removed host's project creation");
    sidebar.drain(&mut core, 0);
    assert_eq!(
        sidebar
            .error
            .as_ref()
            .map(editor_aqua::core::Problem::headline),
        Some("new host error")
    );
    assert_eq!(
        sidebar.rename.as_ref().map(|target| &target.thread),
        Some(&new_rename)
    );
    assert!(sidebar.picker.is_some());
    assert_eq!(
        sidebar.picker.as_ref().and_then(FolderPicker::current),
        Some("/new")
    );
    assert_eq!(
        core.screen(),
        &Screen::NewThread {
            host: id.clone(),
            project: None
        }
    );
    editor_aqua::sidebar::view::dispatch(
        &mut sidebar,
        &mut core,
        editor_aqua::sidebar::view::ViewAction::ThreadDragStarted {
            payload: drag.clone(),
            instance: replacement,
            offset: aqua_core::Point::new(1.0, 2.0),
        },
    );
    assert_eq!(sidebar.drag_instance(&core, &drag), Some(replacement));
    core.remove_host(&id).unwrap();
    assert_eq!(sidebar.drag_instance(&core, &drag), None);
    connect(&mut core, &config);
    assert_ne!(core.host(&id).unwrap().instance(), replacement);
    assert_eq!(sidebar.drag_instance(&core, &drag), None);
}

#[test]
fn thread_menu_accepts_context_menu_key_and_shift_f10() {
    use aqua_core::{Key, KeyEvent, Modifiers, NamedKey};
    use editor_aqua::sidebar::row::opens_aqua_keyboard_menu;

    let mut event = KeyEvent {
        key: Key::Named(NamedKey::ContextMenu),
        modifiers: Modifiers::default(),
        repeat: false,
    };
    assert!(opens_aqua_keyboard_menu(&event));
    event.key = Key::Named(NamedKey::Function(10));
    assert!(!opens_aqua_keyboard_menu(&event));
    event.modifiers = Modifiers::SHIFT;
    assert!(opens_aqua_keyboard_menu(&event));
}

#[test]
fn avatar_hash_uses_utf16_and_dither_is_deterministic() {
    use editor_aqua::sidebar::avatar::{lit, seed_hash, svg};
    assert_eq!(seed_hash(""), 0x811c_9dc5);
    assert_eq!(seed_hash("a"), 0xe40c_292c);
    let utf16_hash = [0xd83d_u16, 0xde00]
        .into_iter()
        .fold(0x811c_9dc5_u32, |hash, unit| {
            (hash ^ u32::from(unit)).wrapping_mul(0x0100_0193)
        });
    assert_eq!(seed_hash("😀"), utf16_hash);
    assert_eq!(svg("😀"), svg("😀"));
    assert!(!lit(0, 15));
}

#[test]
fn rail_hover_does_not_restart_an_active_animation() {
    use editor_aqua::sidebar::rail::{Glyph, RailMotion};
    use std::time::{Duration, Instant};
    let start = Instant::now();
    let mut motion = RailMotion::default();
    assert!(motion.play(Glyph::Pen, start));
    assert!(!motion.play(Glyph::Pen, start + Duration::from_millis(500)));
    assert_eq!(
        motion.progress(Glyph::Pen, start + Duration::from_millis(500)),
        Some(0.5)
    );
    assert!(motion.animating(start + Duration::from_millis(500)));
    assert!(motion.play(Glyph::Pen, start + Duration::from_millis(1000)));
    assert_eq!(
        motion.progress(Glyph::Pen, start + Duration::from_millis(1000)),
        Some(0.0)
    );
}

#[test]
fn settling_moves_a_thread_to_the_settled_list_and_new_activity_returns_it() {
    use editor_aqua::sidebar::faces::Face;

    let project = work_project(&ProjectId::new(), 0, false);
    let record = thread(&project.id, 4, 0);
    let id = record.id.clone();
    let mut host = Host::new(project, vec![record]);
    let shown = |host: &Host, open: Option<&ThreadId>, face| {
        threads(&host.listed(open, 1_000_000_000).entries(host, face))
            .into_iter()
            .map(|row| (row.state, row.selected, row.settleable))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        shown(&host, Some(&id), Face::Working),
        [(RowState::Idle, true, true)]
    );
    host.threads[0].parked_until = Some(1_000_000_100);
    assert_eq!(
        shown(&host, None, Face::Working),
        [(RowState::Parked, false, true)]
    );
    host.threads[0].parked_until = None;
    host.threads[0].settled_seq = 4;
    assert_eq!(shown(&host, Some(&id), Face::Working), []);
    assert_eq!(
        shown(&host, Some(&id), Face::Settled),
        [(RowState::Idle, true, false)]
    );
    host.threads[0].activity_seq = 5;
    assert_eq!(
        shown(&host, Some(&id), Face::Working),
        [(RowState::Failed, true, true)]
    );
    assert_eq!(shown(&host, Some(&id), Face::Settled), []);
    host.working.push(id);
    assert_eq!(
        shown(&host, None, Face::Working),
        [(RowState::Working, false, false)]
    );
}

#[test]
fn message_search_results_do_not_follow_a_switch_to_another_host() {
    use artisan_api::{ItemId, TextHit};
    use editor_aqua::core::Screen;
    use editor_aqua::sidebar::controller::Sidebar;
    use test_support::editor::core::{Delivered, stub_host};

    let directory = tempfile::tempdir().unwrap();
    let mut core = test_support::editor::core::test_core(&directory.path().join("editor"));
    let first_forge = stub_forge();
    let second_forge = stub_forge();
    let first = stub_host("first", "first", &first_forge);
    let second = stub_host("second", "second", &second_forge);
    connect_live(&mut core, &first);
    connect_live(&mut core, &second);
    core.navigate(Screen::NewThread {
        host: first.id.clone(),
        project: None,
    });
    let mut sidebar = Sidebar::new();
    sidebar.sync(&core, 0);
    sidebar.search.borrow_mut().set_text("needle");
    sidebar.search_text(&core);
    let hit = |thread: &str| TextHit {
        thread_id: ThreadId(thread.into()),
        thread_title: Some("Found".into()),
        project_id: ProjectId::new(),
        item_id: ItemId(format!("{thread}-item")),
        position: 1,
        created_at: 0,
        snippet: "a needle here".into(),
        matched: (2, 8),
        offset: (0, 0),
        length: 6,
    };
    first_forge
        .take("GET", "/search/text")
        .respond(vec![hit("first-thread")]);
    drain_until(
        &mut sidebar,
        &mut core,
        "the first host's matches",
        |sidebar| !sidebar.lists.hits.is_empty(),
    );
    assert_eq!(sidebar.lists.hits.len(), 1);

    sidebar.search_text(&core);
    let delivered = Delivered::watch(sidebar.wake_mailbox().unwrap());
    first_forge
        .take("GET", "/search/text")
        .respond(vec![hit("late-first-thread")]);
    delivered.wait("the first host's late matches");

    core.navigate(Screen::NewThread {
        host: second.id.clone(),
        project: None,
    });
    sidebar.sync(&core, 0);
    assert!(
        sidebar.lists.hits.is_empty(),
        "the first host's matches must not be offered on the second host"
    );
    let on_second = second_forge.take("GET", "/search/text");
    assert!(
        on_second
            .query()
            .is_some_and(|query| query.contains("needle")),
        "the search restarts on the second host: {on_second:?}"
    );

    sidebar.drain(&mut core, 0);
    assert!(
        sidebar.lists.hits.is_empty(),
        "a late search from the first host must not land on the second"
    );
}

#[test]
fn a_rename_failure_from_an_earlier_visit_to_the_same_host_is_not_shown_after_returning() {
    use axum::http::StatusCode;
    use editor_aqua::core::Screen;
    use editor_aqua::sidebar::controller::Sidebar;
    use test_support::editor::core::{Delivered, stub_host};

    let directory = tempfile::tempdir().unwrap();
    let mut core = test_support::editor::core::test_core(&directory.path().join("editor"));
    let first_forge = stub_forge();
    let second_forge = stub_forge();
    let first = stub_host("first", "first", &first_forge);
    let second = stub_host("second", "second", &second_forge);
    connect_live(&mut core, &first);
    connect_live(&mut core, &second);
    let visit = |core: &mut editor_aqua::core::Core, host: &editor_aqua::core::HostConfig| {
        core.navigate(Screen::NewThread {
            host: host.id.clone(),
            project: None,
        });
    };
    visit(&mut core, &first);
    let instance = core.host(&first.id).unwrap().instance();
    let mut sidebar = Sidebar::new();
    sidebar.sync(&core, 0);
    let thread = known_thread(&mut core, &first_forge, &first.id);
    sidebar.rename = Some(editor_aqua::sidebar::controller::ThreadTarget {
        host: first.id.clone(),
        instance,
        thread: thread.clone(),
    });
    editor_aqua::sidebar::view::dispatch(
        &mut sidebar,
        &mut core,
        editor_aqua::sidebar::view::ViewAction::SubmitRename("Renamed".into()),
    );
    let late_rename = first_forge.take("PATCH", &format!("/threads/{thread}"));

    visit(&mut core, &second);
    sidebar.sync(&core, 0);
    visit(&mut core, &first);
    sidebar.sync(&core, 0);
    assert_eq!(core.host(&first.id).unwrap().instance(), instance);

    let delivered = Delivered::watch(sidebar.wake_mailbox().unwrap());
    late_rename.fail(
        StatusCode::INTERNAL_SERVER_ERROR,
        "internal",
        "rename refused",
    );
    test_support::wait::wait_until(
        "the host applies the failed rename",
        std::time::Duration::from_secs(10),
        || {
            core.drain_with(|_, _| {});
            core.host(&first.id)
                .is_some_and(|host| !host.has_requests_in_flight())
        },
    );
    delivered.wait("the first visit's rename failure");
    sidebar.drain(&mut core, 0);
    assert_eq!(
        sidebar.error, None,
        "a failure from before the host switch must not appear on the return visit"
    );
}

fn known_thread(
    core: &mut editor_aqua::core::Core,
    forge: &test_support::editor::forge::StubForge,
    host: &editor_aqua::core::HostId,
) -> ThreadId {
    let thread = thread(&ProjectId::new(), 1, 0);
    let id = thread.id.clone();
    forge.publish(artisan_api::Event::Thread { thread });
    test_support::wait::wait_until(
        "Forge's thread to reach the Editor",
        std::time::Duration::from_secs(10),
        || {
            core.drain_with(|_, _| {});
            core.host(host)
                .is_some_and(|data| data.threads.contains_key(&id))
        },
    );
    id
}

#[test]
fn a_rename_shows_in_the_sidebar_at_once_and_a_failure_restores_the_title() {
    use axum::http::StatusCode;
    use editor_aqua::core::Screen;
    use editor_aqua::sidebar::controller::Sidebar;
    use test_support::editor::core::stub_host;

    let directory = tempfile::tempdir().unwrap();
    let mut core = test_support::editor::core::test_core(&directory.path().join("editor"));
    let forge = stub_forge();
    let config = stub_host("rename", "Forge", &forge);
    connect_live(&mut core, &config);
    let project = Project {
        id: ProjectId::new(),
        path: "/work".into(),
        name: "work".into(),
        seq: 1,
        created_at: 0,
        removed: false,
        web_url: None,
    };
    forge.publish(artisan_api::Event::Project {
        project: project.clone(),
    });
    let mut known = thread(&project.id, 2, 0);
    known.title = Some("Before".into());
    let id = known.id.clone();
    forge.publish(artisan_api::Event::Thread { thread: known });
    core.navigate(Screen::NewThread {
        host: config.id.clone(),
        project: None,
    });
    let mut sidebar = Sidebar::new();
    let row_title = |sidebar: &Sidebar| {
        sidebar
            .lists
            .inbox
            .iter()
            .find(|row| row.id == id)
            .map(|row| row.title.as_str().to_owned())
    };
    test_support::wait::wait_until(
        "the thread's row",
        std::time::Duration::from_secs(10),
        || {
            core.drain_with(|_, _| {});
            sidebar.drain(&mut core, 0);
            row_title(&sidebar).is_some()
        },
    );
    sidebar.rename = Some(editor_aqua::sidebar::controller::ThreadTarget {
        host: config.id.clone(),
        instance: core.host(&config.id).unwrap().instance(),
        thread: id.clone(),
    });
    editor_aqua::sidebar::view::dispatch(
        &mut sidebar,
        &mut core,
        editor_aqua::sidebar::view::ViewAction::SubmitRename("After".into()),
    );
    sidebar.drain(&mut core, 0);
    assert_eq!(
        row_title(&sidebar).as_deref(),
        Some("After"),
        "the row shows the new title before Forge answers"
    );
    forge.take("PATCH", &format!("/threads/{id}")).fail(
        StatusCode::INTERNAL_SERVER_ERROR,
        "internal",
        "disk full",
    );
    test_support::wait::wait_until(
        "the rename failure",
        std::time::Duration::from_secs(10),
        || {
            core.drain_with(|_, _| {});
            sidebar.drain(&mut core, 0);
            sidebar.error.is_some()
        },
    );
    assert_eq!(
        row_title(&sidebar).as_deref(),
        Some("Before"),
        "the failed rename puts the old title back"
    );
    assert!(
        sidebar
            .error
            .as_ref()
            .is_some_and(|error| error.headline().starts_with("Couldn't rename this thread.")),
        "the sidebar says what failed: {:?}",
        sidebar.error
    );
}

pub(super) fn work_project(id: &ProjectId, seq: u64, removed: bool) -> Project {
    Project {
        id: id.clone(),
        path: "/work".into(),
        name: "work".into(),
        seq,
        created_at: 0,
        removed,
        web_url: None,
    }
}

fn two_computers_sharing_a_folder(
    core: &mut editor_aqua::core::Core,
) -> (
    [test_support::editor::forge::StubForge; 2],
    [editor_aqua::core::HostConfig; 2],
    [ProjectId; 2],
) {
    use test_support::editor::core::stub_host;
    let forges = [stub_forge(), stub_forge()];
    let configs = [
        stub_host("desk", "Desk", &forges[0]),
        stub_host("mini", "Mini", &forges[1]),
    ];
    let projects = [ProjectId::new(), ProjectId::new()];
    for ((forge, config), id) in forges.iter().zip(&configs).zip(&projects) {
        connect_live(core, config);
        forge.publish(artisan_api::Event::Project {
            project: work_project(id, 1, false),
        });
        forge.publish(artisan_api::Event::Thread {
            thread: thread(id, 2, 0),
        });
    }
    (forges, configs, projects)
}

#[test]
fn removing_a_merged_project_asks_every_computer_only_after_confirmation() {
    use axum::http::StatusCode;
    use editor_aqua::core::Screen;
    use editor_aqua::sidebar::controller::Sidebar;
    use editor_aqua::sidebar::view::{ProjectAction, ViewAction, dispatch};

    let directory = tempfile::tempdir().unwrap();
    let mut core = test_support::editor::core::test_core(&directory.path().join("editor"));
    let (forges, configs, projects) = two_computers_sharing_a_folder(&mut core);
    core.navigate(Screen::NewThread {
        host: configs[0].id.clone(),
        project: None,
    });
    let mut sidebar = Sidebar::new();
    let listed = |sidebar: &Sidebar| {
        sidebar
            .lists
            .inbox
            .iter()
            .map(|row| row.host.clone())
            .collect::<Vec<_>>()
    };
    test_support::wait::wait_until(
        "both computers' threads",
        std::time::Duration::from_secs(10),
        || {
            core.drain_with(|_, _| {});
            sidebar.drain(&mut core, 0);
            listed(&sidebar).len() == 2
        },
    );
    let inbox = sidebar.lists.inbox.iter();
    let groups: Vec<_> = inbox.map(|row| row.group.key.clone()).collect();
    let group = groups[0].clone();
    assert_eq!(
        groups[1], group,
        "the two computers' folders show as one project"
    );
    dispatch(
        &mut sidebar,
        &mut core,
        ViewAction::OpenProjectMenu {
            group: group.clone(),
            label: "work".into(),
            position: aqua_core::Point::new(0.0, 0.0),
        },
    );
    let act = |sidebar: &mut Sidebar, core: &mut editor_aqua::core::Core, action| {
        let generation = sidebar.menu_generation;
        dispatch(
            sidebar,
            core,
            ViewAction::ProjectMenuAction {
                group: group.clone(),
                generation,
                action,
            },
        );
    };
    act(&mut sidebar, &mut core, ProjectAction::ConfirmRemoval);
    act(&mut sidebar, &mut core, ProjectAction::Remove);
    assert!(
        forges
            .iter()
            .zip(&projects)
            .all(|(forge, id)| !forge.asked("DELETE", &format!("/projects/{id}"))),
        "nothing is removed before the confirmation"
    );
    act(&mut sidebar, &mut core, ProjectAction::ConfirmRemoval);
    forges[0]
        .take("DELETE", &format!("/projects/{}", projects[0]))
        .no_content();
    forges[0].publish(artisan_api::Event::Project {
        project: work_project(&projects[0], 3, true),
    });
    forges[1]
        .take("DELETE", &format!("/projects/{}", projects[1]))
        .fail(StatusCode::INTERNAL_SERVER_ERROR, "internal", "disk full");
    test_support::wait::wait_until(
        "the removal to land on one computer and fail on the other",
        std::time::Duration::from_secs(10),
        || {
            core.drain_with(|_, _| {});
            sidebar.drain(&mut core, 0);
            listed(&sidebar).len() == 1 && sidebar.error.is_some()
        },
    );
    assert_eq!(
        listed(&sidebar),
        vec![configs[1].id.clone()],
        "the threads leave the list only where the project was removed"
    );
    assert!(
        sidebar.error.as_ref().is_some_and(|error| error
            .headline()
            .starts_with("Couldn't remove this project.")),
        "the sidebar says what failed: {:?}",
        sidebar.error
    );
}

pub(super) fn shown_threads(
    sidebar: &editor_aqua::sidebar::controller::Sidebar,
    core: &editor_aqua::core::Core,
) -> editor_aqua::sidebar::view::ShownThreads {
    use editor_aqua::sidebar::{faces::Face, geometry::ThreadPane, view};
    let host = sidebar.host_data(core).expect("a computer is active");
    view::ShownThreads {
        viewport: view::ThreadViewport {
            left: 0.0,
            top: 0.0,
        },
        entries: sidebar.lists.entries(host, Face::Working),
        pane: ThreadPane::Inbox,
        reduced_motion: true,
        typed: std::rc::Rc::default(),
    }
}

struct DrawnList {
    app: aqua::UiApp,
    actions: std::rc::Rc<std::cell::RefCell<Vec<editor_aqua::sidebar::view::ViewAction>>>,
}

impl DrawnList {
    fn draw(
        sidebar: &mut editor_aqua::sidebar::controller::Sidebar,
        core: &mut editor_aqua::core::Core,
    ) -> Self {
        let actions = std::rc::Rc::default();
        let view = Self::view(sidebar, core, &actions);
        let drawn = Self {
            app: test_support::editor::ui::mounted(280.0, 700.0, view),
            actions,
        };
        drawn.deliver(sidebar, core);
        drawn
    }

    fn draw_again(
        &mut self,
        sidebar: &mut editor_aqua::sidebar::controller::Sidebar,
        core: &mut editor_aqua::core::Core,
    ) {
        let view = Self::view(sidebar, core, &self.actions);
        self.app.refresh(vec![view]).expect("refresh the list");
        self.app.layout().expect("lay out the refreshed list");
        self.deliver(sidebar, core);
    }

    fn view(
        sidebar: &editor_aqua::sidebar::controller::Sidebar,
        core: &editor_aqua::core::Core,
        actions: &std::rc::Rc<std::cell::RefCell<Vec<editor_aqua::sidebar::view::ViewAction>>>,
    ) -> aqua_ui::element::Element {
        let sink = std::rc::Rc::clone(actions);
        editor_aqua::sidebar::view::thread_entries_view(
            sidebar,
            core,
            &editor_aqua::ui::theme::ArtisanTheme::resolved(),
            shown_threads(sidebar, core),
            std::rc::Rc::new(move |action| sink.borrow_mut().push(action)),
        )
        .expect("the active computer has a list")
    }

    fn deliver(
        &self,
        sidebar: &mut editor_aqua::sidebar::controller::Sidebar,
        core: &mut editor_aqua::core::Core,
    ) {
        for action in self.actions.take() {
            editor_aqua::sidebar::view::dispatch(sidebar, core, action);
        }
    }
}

#[test]
fn opening_a_thread_on_another_computer_keeps_older_threads_loading() {
    use artisan_api::{ThreadCursor, ThreadsPage};
    use editor_aqua::core::Screen;
    use editor_aqua::sidebar::controller::Sidebar;
    use test_support::editor::core::stub_host;

    let directory = tempfile::tempdir().unwrap();
    let mut core = test_support::editor::core::test_core(&directory.path().join("editor"));
    let cursor = |activity_seq| {
        Some(ThreadCursor {
            activity_seq,
            id: ThreadId("cursor".into()),
        })
    };
    let work = ProjectId::new();
    let listed = [thread(&work, 100, 0), thread(&work, 101, 0)];
    let forges = [(&listed[0], None), (&listed[1], cursor(50))].map(|(thread, threads_next)| {
        forge_with(artisan_api::State {
            projects: vec![work_project(&work, 1, false)],
            threads: vec![thread.clone()],
            threads_next,
            ..test_support::editor::forge::empty_state()
        })
    });
    let configs = [
        stub_host("desk", "Desk", &forges[0]),
        stub_host("mini", "Mini", &forges[1]),
    ];
    for config in &configs {
        connect_live(&mut core, config);
    }
    core.navigate(Screen::Thread {
        host: configs[0].id.clone(),
        thread: listed[0].id.clone(),
    });
    let mut sidebar = Sidebar::new();
    sidebar.sync(&core, 0);
    assert_eq!(sidebar.lists.inbox.iter().count(), 2);
    let mut drawn = DrawnList::draw(&mut sidebar, &mut core);
    let page = forges[1].take("GET", "/threads");

    core.navigate(Screen::Thread {
        host: configs[1].id.clone(),
        thread: listed[1].id.clone(),
    });
    sidebar.drain(&mut core, 0);
    drawn.draw_again(&mut sidebar, &mut core);
    let mut settled = thread(&work, 40, 0);
    settled.settled_seq = settled.activity_seq;
    page.respond(ThreadsPage {
        threads: vec![settled],
        runs: Vec::new(),
        next: cursor(40),
        newer: false,
    });
    test_support::wait::wait_until(
        "the page after the one that arrived",
        std::time::Duration::from_secs(10),
        || {
            core.drain_with(|_, _| {});
            sidebar.drain(&mut core, 0);
            forges[1].asked("GET", "/threads")
        },
    );
}

struct OneProject {
    core: editor_aqua::core::Core,
    sidebar: editor_aqua::sidebar::controller::Sidebar,
    forge: test_support::editor::forge::StubForge,
    clock: std::sync::Arc<test_support::clock::ManualClock>,
    host: editor_aqua::core::HostId,
    project: ProjectId,
    _directory: tempfile::TempDir,
}

impl OneProject {
    fn drawn() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let clock = test_support::clock::ManualClock::starting_at(0);
        let mut core = test_support::editor::core::test_core_with_clock(
            &directory.path().join("editor"),
            clock.clock(),
        );
        let project = ProjectId::new();
        let forge = forge_with(artisan_api::State {
            projects: vec![work_project(&project, 1, false)],
            threads: vec![thread(&project, 100, 0)],
            ..test_support::editor::forge::empty_state()
        });
        let config = test_support::editor::core::stub_host("desk", "Desk", &forge);
        connect_live(&mut core, &config);
        core.navigate(editor_aqua::core::Screen::NewThread {
            host: config.id.clone(),
            project: None,
        });
        let mut sidebar = editor_aqua::sidebar::controller::Sidebar::new();
        sidebar.sync(&core, 0);
        DrawnList::draw(&mut sidebar, &mut core);
        Self {
            core,
            sidebar,
            forge,
            clock,
            host: config.id,
            project,
            _directory: directory,
        }
    }

    fn drain(&mut self) -> bool {
        self.core.drain_with(|_, _| {});
        let now = self.core.clock().timestamp();
        self.sidebar.drain(&mut self.core, now)
    }

    fn until(&mut self, what: &str, done: impl Fn(&Self) -> bool) {
        test_support::wait::wait_until(what, std::time::Duration::from_secs(10), || {
            self.drain();
            done(self)
        });
    }

    fn host(&self) -> &editor_aqua::core::HostData {
        self.core.host(&self.host).expect("the computer is listed")
    }
}

#[test]
fn a_project_that_changes_reads_its_icon_again_without_scrolling() {
    let mut drawn = OneProject::drawn();
    let icon = format!("/projects/{}/icon", drawn.project);
    drawn
        .forge
        .take("GET", &icon)
        .respond(serde_json::Value::Null);
    drawn.until("the first icon answer", |drawn| {
        drawn
            .host()
            .project_icon_standing(&drawn.project)
            .answered()
    });
    assert!(!drawn.forge.asked("GET", &icon));
    drawn.forge.publish(artisan_api::Event::Project {
        project: work_project(&drawn.project, 102, false),
    });
    drawn.until("the icon read again", |drawn| {
        drawn.forge.asked("GET", &icon)
    });
}

#[test]
fn a_project_read_that_keeps_failing_is_retried_while_nothing_else_happens() {
    for read in ["repository", "icon"] {
        let mut drawn = OneProject::drawn();
        let path = format!("/projects/{}/{read}", drawn.project);
        for retry in [5_000, 10_000, 15_000] {
            drawn.forge.take("GET", &path).fail(
                axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                "internal",
                "the database is busy",
            );
            test_support::wait::wait_until(
                "a frame that schedules the retry",
                std::time::Duration::from_secs(10),
                || drawn.drain() && drawn.sidebar.next_tick() == Some(retry),
            );
            drawn.drain();
            assert!(!drawn.forge.asked("GET", &path), "{read} waits for {retry}");
            drawn.clock.advance(std::time::Duration::from_secs(5));
            drawn.until("the read sent again", |drawn| {
                drawn.forge.asked("GET", &path)
            });
        }
    }
}

pub(super) fn forge_with(state: artisan_api::State) -> test_support::editor::forge::StubForge {
    editor_aqua::core::runtime::runtime().block_on(test_support::editor::forge::StubForge::serve(
        state,
        axum::Router::new(),
    ))
}

fn stub_forge() -> test_support::editor::forge::StubForge {
    forge_with(test_support::editor::forge::empty_state())
}

pub(super) fn connect_live(
    core: &mut editor_aqua::core::Core,
    config: &editor_aqua::core::HostConfig,
) {
    test_support::editor::core::connect(core, config);
    test_support::wait::wait_until(
        "the stub Forge to go live",
        std::time::Duration::from_secs(10),
        || {
            core.drain_with(|_, _| {});
            core.host(&config.id)
                .is_some_and(editor_aqua::core::HostData::is_live)
        },
    );
}

fn folder(path: &str) -> DirListing {
    DirListing {
        path: path.into(),
        parent: None,
        entries: vec![],
    }
}

fn drain_until(
    sidebar: &mut editor_aqua::sidebar::controller::Sidebar,
    core: &mut editor_aqua::core::Core,
    what: &str,
    done: impl Fn(&editor_aqua::sidebar::controller::Sidebar) -> bool,
) {
    test_support::wait::wait_until(what, std::time::Duration::from_secs(10), || {
        sidebar.drain(core, 0);
        done(sidebar)
    });
}

fn add_this_folder(
    sidebar: &editor_aqua::sidebar::controller::Sidebar,
    core: &editor_aqua::core::Core,
) -> editor_aqua::sidebar::view::ViewAction {
    picker_action(sidebar, core, "sidebar-folder-add")
}

fn picker_action(
    sidebar: &editor_aqua::sidebar::controller::Sidebar,
    core: &editor_aqua::core::Core,
    key: &str,
) -> editor_aqua::sidebar::view::ViewAction {
    use aqua_ui::element::Container;
    use editor_aqua::sidebar::overlay::SidebarOverlays;
    use editor_aqua::sidebar::view::ViewAction;
    use editor_aqua::ui::theme::ArtisanTheme;
    use std::{cell::RefCell, rc::Rc};

    let emitted = Rc::new(RefCell::new(Vec::new()));
    let sink = Rc::clone(&emitted);
    let emit: Rc<dyn Fn(ViewAction)> = Rc::new(move |action| sink.borrow_mut().push(action));
    let fonts = aqua_text::SharedFonts::new();
    editor_aqua::ui::fonts::register_bundled_fonts(&fonts);
    let mut app = aqua::UiApp::new(fonts, aqua_text::SharedRuns::new());
    app.set_viewport(390.0, 844.0, 1.0);
    app.mount(|_| {
        Container::new()
            .width(390.0)
            .height(844.0)
            .build()
            .with_key("sidebar-owner")
    })
    .expect("mount the picker's owner");
    app.build_frame().expect("lay out the picker's owner");
    let owner = test_support::editor::ui::node_with_key(&app, "sidebar-owner");
    let mut overlays = SidebarOverlays::default();
    overlays
        .sync(
            &mut app,
            owner,
            sidebar,
            core,
            &ArtisanTheme::resolved(),
            0.0,
            &emit,
        )
        .expect("open the folder picker");
    app.build_frame().expect("lay out the folder picker");
    test_support::editor::ui::click(&mut app, key);
    emitted
        .borrow_mut()
        .pop()
        .unwrap_or_else(|| panic!("expected a picker action from {key}"))
}
