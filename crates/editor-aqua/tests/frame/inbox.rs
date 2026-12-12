use editor_aqua::frame::inbox::history_height;
use editor_aqua::ui::theme::ArtisanTheme;
use test_support::editor::core::StubbedHost;
use test_support::editor::forge::{TlsServer, empty_state};

#[test]
fn flipping_the_sidebar_commits_or_returns_to_the_current_face() {
    use editor_aqua::sidebar::faces::{Face, Turn};
    use std::time::Duration;

    let now = web_time::Instant::now();
    let rest = now + Duration::from_millis(400);
    let working = Turn::default();
    let partial = working.drag(-0.19).settle(0.0, now);
    assert_eq!(partial.advance(rest, false).face(rest), Face::Working);
    assert_eq!(
        partial.advance(rest, false).placeholder(rest, Some(107)),
        "Search"
    );
    let settled = working.drag(0.6).settle(1.0, now).advance(rest, false);
    assert_eq!(settled.face(rest), Face::Settled);
    assert_eq!(settled.placeholder(rest, None), "Search settled threads");
    assert_eq!(
        settled.placeholder(rest, Some(107)),
        "Search 107 settled threads"
    );
    let midway = working.drag(0.5);
    assert_eq!(midway.placeholder(rest, Some(107)), "Search 107 s threads");
    let returned = settled.settle(-1.0, rest).advance(rest, true);
    assert_eq!(returned.face(rest), Face::Working);
}

#[test]
fn sidebar_swipes_can_turn_into_thread_drags_until_release() {
    use GestureStep::{Hold, Pass, PickUp, Settle, Track};
    use aqua_core::{InputEvent, Point, PointerButton, PointerEvent, PointerKind, Rect};
    use editor_aqua::sidebar::faces::{Gesture, GestureStep};

    let bounds = Rect::from_edges(0.0, 0.0, 280.0, 600.0);
    let now = web_time::Instant::now();
    let pointer = |dx: f32, dy: f32| PointerEvent {
        contact: 1,
        kind: PointerKind::Mouse,
        position: Point::new(100.0 + dx, 100.0 + dy),
        buttons: 1,
    };
    let grab = |path: &[(f32, f32)], draggable| {
        let mut gesture = Gesture::Idle;
        let mut offer = |event| gesture.offer(&event, bounds, now, true, draggable);
        offer(InputEvent::PointerDown(
            pointer(0.0, 0.0),
            PointerButton::Primary,
        ));
        let mut steps: Vec<_> = path
            .iter()
            .map(|&(dx, dy)| offer(InputEvent::PointerMove(pointer(dx, dy))))
            .collect();
        let &(x, y) = path.last().unwrap();
        steps.push(offer(InputEvent::PointerUp(
            pointer(x, y),
            PointerButton::Primary,
        )));
        steps
    };
    assert_eq!(grab(&[(2.0, 3.0)], true), [Hold, Pass]);
    assert!(matches!(
        grab(&[(9.0, 1.0), (35.0, 30.0), (85.0, 30.0)], true).as_slice(),
        [Track(_), PickUp, Pass, Pass]
    ));
    assert!(matches!(
        grab(&[(20.0, 1.0), (181.0, 1.0)], true).as_slice(),
        [Track(_), PickUp, Pass]
    ));
    assert_eq!(
        grab(&[(3.0, 12.0), (90.0, 18.0)], true),
        [PickUp, Pass, Pass]
    );
    assert!(matches!(
        grab(&[(9.0, 5.0), (52.0, 22.0)], true).as_slice(),
        [Track(_), Track(_), Settle(1.0)]
    ));
    assert!(matches!(
        grab(&[(-8.0, 4.0), (-55.0, 19.0)], true).as_slice(),
        [Track(_), Track(_), Settle(-1.0)]
    ));
    assert!(matches!(
        grab(&[(190.0, 1.0)], false).as_slice(),
        [Track(_), Settle(1.0)]
    ));
    assert!(matches!(
        grab(&[(24.0, 4.0)], true).as_slice(),
        [Track(_), Settle(0.0)]
    ));
}

#[test]
fn cancelling_a_turn_returns_to_the_current_list_and_releases_the_thread() {
    use aqua_core::{InputEvent, Point, PointerButton, PointerEvent, PointerKind, Rect};
    use editor_aqua::sidebar::faces::{Gesture, GestureStep};

    let mut gesture = Gesture::Idle;
    let bounds = Rect::from_edges(0.0, 0.0, 280.0, 600.0);
    let now = web_time::Instant::now();
    let mut offer = |input| gesture.offer(&input, bounds, now, true, true);
    let pointer = |x| PointerEvent {
        contact: 1,
        kind: PointerKind::Mouse,
        position: Point::new(x, 100.0),
        buttons: 1,
    };
    for cancel in [
        InputEvent::Focused(false),
        InputEvent::PointerCancel { contact: 1 },
    ] {
        offer(InputEvent::PointerDown(
            pointer(100.0),
            PointerButton::Primary,
        ));
        offer(InputEvent::PointerMove(pointer(165.0)));
        assert_eq!(
            offer(InputEvent::PointerCancel { contact: 2 }),
            GestureStep::Pass
        );
        assert_eq!(offer(cancel), GestureStep::Settle(0.0));
        assert_eq!(
            offer(InputEvent::PointerMove(pointer(320.0))),
            GestureStep::Pass
        );
    }
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one fixture of projects and threads read back through both faces"
)]
fn cube_keeps_recent_and_settled_threads_grouped_and_older_threads_searchable() {
    use artisan_api::{EngineConfig, EngineId, Project, ProjectId, Thread, ThreadId};
    use editor_aqua::sidebar::{
        faces::Face,
        geometry::{Entry, ThreadLayout, entry_keys, face_entries},
        list::lists,
    };

    let mut forge = live_forge();
    let host = forge.host_mut();
    for name in ["recent", "quiet"] {
        let id = ProjectId(name.into());
        host.projects.insert(
            id.clone(),
            Project {
                id,
                path: format!("/work/{name}"),
                name: name.into(),
                seq: 0,
                created_at: 0,
                removed: false,
            },
        );
    }
    for (title, project, activity_seq, settled_seq, activity_at, archived) in [
        ("New work", "recent", 50, 0, 999_999_000, false),
        ("Old unfinished work", "recent", 12, 11, 700_000_000, false),
        (
            "Older quiet project work",
            "quiet",
            28,
            0,
            800_000_000,
            false,
        ),
        (
            "Another working project",
            "quiet",
            40,
            0,
            999_999_000,
            false,
        ),
        (
            "Settled on the recent project",
            "recent",
            10,
            10,
            650_000_000,
            false,
        ),
        (
            "Settled on the quiet project",
            "quiet",
            30,
            30,
            999_999_000,
            false,
        ),
        ("Archived outright", "quiet", 60, 60, 999_999_000, true),
    ] {
        let id = ThreadId(title.into());
        host.threads.insert(
            id.clone(),
            Thread {
                id,
                project_id: ProjectId(project.into()),
                title: Some(title.into()),
                config: EngineConfig::new(EngineId::Claude),
                activity_seq,
                activity_at,
                read_seq: activity_seq,
                marked_unread: false,
                settled_seq,
                seq: activity_seq,
                created_at: 0,
                updated_at: activity_at,
                archived,
                parent_thread_id: None,
                spawned_by: None,
                parked_until: None,
                background_work: false,
            },
        );
    }
    let lists = lists(host, None, 1_000_000_000);
    let shown = |face| {
        let entries = face_entries(&lists.for_face(host, face));
        let keys = entry_keys(&entries);
        assert_eq!(
            keys.len(),
            keys.iter().collect::<std::collections::HashSet<_>>().len()
        );
        entries
            .into_iter()
            .filter_map(|entry| match entry {
                Entry::Project { label, .. } => Some(label),
                Entry::Thread(row, ThreadLayout::Grouped) => Some(row.title),
                Entry::Gap(_) | Entry::Spacer => None,
                entry
                @ (Entry::Thread(..) | Entry::Hit(_) | Entry::History | Entry::Heading(_)) => {
                    panic!("unexpected ungrouped sidebar entry {entry:?}")
                }
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        shown(Face::Working),
        ["recent", "New work", "quiet", "Another working project"]
    );
    assert_eq!(
        shown(Face::Settled),
        [
            "recent",
            "Settled on the recent project",
            "quiet",
            "Settled on the quiet project"
        ]
    );
    let results = lists.searched("unfinished");
    let results = face_entries(&results.for_face(host, Face::Working));
    assert!(
        results.iter().any(
            |entry| matches!(entry, Entry::Thread(row, _) if row.title == "Old unfinished work")
        )
    );
}

#[test]
fn open_history_fills_the_space_the_inbox_leaves_without_overflowing() {
    let open = history_height(&ArtisanTheme::resolved(), 800.0, 250.0, 900.0, 1.0);
    assert!(open > 0.0, "history gets the free space");
    assert!(open + 250.0 <= 800.0, "inbox and history fit the viewport");
    test_support::assert_near!(
        history_height(&ArtisanTheme::resolved(), 800.0, 250.0, 200.0, 1.0),
        200.0,
        "a short history is only as tall as its rows"
    );
}

#[test]
fn a_crowded_inbox_still_leaves_history_visible_room() {
    let crowded = history_height(&ArtisanTheme::resolved(), 800.0, 1000.0, 900.0, 1.0);
    assert!(crowded > 0.0 && crowded < 800.0, "got {crowded}");
    test_support::assert_near!(
        history_height(&ArtisanTheme::resolved(), 30.0, 1000.0, 900.0, 1.0),
        0.0,
        "no room, no history"
    );
}

#[test]
fn the_open_fraction_scales_the_height_and_clamps() {
    let open = history_height(&ArtisanTheme::resolved(), 800.0, 250.0, 900.0, 1.0);
    test_support::assert_near!(
        history_height(&ArtisanTheme::resolved(), 800.0, 250.0, 900.0, 0.5),
        open / 2.0
    );
    test_support::assert_near!(
        history_height(&ArtisanTheme::resolved(), 800.0, 250.0, 900.0, 0.0),
        0.0
    );
    test_support::assert_near!(
        history_height(&ArtisanTheme::resolved(), 800.0, 250.0, 900.0, 2.0),
        open
    );
    test_support::assert_near!(
        history_height(&ArtisanTheme::resolved(), 800.0, 250.0, 900.0, -1.0),
        0.0
    );
}

fn live_forge() -> StubbedHost {
    let mut forge = StubbedHost::start(empty_state(), axum::Router::new());
    let host = forge.host.clone();
    forge.core.navigate(editor_aqua::core::Screen::NewThread {
        host,
        project: None,
    });
    forge
}

struct ForgeBeforeState {
    _server: TlsServer,
    release: tokio::sync::watch::Sender<bool>,
    core: editor_aqua::core::Core,
    host: editor_aqua::core::HostId,
    _directory: tempfile::TempDir,
}

fn forge_before_its_state() -> ForgeBeforeState {
    use axum::routing::get;
    use editor_aqua::core::{HostConfig, HostId, HostKind, Screen};
    let (release, released) = tokio::sync::watch::channel(false);
    let router = axum::Router::new()
        .route(
            "/state",
            get(move || {
                let mut released = released.clone();
                async move {
                    drop(released.wait_for(|released| *released).await);
                    axum::Json(empty_state())
                }
            }),
        )
        .route(
            "/events",
            get(|| async {
                test_support::http::event_stream([], test_support::http::StreamEnd::Hang)
            }),
        );
    let server = editor_aqua::core::runtime::runtime().block_on(TlsServer::serve(router));
    let directory = tempfile::tempdir().expect("temporary directory");
    let mut core = test_support::editor::core::test_core(&directory.path().join("editor"));
    let config = HostConfig {
        id: HostId("inbox-forge".into()),
        name: "Inbox".into(),
        address: server.address().to_owned(),
        fingerprint: server.fingerprint().to_owned(),
        kind: HostKind::Remote,
    };
    test_support::editor::core::connect(&mut core, &config);
    core.navigate(Screen::NewThread {
        host: config.id.clone(),
        project: None,
    });
    ForgeBeforeState {
        _server: server,
        release,
        core,
        host: config.id,
        _directory: directory,
    }
}

impl ForgeBeforeState {
    fn answer_with_an_empty_forge(&mut self) {
        self.release.send_replace(true);
        let host = self.host.clone();
        test_support::wait::wait_until(
            "the empty Forge goes live",
            std::time::Duration::from_secs(10),
            || {
                self.core.drain_with(|_, _| {});
                let data = self.core.host(&host).expect("host");
                data.is_live() && data.thread_page(false).is_loaded()
            },
        );
    }
}

type Actions = std::rc::Rc<std::cell::RefCell<Vec<editor_aqua::sidebar::view::ViewAction>>>;

fn rendered(
    sidebar: &editor_aqua::sidebar::controller::Sidebar,
    core: &editor_aqua::core::Core,
) -> (aqua::UiApp, Vec<String>, Actions) {
    use std::rc::Rc;
    let actions: Actions = Rc::default();
    let sink = Rc::clone(&actions);
    let emit: Rc<dyn Fn(editor_aqua::sidebar::view::ViewAction)> =
        Rc::new(move |action| sink.borrow_mut().push(action));
    let states = editor_aqua::frame::inbox::states(sidebar, core, &ArtisanTheme::resolved(), &emit);
    let app = test_support::editor::ui::mounted(
        280.0,
        600.0,
        aqua_ui::element::Container::column()
            .width(280.0)
            .children(states)
            .build(),
    );
    let texts = test_support::editor::ui::painted_texts(&app);
    (app, texts, actions)
}

#[test]
fn a_failed_message_search_says_so_and_retries() {
    use axum::http::StatusCode;
    use editor_aqua::sidebar::{
        controller::{Sidebar, TextSearchStatus},
        view::{ViewAction, dispatch},
    };
    let mut forge = live_forge();
    let mut sidebar = Sidebar::new(false);
    sidebar.sync(&forge.core, 0);
    sidebar.search.borrow_mut().set_text("needle");
    sidebar.search_text(&forge.core);
    assert_eq!(sidebar.text_search_status(), TextSearchStatus::Searching);
    forge.take("GET", "/search/text").fail(
        StatusCode::INTERNAL_SERVER_ERROR,
        "internal",
        "hits point at known items",
    );
    test_support::wait::wait_until(
        "the failed search reaches the sidebar",
        std::time::Duration::from_secs(10),
        || {
            sidebar.drain(&mut forge.core, 0);
            sidebar.text_search_status() != TextSearchStatus::Searching
        },
    );
    let (mut app, texts, actions) = rendered(&sidebar, &forge.core);
    assert!(
        texts
            .iter()
            .any(|text| text == "Couldn't search messages. Forge ran into a problem."),
        "the failure is not shown as an empty result: {texts:?}"
    );
    assert!(
        !texts
            .iter()
            .any(|text| text.starts_with("No threads match"))
    );
    test_support::editor::ui::click(&mut app, "sidebar-search-retry");
    let retry = actions.borrow_mut().pop().expect("Retry emits an action");
    assert!(matches!(retry, ViewAction::Search));
    dispatch(&mut sidebar, &mut forge.core, retry);
    assert_eq!(sidebar.text_search_status(), TextSearchStatus::Searching);
}

#[test]
fn an_empty_inbox_moves_from_loading_to_a_new_thread_prompt() {
    use editor_aqua::sidebar::{
        controller::Sidebar,
        view::{ViewAction, dispatch},
    };
    let mut forge = forge_before_its_state();
    let mut sidebar = Sidebar::new(false);
    sidebar.sync(&forge.core, 0);
    let (_app, texts, _) = rendered(&sidebar, &forge.core);
    assert!(
        texts.is_empty(),
        "nothing claims the inbox is empty before Forge's state arrives: {texts:?}"
    );

    forge.answer_with_an_empty_forge();
    sidebar.sync(&forge.core, 0);
    let (mut app, texts, actions) = rendered(&sidebar, &forge.core);
    assert_eq!(texts, ["No threads yet.", "New thread"]);
    test_support::editor::ui::click(&mut app, "sidebar-empty-new-thread");
    assert!(matches!(
        actions.borrow().as_slice(),
        [ViewAction::NewThread(None)]
    ));

    sidebar.search.borrow_mut().set_text("zz");
    sidebar.sync(&forge.core, 0);
    let (_app, texts, _) = rendered(&sidebar, &forge.core);
    assert!(texts.is_empty(), "search feedback belongs above the list");
    assert!(editor_aqua::frame::inbox::no_search_results(
        &sidebar,
        &forge.core,
        true
    ));
    dispatch(&mut sidebar, &mut forge.core, ViewAction::ClearSearch);
    assert_eq!(sidebar.search.borrow().text(), "");
    let (_app, texts, _) = rendered(&sidebar, &forge.core);
    assert_eq!(texts, ["No threads yet.", "New thread"]);
}

#[test]
fn a_failed_project_icon_offers_try_again_which_downloads_it_again() {
    use artisan_api::{BlobHash, BlobRef, Project, ProjectId};
    use axum::http::StatusCode;
    use editor_aqua::core::BlobImage;
    use editor_aqua::sidebar::{
        controller::Sidebar,
        view::{ViewAction, dispatch},
    };
    let project = ProjectId("project".into());
    let icon = BlobHash("icon".into());
    let mut state = empty_state();
    state.projects.push(Project {
        id: project.clone(),
        path: "/work/project".into(),
        name: "project".into(),
        seq: 1,
        created_at: 0,
        removed: false,
    });
    let mut forge = StubbedHost::start(state, axum::Router::new());
    forge
        .core
        .set_image_assets(aqua::images::ImageAssets::default());
    let mut sidebar = Sidebar::new(false);
    sidebar.sync(&forge.core, 0);
    forge.host_mut().load_project_icon(&project);
    forge
        .take("GET", "/projects/project/icon")
        .respond(Some(BlobRef {
            hash: icon.clone(),
            bytes: 64,
        }));
    forge.take("GET", "/blobs/icon").fail(
        StatusCode::INTERNAL_SERVER_ERROR,
        "internal",
        "connection reset",
    );
    forge.settle("the icon image fails", |core, host| {
        core.host(host)
            .and_then(|data| data.image(&icon, artisan_api::Edge::SMALLEST))
            .is_some_and(|image| matches!(image, BlobImage::Failed(_)))
    });

    let (mut app, texts, actions) = rendered(&sidebar, &forge.core);
    assert!(
        texts
            .iter()
            .any(|text| text == "Some project icons didn't load."),
        "the failed icon is explained: {texts:?}"
    );
    test_support::editor::ui::click(&mut app, "sidebar-metadata-retry");
    let retry = actions
        .borrow_mut()
        .pop()
        .expect("Try again emits an action");
    assert!(matches!(retry, ViewAction::RetryProjectIcons));
    dispatch(&mut sidebar, &mut forge.core, retry);

    let (_app, texts, _) = rendered(&sidebar, &forge.core);
    assert!(
        !texts
            .iter()
            .any(|text| text == "Some project icons didn't load."),
        "the notice leaves once the icon is downloading again: {texts:?}"
    );
    forge
        .take("GET", "/blobs/icon")
        .respond_bytes("image/png", test_support::editor::forge::png(10));
    forge.settle("the icon shows", |core, host| {
        core.host(host)
            .is_some_and(|data| data.project_icon(&project).is_some())
    });
}

#[test]
fn a_sidebar_error_stays_until_dismissed() {
    use editor_aqua::sidebar::{
        controller::Sidebar,
        view::{ViewAction, dispatch},
    };
    let mut forge = live_forge();
    let mut sidebar = Sidebar::new(false);
    sidebar.sync(&forge.core, 0);
    sidebar.error = Some(editor_aqua::core::Problem::new(
        "Couldn't rename the thread.",
    ));

    let (mut app, texts, actions) = rendered(&sidebar, &forge.core);
    assert!(
        texts
            .iter()
            .any(|text| text == "Couldn't rename the thread."),
        "{texts:?}"
    );
    sidebar.sync(&forge.core, 0);
    assert!(
        rendered(&sidebar, &forge.core)
            .1
            .iter()
            .any(|text| text == "Couldn't rename the thread."),
        "the error doesn't vanish on its own"
    );
    test_support::editor::ui::click(&mut app, "sidebar-error-dismiss");
    let dismiss = actions.borrow_mut().pop().expect("Dismiss emits an action");
    assert!(matches!(dismiss, ViewAction::DismissError));
    dispatch(&mut sidebar, &mut forge.core, dismiss);
    let (_app, texts, _) = rendered(&sidebar, &forge.core);
    assert!(
        !texts
            .iter()
            .any(|text| text == "Couldn't rename the thread."),
        "{texts:?}"
    );
}

#[test]
fn message_search_says_older_messages_may_be_missing_while_forge_indexes() {
    use artisan_api::{SearchCoverage, TextSearchPage};
    use editor_aqua::sidebar::controller::Sidebar;
    const INDEXING: &str = "Forge is still indexing older messages, so some may be missing.";
    let mut forge = live_forge();
    let mut sidebar = Sidebar::new(false);
    sidebar.sync(&forge.core, 0);
    sidebar.search.borrow_mut().set_text("kestrel");
    let mut search = |coverage| {
        sidebar.search_text(&forge.core);
        forge.take("GET", "/search/text").respond(TextSearchPage {
            hits: Vec::new(),
            coverage,
        });
        test_support::wait::wait_until(
            "the search answer reaches the sidebar",
            std::time::Duration::from_secs(10),
            || {
                sidebar.drain(&mut forge.core, 0);
                sidebar.text_search_status()
                    != editor_aqua::sidebar::controller::TextSearchStatus::Searching
            },
        );
        (
            rendered(&sidebar, &forge.core).1,
            editor_aqua::frame::inbox::no_search_results(&sidebar, &forge.core, true),
        )
    };

    let (texts, no_results) = search(SearchCoverage::Indexing);
    assert!(texts.iter().any(|text| text == INDEXING), "{texts:?}");
    assert!(no_results);

    let (texts, no_results) = search(SearchCoverage::Complete);
    assert!(!texts.iter().any(|text| text == INDEXING), "{texts:?}");
    assert!(no_results);
}

#[test]
fn sidebar_turn_panels_mount_at_every_turn_boundary() {
    use aqua::style::Style;
    use aqua_ui::element::Container;
    use editor_aqua::frame::sidebar::OPEN_WIDTH;
    use editor_aqua::sidebar::faces::{Face, Turn};
    use std::time::Duration;

    let now = web_time::Instant::now();
    let later = now + Duration::from_secs(1);
    let rest = Turn::Rest(Face::Working);
    let settle = rest.settle(1.0, now);
    let cases = [
        (rest, now, 1),
        (rest.drag(0.0), now, 1),
        (rest.drag(1.0), now, 1),
        (rest.drag(-1.0), now, 1),
        (settle, now, 1),
        (settle, later, 1),
        (rest.drag(0.5), now, 2),
        (rest.drag(-0.5), now, 2),
    ];

    for (turn, at, expected_visible) in cases {
        let panels: Vec<_> = turn.panels(at, OPEN_WIDTH).into_iter().flatten().collect();
        assert_eq!(panels.len(), expected_visible, "turn={turn:?}");
        let children = panels.into_iter().map(|(_, transform, opacity)| {
            Container::column()
                .styles([Style::new().transform(transform).opacity(opacity)])
                .build()
        });
        let _app = test_support::editor::ui::mounted(
            OPEN_WIDTH,
            600.0,
            Container::column().children(children).build(),
        );
    }
}
