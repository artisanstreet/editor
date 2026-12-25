use super::keyed;
use aqua_core::{
    InputEvent, Key, KeyEvent, Modifiers, Point, PointerButton, PointerEvent, PointerKind,
    ScrollDelta,
};
use artisan_api::desktop::{
    ClipboardError, Failure, Frame, Input, Keyboard, Quality, Reply, Request, Support, Tile,
};
use editor_aqua::core::{EditorFiles, HostData, Screen, SettingsPage, runtime::runtime};
use editor_aqua::shell::{
    application::{NotificationStart, ShellApplication},
    root::RootViews,
};
use test_support::editor::{
    core::{connect, stub_host},
    forge::{StubForge, empty_state, png_data_url},
    shell::{Motion, ThreadShell, headless, window_id},
};
use test_support::wait::{LIVENESS, wait_until};

fn start(
    mut opened: ThreadShell,
    width: f32,
    height: f32,
) -> (aqua::Aqua, ShellApplication<RootViews>, tempfile::TempDir) {
    let mut window = opened.window("Computers");
    window.inner_size.width = f64::from(width);
    window.inner_size.height = f64::from(height);
    opened.resources.ui.set_viewport(width, height, 1.0);
    let mut aqua = headless(window);
    let mut app = ShellApplication::new(
        EditorFiles {
            dir: opened.directory.path().to_owned(),
        },
        opened.resources,
        RootViews::default(),
    );
    app.shell = opened.shell;
    app.initial = None;
    app.notifications_start = NotificationStart::Disabled;
    aqua.dispatch_start(&mut app, window_id());
    (aqua, app, opened.directory)
}

fn click(aqua: &mut aqua::Aqua, app: &mut ShellApplication<RootViews>, key: &str) {
    app.ui.ui_mut().layout().unwrap();
    let bounds = keyed(app.ui.ui(), key).unwrap_or_else(|| panic!("cannot reach {key}"));
    press(aqua, app, bounds);
}

fn press(aqua: &mut aqua::Aqua, app: &mut ShellApplication<RootViews>, bounds: aqua_core::Rect) {
    let pointer = PointerEvent {
        detail: aqua_core::PointerDetail::NOT_REPORTED,
        contact: 1,
        kind: PointerKind::Mouse,
        position: Point::new(bounds.x + bounds.w / 2.0, bounds.y + bounds.h / 2.0),
        buttons: 1,
    };
    aqua.dispatch_input(
        app,
        window_id(),
        &InputEvent::PointerDown(pointer, PointerButton::Primary),
    );
    aqua.dispatch_input(
        app,
        window_id(),
        &InputEvent::PointerUp(
            PointerEvent {
                detail: aqua_core::PointerDetail::NOT_REPORTED,
                buttons: 0,
                ..pointer
            },
            PointerButton::Primary,
        ),
    );
}

fn older_forge() -> axum::Router {
    axum::Router::new().route(
        artisan_api::desktop::shared::SESSION_PATH,
        axum::routing::post(|| std::future::ready(axum::http::StatusCode::NOT_FOUND)),
    )
}

fn next(forge: &StubForge, response: Reply) -> Request {
    let held = forge.take("POST", "/desktop");
    let request = held.json();
    held.respond(response);
    request
}

fn frame() -> Reply {
    Reply::Frame(Frame {
        clipboard: None,
        copies: Vec::new(),
        width: 1,
        height: 1,
        tiles: vec![Tile {
            x: 0,
            y: 0,
            pixels: png_data_url(120).split_once(',').unwrap().1.to_owned(),
        }],
    })
}

#[test]
fn only_connect_opens_the_selected_desktop_and_its_toolbar_stays_local() {
    let mut mac = empty_state();
    mac.desktop = Support::MacSetupRequired;
    let remote = runtime().block_on(StubForge::serve(mac, older_forge()));
    let mini = stub_host("mini", "Mac mini", &remote);
    let mut pc = empty_state();
    pc.desktop = Support::Unsupported;
    let studio = runtime().block_on(StubForge::serve(pc, older_forge()));
    let mut opened = ThreadShell::open_stubbed(&studio, "studio", "thread", Motion::Reduced);
    let original = opened.host.id.clone();
    connect(&mut opened.shell.core, &mini);
    wait_until("the second computer to connect", LIVENESS, || {
        opened.shell.core.drain_with(|_, _| {});
        opened
            .shell
            .core
            .host(&mini.id)
            .is_some_and(HostData::is_live)
    });
    let (mut aqua, mut app, _directory) = start(opened, 1000.0, 700.0);
    click(&mut aqua, &mut app, "artisan-sidebar-computers");
    assert_eq!(app.shell.core.screen(), &Screen::Computers);
    click(&mut aqua, &mut app, "computer-desktop-studio");
    assert_eq!(app.shell.core.screen(), &Screen::Computers);
    click(&mut aqua, &mut app, "computer-desktop-mini");
    assert_eq!(
        app.shell.core.screen(),
        &Screen::RemoteDesktop {
            host: mini.id.clone()
        }
    );
    assert_eq!(app.shell.core.active_host().unwrap().id, original);
    app.ui.ui_mut().layout().unwrap();
    assert!(keyed(app.ui.ui(), "desktop-copy-install").is_some());
    assert!(!remote.asked("POST", "/desktop"));
    click(&mut aqua, &mut app, "desktop-connect");
    assert!(matches!(
        next(&remote, Reply::Opened("session".into())),
        Request::Open
    ));
    assert!(matches!(
        next(&remote, frame()),
        Request::Update { sequence: 0, poll, .. } if poll.capture && poll.events.is_empty()
    ));
    wait_until("the first frame to wake the editor", LIVENESS, || {
        aqua.pump_inbox(&mut app);
        app.ui.ui_mut().layout().unwrap();
        keyed(app.ui.ui(), "desktop-menu-more").is_some()
    });
    let pending = remote.take("POST", "/desktop");
    click(&mut aqua, &mut app, "desktop-menu-more");
    aqua.dispatch_input(
        &mut app,
        window_id(),
        &InputEvent::KeyDown(KeyEvent {
            key: Key::Named(aqua_core::NamedKey::Escape),
            modifiers: Modifiers::NONE,
            repeat: false,
        }),
    );
    pending.respond(frame());
    let update = remote.take("POST", "/desktop");
    assert!(matches!(
        update.json::<Request>(),
        Request::Update { poll, .. } if matches!(poll.events.as_slice(), [Input::Reset])
    ));
    click(&mut aqua, &mut app, "desktop-disconnect");
    assert_eq!(app.shell.core.screen(), &Screen::Computers);
    update.respond(frame());
    assert!(
        matches!(next(&remote, Reply::Closed), Request::Close { session } if session == "session")
    );
    click(&mut aqua, &mut app, "computer-desktop-mini");
    app.ui.ui_mut().layout().unwrap();
    assert!(keyed(app.ui.ui(), "desktop-copy-install").is_none());
    click(&mut aqua, &mut app, "desktop-back");
    click(&mut aqua, &mut app, "computer-thread-mini");
    assert_eq!(
        app.shell.core.screen(),
        &Screen::NewThread {
            host: mini.id,
            project: None
        }
    );
    assert!(!studio.asked("POST", "/desktop"));
}

#[test]
fn a_forge_without_setup_information_can_recover_from_missing_screen_and_permissions() {
    let forge = runtime().block_on(StubForge::serve(empty_state(), older_forge()));
    let opened = ThreadShell::open_stubbed(&forge, "studio", "thread", Motion::Reduced);
    let host = opened.host.id.clone();
    let (mut aqua, mut app, _directory) = start(opened, 1000.0, 700.0);
    click(&mut aqua, &mut app, "artisan-sidebar-computers");
    click(&mut aqua, &mut app, "computer-desktop-studio");
    for (failure, support) in [
        (Failure::Disabled, Support::MacSetupRequired),
        (Failure::Permissions, Support::Mac),
    ] {
        click(&mut aqua, &mut app, "desktop-connect");
        assert!(matches!(
            next(&forge, Reply::Failed(failure)),
            Request::Open
        ));
        wait_until("the Mac to report its new setup status", LIVENESS, || {
            aqua.pump_inbox(&mut app);
            app.shell.core.host(&host).unwrap().desktop == support
        });
        app.ui.ui_mut().layout().unwrap();
        assert_eq!(
            keyed(app.ui.ui(), "desktop-copy-install").is_some(),
            support == Support::MacSetupRequired
        );
    }
    click(&mut aqua, &mut app, "desktop-back");
    assert_eq!(app.shell.core.screen(), &Screen::Computers);
}

#[test]
fn scrolling_the_rail_grid_opens_a_computer_below_the_fold() {
    let forge = runtime().block_on(StubForge::serve(empty_state(), older_forge()));
    let mut opened = ThreadShell::open_stubbed(&forge, "first", "thread", Motion::Reduced);
    let mini = stub_host("second", "Mac mini", &forge);
    connect(&mut opened.shell.core, &mini);
    wait_until("the second computer to connect", LIVENESS, || {
        opened.shell.core.drain_with(|_, _| {});
        opened
            .shell
            .core
            .host(&mini.id)
            .is_some_and(HostData::is_live)
    });
    let (mut aqua, mut app, _directory) = start(opened, 600.0, 480.0);
    click(&mut aqua, &mut app, "artisan-sidebar-rail-computers");
    let scroll = |app: &mut ShellApplication<RootViews>, key: &str| {
        let ui = app.ui.ui_mut();
        ui.build_frame().unwrap();
        let before = keyed(ui, key).unwrap();
        assert!(before.y > 480.0, "the target must start below the fold");
        ui.handle_input(&InputEvent::Scroll {
            source: aqua_core::ScrollSource::Wheel,
            phase: aqua_core::ScrollPhase::NotReported,
            at: Point::new(320.0, 320.0),
            delta: ScrollDelta::Pixels { x: 0.0, y: 600.0 },
        });
        ui.build_frame().unwrap();
        let after = keyed(ui, key).unwrap();
        assert!(
            after.y > 0.0 && after.y + after.h < 480.0,
            "{key} is still unreachable at {after:?}"
        );
    };
    scroll(&mut app, "computer-desktop-second");
    click(&mut aqua, &mut app, "computer-desktop-second");
    assert_eq!(
        app.shell.core.screen(),
        &Screen::RemoteDesktop { host: mini.id }
    );
    assert!(!forge.asked("POST", "/desktop"));
}

#[test]
fn cancelling_an_open_request_closes_the_late_session_without_requesting_pixels() {
    let forge = runtime().block_on(StubForge::serve(empty_state(), older_forge()));
    let opened = ThreadShell::open_stubbed(&forge, "studio", "thread", Motion::Reduced);
    let (mut aqua, mut app, _directory) = start(opened, 1000.0, 700.0);
    click(&mut aqua, &mut app, "artisan-sidebar-computers");
    click(&mut aqua, &mut app, "computer-desktop-studio");
    click(&mut aqua, &mut app, "desktop-connect");
    let request = forge.take("POST", "/desktop");
    assert!(matches!(request.json::<Request>(), Request::Open));
    click(&mut aqua, &mut app, "desktop-connect");
    request.respond(Reply::Opened("cancelled".into()));
    assert!(
        matches!(next(&forge, Reply::Closed), Request::Close { session } if session == "cancelled")
    );
    click(&mut aqua, &mut app, "desktop-back");
    assert_eq!(app.shell.core.screen(), &Screen::Computers);
}

#[test]
fn a_forge_outage_keeps_computer_management_reachable() {
    let forge = runtime().block_on(StubForge::serve(empty_state(), older_forge()));
    let mut opened = ThreadShell::open_stubbed(&forge, "studio", "thread", Motion::Reduced);
    opened.shell.core.navigate(Screen::Computers);
    forge.stop_streaming();
    wait_until("the last computer to go offline", LIVENESS, || {
        opened.shell.core.drain_with(|_, _| {});
        !opened.shell.core.machine_live("studio")
    });
    let (mut aqua, mut app, _directory) = start(opened, 1000.0, 700.0);
    click(&mut aqua, &mut app, "computers-manage");
    assert_eq!(
        app.shell.core.screen(),
        &Screen::Settings(SettingsPage::Hosts)
    );
    assert!(!forge.asked("POST", "/desktop"));
}

#[test]
fn a_computer_that_needs_the_disabled_relay_still_offers_a_way_to_connect() {
    let forge = runtime().block_on(StubForge::serve(empty_state(), older_forge()));
    let mut opened = ThreadShell::open_stubbed(&forge, "studio", "thread", Motion::Reduced);
    opened.shell.core.navigate(Screen::Computers);
    opened.shell.core.account_mut().set_relay_enabled(false);
    wait_until(
        "the disabled relay to detach the computer",
        LIVENESS,
        || {
            opened.shell.core.drain_with(|_, _| {});
            opened.shell.core.host(&opened.host.id).is_none()
        },
    );
    let (mut aqua, mut app, _directory) = start(opened, 1000.0, 700.0);
    click(&mut aqua, &mut app, "computer-relay-studio");
    assert_eq!(
        app.shell.core.screen(),
        &Screen::Settings(SettingsPage::Hosts)
    );
    assert!(!forge.asked("POST", "/desktop"));
}

#[test]
fn leaving_setup_via_the_sidebar_returns_to_the_thread_in_one_step() {
    let forge = runtime().block_on(StubForge::serve(empty_state(), older_forge()));
    let opened = ThreadShell::open_stubbed(&forge, "studio", "thread", Motion::Reduced);
    let start_screen = opened.shell.core.screen().clone();
    let (mut aqua, mut app, _directory) = start(opened, 1000.0, 700.0);
    click(&mut aqua, &mut app, "artisan-sidebar-computers");
    click(&mut aqua, &mut app, "computer-desktop-studio");
    click(&mut aqua, &mut app, "artisan-sidebar-computers");
    assert_eq!(app.shell.core.screen(), &Screen::Computers);
    let key = KeyEvent {
        key: Key::Named(aqua_core::NamedKey::Escape),
        modifiers: Modifiers::NONE,
        repeat: false,
    };
    aqua.dispatch_input(&mut app, window_id(), &InputEvent::KeyDown(key));
    assert_eq!(app.shell.core.screen(), &start_screen);
    assert!(!forge.asked("POST", "/desktop"));
}

fn choose_desktop_preferences(
    aqua: &mut aqua::Aqua,
    app: &mut ShellApplication<RootViews>,
    choose: KeyEvent,
    source: KeyEvent,
    target: KeyEvent,
) {
    use aqua_core::NamedKey;
    aqua.dispatch_input(app, window_id(), &InputEvent::KeyDown(choose));
    aqua.dispatch_input(app, window_id(), &InputEvent::KeyUp(choose));
    click(aqua, app, "computers-manage");
    click(aqua, app, "sidebar-settings-remote-desktops");

    for (field, selection) in [
        ("settings-desktop-quality", NamedKey::Down),
        ("settings-desktop-limit", NamedKey::Down),
        ("settings-desktop-size", NamedKey::End),
        ("settings-desktop-keyboard", NamedKey::End),
    ] {
        let ui = app.ui.ui_mut();
        ui.layout().unwrap();
        let trigger = ui
            .tree()
            .sole_node_with_key(aqua_ui::tree::hash_key(aqua_ui::element::Key::from(field)))
            .unwrap();
        ui.tree_mut().set_focused(Some(trigger));
        for key in [NamedKey::Home, selection, NamedKey::Enter] {
            let event = KeyEvent {
                key: Key::Named(key),
                modifiers: Modifiers::NONE,
                repeat: false,
            };
            ui.handle_input(&InputEvent::KeyDown(event));
            ui.handle_input(&InputEvent::KeyUp(event));
        }
        aqua.dispatch_wake(app, window_id());
    }
    assert!(
        app.shell
            .core
            .settings()
            .preferences()
            .remote_desktops
            .actual
    );
    click(aqua, app, "desktop-record");
    for key in [source, target] {
        aqua.dispatch_input(app, window_id(), &InputEvent::KeyDown(key));
        aqua.dispatch_input(app, window_id(), &InputEvent::KeyUp(key));
    }
    aqua.dispatch_input(
        app,
        window_id(),
        &InputEvent::KeyDown(KeyEvent {
            key: Key::Named(NamedKey::Escape),
            modifiers: Modifiers::NONE,
            repeat: false,
        }),
    );
}

fn connect_with_preferences(
    aqua: &mut aqua::Aqua,
    app: &mut ShellApplication<RootViews>,
    forge: &StubForge,
    computer: &str,
) {
    click(aqua, app, computer);
    assert!(!forge.asked("POST", "/desktop"));
    click(aqua, app, "desktop-connect");
    assert!(matches!(
        next(forge, Reply::Opened("session".into())),
        Request::Open
    ));
    let Request::Update { poll, .. } = next(forge, frame()) else {
        panic!("a session must request its first frame")
    };
    assert_eq!(poll.quality, Quality::Balanced);
    assert_eq!(poll.mbps, Some(50));
    assert_eq!(poll.keyboard, Keyboard::Native);
    wait_until("the first image", LIVENESS, || {
        aqua.pump_inbox(app);
        app.ui.ui_mut().layout().unwrap();
        keyed(app.ui.ui(), "desktop-disconnect").is_some()
    });
}

#[test]
fn all_computers_use_the_same_display_and_keyboard_preferences() {
    let forge = runtime().block_on(StubForge::serve(empty_state(), older_forge()));
    let mut opened = ThreadShell::open_stubbed(&forge, "studio", "thread", Motion::Reduced);
    let other = runtime().block_on(StubForge::serve(empty_state(), older_forge()));
    let mini = stub_host("mini", "Mac mini", &other);
    connect(&mut opened.shell.core, &mini);
    wait_until("second desktop to connect", LIVENESS, || {
        opened.shell.core.drain_with(|_, _| {});
        opened
            .shell
            .core
            .host(&mini.id)
            .is_some_and(HostData::is_live)
    });
    let (mut aqua, mut app, _directory) = start(opened, 1200.0, 800.0);
    let chord = |key, modifiers| KeyEvent {
        key: Key::Char(key),
        modifiers,
        repeat: false,
    };
    let source = chord('j', Modifiers::CONTROL);
    choose_desktop_preferences(
        &mut aqua,
        &mut app,
        chord('d', Modifiers::CONTROL.union(Modifiers::SHIFT)),
        source,
        chord('k', Modifiers::LOGO),
    );
    connect_with_preferences(&mut aqua, &mut app, &other, "computer-desktop-mini");
    let pending = other.take("POST", "/desktop");
    click(&mut aqua, &mut app, "desktop-disconnect");
    pending.respond(frame());
    assert!(matches!(next(&other, Reply::Closed), Request::Close { .. }));
    connect_with_preferences(&mut aqua, &mut app, &forge, "computer-desktop-studio");
    let pending = forge.take("POST", "/desktop");
    aqua.dispatch_input(&mut app, window_id(), &InputEvent::KeyDown(source));
    aqua.dispatch_input(&mut app, window_id(), &InputEvent::KeyUp(source));
    pending.respond(frame());
    let update = forge.take("POST", "/desktop");
    assert!(matches!(
        update.json::<Request>(),
        Request::Update { poll, .. } if matches!(
            poll.events.as_slice(), [
                Input::Key { code: 40, flags: 8, down: true },
                Input::Key { code: 40, flags: 8, down: false },
            ]
        )
    ));
    click(&mut aqua, &mut app, "desktop-disconnect");
    update.respond(frame());
    assert!(matches!(next(&forge, Reply::Closed), Request::Close { .. }));
}

#[test]
fn approval_precedes_input_and_the_first_frame_keeps_the_remote_keyboard_layout() {
    for support in [Support::Windows, Support::Wayland] {
        let mut state = empty_state();
        state.desktop = support;
        let forge = runtime().block_on(StubForge::serve(state, older_forge()));
        let opened = ThreadShell::open_stubbed(&forge, "studio", "thread", Motion::Reduced);
        let id = opened.host.id.clone();
        let (mut aqua, mut app, _directory) = start(opened, 1000.0, 700.0);
        click(&mut aqua, &mut app, "artisan-sidebar-computers");
        click(&mut aqua, &mut app, "computer-desktop-studio");
        click(&mut aqua, &mut app, "desktop-connect");
        assert!(matches!(
            next(&forge, Reply::Opened("pending".into())),
            Request::Open
        ));
        assert!(matches!(
            next(&forge, Reply::AwaitingApproval),
            Request::Update { sequence: 0, .. }
        ));
        let awaiting = forge.take("POST", "/desktop");
        aqua.pump_inbox(&mut app);
        let home = KeyEvent {
            key: Key::Named(aqua_core::NamedKey::Home),
            modifiers: Modifiers::SHIFT,
            repeat: false,
        };
        aqua.dispatch_input(&mut app, window_id(), &InputEvent::KeyDown(home));
        assert!(
            matches!(awaiting.json::<Request>(), Request::Update { sequence: 1, poll, .. } if poll.events.is_empty())
        );
        awaiting.respond(frame());
        wait_until("the approved display", LIVENESS, || {
            aqua.pump_inbox(&mut app);
            app.ui.ui_mut().layout().unwrap();
            keyed(app.ui.ui(), "desktop-disconnect").is_some()
        });
        assert_eq!(app.shell.core.host(&id).unwrap().desktop, support);
        let fresh = forge.take("POST", "/desktop");
        assert!(
            matches!(fresh.json::<Request>(), Request::Update { sequence: 2, poll, .. } if poll.events.is_empty())
        );
        aqua.dispatch_input(&mut app, window_id(), &InputEvent::KeyDown(home));
        aqua.dispatch_input(&mut app, window_id(), &InputEvent::KeyUp(home));
        fresh.respond(frame());
        let keys = forge.take("POST", "/desktop");
        assert!(matches!(
            keys.json::<Request>(),
            Request::Update { poll, .. } if matches!(
                poll.events.as_slice(), [
                    Input::Key { code: 115, flags: 1, down: true },
                    Input::Key { code: 115, flags: 1, down: false },
                ]
            )
        ));
        click(&mut aqua, &mut app, "desktop-disconnect");
        keys.respond(frame());
        assert!(matches!(next(&forge, Reply::Closed), Request::Close { .. }));
    }
}

fn menu(aqua: &mut aqua::Aqua, app: &mut ShellApplication<RootViews>, open: &str, pick: &str) {
    click(aqua, app, open);
    app.ui.ui_mut().layout().unwrap();
    let ui = app.ui.ui();
    let bounds = ui
        .tree()
        .traverse()
        .into_iter()
        .find(|node| {
            ui.tree().get(*node).is_some_and(|record| {
                record.semantics.role == aqua_core::Role::MenuItem && record.semantics.label == pick
            })
        })
        .and_then(|node| ui.tree().visual_rect(node))
        .unwrap_or_else(|| panic!("the menu has no {pick}"));
    press(aqua, app, bounds);
}

#[test]
fn a_clipboard_failure_is_explained_without_another_share_request() {
    for reason in [ClipboardError::Denied, ClipboardError::Unsupported] {
        let mut state = empty_state();
        state.desktop = Support::Wayland;
        let forge = runtime().block_on(StubForge::serve(state, older_forge()));
        let opened = ThreadShell::open_stubbed(&forge, "studio", "thread", Motion::Reduced);
        let (mut aqua, mut app, _directory) = start(opened, 1000.0, 700.0);
        click(&mut aqua, &mut app, "artisan-sidebar-computers");
        click(&mut aqua, &mut app, "computer-desktop-studio");
        click(&mut aqua, &mut app, "desktop-connect");
        assert!(matches!(
            next(&forge, Reply::Opened("approved".into())),
            Request::Open
        ));
        assert!(matches!(
            next(&forge, frame()),
            Request::Update { sequence: 0, .. }
        ));
        wait_until("the approved display", LIVENESS, || {
            aqua.pump_inbox(&mut app);
            app.ui.ui_mut().layout().unwrap();
            keyed(app.ui.ui(), "desktop-menu-more").is_some()
        });
        menu(&mut aqua, &mut app, "desktop-menu-more", "Get clipboard");
        let mut asked = false;
        while !asked {
            let held = forge.take("POST", "/desktop");
            let Request::Update { session, poll, .. } = held.json() else {
                panic!("a clipboard request keeps the approved session")
            };
            assert_eq!(session, "approved");
            asked = poll
                .events
                .iter()
                .any(|event| matches!(event, Input::ReadClipboard));
            held.respond(if asked {
                Reply::ClipboardFailed(reason)
            } else {
                frame()
            });
        }
        wait_until("the viewer to explain the failure", LIVENESS, || {
            aqua.pump_inbox(&mut app);
            app.ui.ui_mut().layout().unwrap();
            keyed(app.ui.ui(), "desktop-banner").is_some()
        });
        assert!(keyed(app.ui.ui(), "desktop-disconnect").is_some());
    }
}
