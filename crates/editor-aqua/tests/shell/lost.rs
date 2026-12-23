use artisan_api::{EngineId, Item, ItemsPage, Run, RunId, RunState, ThreadId, Timestamp, Usage};
use editor_aqua::conversation::adapter::RowSnapshots;
use editor_aqua::conversation::fold::RunSummary;
use editor_aqua::core::{ConnectionStatus, HostConfig, HostId, HostKind, Screen, SettingsPage};
use editor_aqua::core::{CoreEvent, HostEvent, ThreadChange};
use editor_aqua::shell::application::SectionViews as _;
use editor_aqua::shell::lost::{
    self, Cover, EXPLAIN_AFTER, GRACE, LEAVE, LostScreen, Phase, Reach, SETTLE,
};
use editor_aqua::shell::root::RootViews;
use editor_aqua::ui::theme::ArtisanTheme;
use std::time::{Duration, Instant};
use test_support::editor::forge::{TlsServer, empty_state};
use test_support::editor::shell::{Motion, ThreadShell};

fn forge_whose_stream_always_closes() -> TlsServer {
    use axum::routing::get;
    let router = axum::Router::new()
        .route("/state", get(|| async { axum::Json(empty_state()) }))
        .route(
            "/events",
            get(|| async {
                test_support::http::event_stream([], test_support::http::StreamEnd::Close)
            }),
        );
    editor_aqua::core::runtime::runtime().block_on(TlsServer::serve(router))
}

#[test]
fn a_dropped_connection_gets_a_grace_period_before_the_workspace_leaves() {
    let start = Instant::now();
    let at = |millis| start + Duration::from_millis(millis);
    let grace = u64::try_from(GRACE.as_millis()).unwrap();
    let blip = Phase::Connected.next(Reach::Down, true, at(0), false);
    assert_eq!(blip, Phase::Suspect { since: at(0) });
    let still = blip.next(Reach::Down, true, at(grace - 1), false);
    assert_eq!(still, blip, "a blip shorter than the grace changes nothing");
    assert_eq!(
        still.next(Reach::Live, true, at(grace - 1), false),
        Phase::Connected
    );
    let away = blip.next(Reach::Down, true, at(grace), false);
    assert_eq!(away, Phase::Away { since: at(grace) });
    assert!(away.workspace(at(grace), false).is_some());
    let leave = u64::try_from(LEAVE.as_millis()).unwrap();
    assert!(away.workspace(at(grace + leave), false).is_none());
    let back = away.next(Reach::Live, true, at(10_000), false);
    assert_eq!(
        back,
        Phase::Returning {
            since: at(10_000),
            away: at(grace)
        }
    );
    let settle = u64::try_from(SETTLE.as_millis()).unwrap();
    assert_eq!(
        back.next(Reach::Live, true, at(10_000 + settle), false),
        Phase::Connected
    );
}

#[test]
fn an_editor_that_never_connected_opens_on_the_loading_screen() {
    let now = Instant::now();
    let phase = Phase::Connected.next(Reach::Down, false, now, false);
    assert!(matches!(phase, Phase::Away { .. }));
    assert!(phase.workspace(now, false).is_none());
    assert!(phase.explained(now, false) <= f32::EPSILON);
    assert!(phase.explained(now + EXPLAIN_AFTER * 2, false) >= 1.0 - f32::EPSILON);
}

#[test]
fn the_wordmark_sheen_steps_smoothly_and_leaves_no_seams() {
    let since = Instant::now();
    let now = since + LEAVE + Duration::from_millis(1_800);
    let shimmering = Phase::Away { since };
    for scale in [1.0, 1.25, 1.5, 2.0] {
        let origin = 16.5;
        let slices = lost::slices(origin, 47.56, scale, |across| {
            shimmering.ink(across, now, false)
        });
        assert!(slices.len() > 8, "the sheen is resolved per device pixel");
        for pair in slices.windows(2) {
            assert!(
                (pair[0].right - pair[1].left).abs() < 1e-4,
                "slices meet exactly at {scale}x"
            );
            assert!(
                (pair[0].level - pair[1].level).abs() <= 0.1,
                "neighbouring slices differ by at most a faint step at {scale}x: {pair:?}"
            );
        }
        for slice in &slices {
            let left = (origin + slice.left) * scale;
            assert!(
                (left - left.round()).abs() < 1e-3,
                "slice edges sit on device pixels at {scale}x"
            );
        }
    }
}

#[test]
fn the_gear_on_the_loading_screen_opens_settings() {
    let forge = forge_whose_stream_always_closes();
    let config = HostConfig {
        id: HostId("studio".into()),
        name: "Forge".into(),
        address: forge.address().to_owned(),
        fingerprint: forge.fingerprint().to_owned(),
        kind: HostKind::Remote,
    };
    let manual = test_support::clock::ManualClock::starting_at(1_700_000_000_000);
    let mut opened = ThreadShell::open_on_at(
        config.clone(),
        "lost-thread",
        Motion::Reduced,
        manual.clock(),
    );
    test_support::wait::wait_until("the host goes offline", Duration::from_secs(10), || {
        opened.shell.core.drain_with(|_, _| {});
        matches!(
            opened.shell.core.host(&config.id).map(|host| &host.status),
            Some(ConnectionStatus::Offline { .. })
        )
    });
    let theme = ArtisanTheme::resolved();
    let mut screen = LostScreen::default();
    let clock = manual.clock();
    screen.advance(&opened.shell.core, clock.now(), true);
    manual.advance(EXPLAIN_AFTER);
    let now = clock.now();
    screen.advance(&opened.shell.core, now, true);
    let cover = screen.cover(
        &opened.shell.core,
        &Cover {
            theme: &theme,
            scale: 1.0,
            now,
            reduced: true,
        },
    );
    let mut app = test_support::editor::ui::mounted(900.0, 700.0, cover);
    let texts = test_support::editor::ui::painted_texts(&app);
    for expected in [
        "Forge is offline.",
        "We'll reconnect as soon as it's back online.",
    ] {
        assert!(
            texts.iter().any(|text| text == expected),
            "{expected:?} in {texts:?}"
        );
    }
    test_support::editor::ui::click(&mut app, lost::GEAR);
    screen.dispatch(&mut opened.shell.core);
    assert_eq!(
        opened.shell.core.screen(),
        &Screen::Settings(SettingsPage::General)
    );
}

#[test]
fn the_loading_screen_says_why_the_relay_keeps_a_computer_away() {
    use editor_aqua::core::Problem;
    use editor_aqua::core::client::ForgeFault;
    let cases = [
        (
            ForgeFault::Removed,
            [
                "Forge was removed from your account.",
                "Sign in on that computer to add it again.",
            ],
        ),
        (
            ForgeFault::OverQuota,
            [
                "Forge can't be reached.",
                "Your account has used all of this month's remote data.",
            ],
        ),
    ];
    for (fault, expected) in cases {
        let forge = forge_whose_stream_always_closes();
        let config = HostConfig {
            id: HostId("studio".into()),
            name: "Forge".into(),
            address: forge.address().to_owned(),
            fingerprint: forge.fingerprint().to_owned(),
            kind: HostKind::Remote,
        };
        let manual = test_support::clock::ManualClock::starting_at(1_700_000_000_000);
        let mut opened = ThreadShell::open_on_at(
            config.clone(),
            "lost-thread",
            Motion::Reduced,
            manual.clock(),
        );
        opened
            .shell
            .core
            .host_mut(&config.id)
            .expect("the machine is connected")
            .status = ConnectionStatus::Offline {
            attempt: 1,
            reason: Problem::new("Lost the connection to Forge."),
            fault: Some(fault),
        };
        let theme = ArtisanTheme::resolved();
        let mut screen = LostScreen::default();
        let clock = manual.clock();
        screen.advance(&opened.shell.core, clock.now(), true);
        manual.advance(EXPLAIN_AFTER);
        let now = clock.now();
        screen.advance(&opened.shell.core, now, true);
        let cover = screen.cover(
            &opened.shell.core,
            &Cover {
                theme: &theme,
                scale: 1.0,
                now,
                reduced: true,
            },
        );
        let app = test_support::editor::ui::mounted(900.0, 700.0, cover);
        let texts = test_support::editor::ui::painted_texts(&app);
        for line in expected {
            assert!(
                texts.iter().any(|text| text == line),
                "{line:?} in {texts:?} for {fault:?}"
            );
        }
    }
}

#[test]
fn a_window_with_no_reachable_machine_shows_only_the_loading_screen() {
    let forge = forge_whose_stream_always_closes();
    let config = HostConfig {
        id: HostId("unreachable".into()),
        name: "Forge".into(),
        address: forge.address().to_owned(),
        fingerprint: forge.fingerprint().to_owned(),
        kind: HostKind::Remote,
    };
    let mut opened = ThreadShell::open_on(config.clone(), "first-thread", Motion::Reduced);
    test_support::wait::wait_until("the host goes offline", Duration::from_secs(10), || {
        opened.shell.core.drain_with(|_, _| {});
        matches!(
            opened.shell.core.host(&config.id).map(|host| &host.status),
            Some(ConnectionStatus::Offline { .. })
        )
    });
    let window = opened.window("lost");
    let element = RootViews::default()
        .build(&mut opened.shell, &mut opened.resources.ui, &window)
        .expect("build the shell");
    let ui = &mut opened.resources.ui;
    ui.mount(|_| element).expect("mount the shell");
    ui.build_frame().expect("lay out the shell");
    assert!(ui.find_debug_selector(lost::SCREEN).is_some());
    assert!(ui.find_debug_selector("artisan-thread-sheet").is_none());
    let mark = ui
        .find_debug_selector(lost::WORDMARK)
        .expect("the wordmark stays on the loading screen");
    let rect = ui.tree().rect(mark).expect("wordmark has layout bounds");
    let (left, top) = (rect.x, rect.y);
    assert!(
        left < 40.0 && top < 120.0,
        "the wordmark keeps its sidebar corner, found it at {left},{top}"
    );
    let tree = ui.tree();
    let mut pending = vec![mark];
    let mut glyphs = 0;
    while let Some(node) = pending.pop() {
        let record = tree.get(node).expect("wordmark nodes stay in the tree");
        pending.extend(record.children.iter().copied());
        if matches!(record.kind, aqua_ui::tree::NodeKind::Text(_)) {
            glyphs += 1;
            let clip = tree.observe_clip(node);
            assert!(
                clip.y <= editor_aqua::shell::layout::TITLEBAR_HEIGHT,
                "the wordmark's cap tops rise to the titlebar edge and stay visible, clipped at {}",
                clip.y
            );
        }
    }
    assert!(
        glyphs > 0,
        "the loading screen draws the wordmark's letters"
    );
}

#[test]
fn a_quiet_disconnect_reveals_the_reason_without_other_frame_requests() {
    use editor_aqua::core::{EditorFiles, Problem};
    use editor_aqua::shell::application::{NotificationStart, ShellApplication};
    use test_support::clock::ManualClock;
    use test_support::editor::shell::headless;

    let clock = ManualClock::starting_at(1_700_000_000_000);
    let mut opened = ThreadShell::open_at("studio", "quiet", Motion::Reduced, clock.clock());
    opened.workspace().conversation_mut().landing = None;
    let window = opened.window("lost");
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
    let ui = app.ui.ui_mut();
    app.views.build(&mut app.shell, ui, &window).unwrap();
    app.shell.core.host_mut(&opened.host.id).unwrap().status = ConnectionStatus::Offline {
        attempt: 1,
        reason: Problem::new("Lost the connection to Forge."),
        fault: None,
    };
    let element = app.views.build(&mut app.shell, ui, &window).unwrap();
    ui.mount(|_| element).unwrap();
    ui.build_frame().unwrap();
    app.mounted = true;
    runtime.dispatch_frame_completed(&mut app, window.id, 1);
    assert!(app.ui.ui().find_debug_selector(lost::SCREEN).is_none());
    let start = runtime.clock();
    clock.advance(GRACE);
    runtime.draw_ready(&mut app, start + GRACE);
    assert!(
        app.ui.ui().find_debug_selector(lost::SCREEN).is_some(),
        "without a retry or input the disconnected workspace stayed on screen"
    );
    assert!(app.ui.ui().find_debug_selector(lost::GEAR).is_none());
    runtime.dispatch_frame_completed(&mut app, window.id, 2);
    clock.advance(EXPLAIN_AFTER);
    runtime.draw_ready(&mut app, start + GRACE + EXPLAIN_AFTER);
    assert!(
        app.ui.ui().find_debug_selector(lost::GEAR).is_some(),
        "reduced motion never revealed the recovery controls"
    );
}

#[test]
fn a_forge_that_stops_streaming_brings_the_loading_screen_only_after_the_grace() {
    let forge = editor_aqua::core::runtime::runtime().block_on(
        test_support::editor::forge::StubForge::serve(empty_state(), axum::Router::new()),
    );
    let mut opened = ThreadShell::open_stubbed(&forge, "dropping", "dropped", Motion::Reduced);
    let mut screen = LostScreen::default();
    let start = Instant::now();
    assert_eq!(
        screen.advance(&opened.shell.core, start, true),
        Phase::Connected
    );
    forge.stop_streaming();
    let host = opened.host.id.clone();
    test_support::wait::wait_until(
        "the Editor to notice the dropped stream",
        test_support::wait::LIVENESS,
        || {
            opened.shell.core.drain_with(|_, _| {});
            let phase = screen.advance(&opened.shell.core, Instant::now(), true);
            assert!(
                !matches!(phase, Phase::Away { .. } | Phase::Returning { .. }),
                "the loading screen waits out the grace, found {phase:?}"
            );
            matches!(phase, Phase::Suspect { .. })
        },
    );
    assert!(
        opened
            .shell
            .core
            .host(&host)
            .is_some_and(|host| host.status != ConnectionStatus::Live)
    );
    let Phase::Suspect { since } = screen.advance(&opened.shell.core, Instant::now(), true) else {
        unreachable!("the screen stays suspect until the grace runs out");
    };
    assert!(matches!(
        screen.advance(
            &opened.shell.core,
            since + GRACE.saturating_sub(Duration::from_millis(1)),
            true
        ),
        Phase::Suspect { .. }
    ));
    assert!(matches!(
        screen.advance(&opened.shell.core, since + GRACE, true),
        Phase::Away { .. }
    ));
}

fn pump(opened: &mut ThreadShell) {
    let ThreadShell { shell, .. } = opened;
    let workspace = shell
        .entry
        .workspace_mut()
        .expect("a signed-in shell on a thread shows a workspace");
    shell.core.drain_with(|core, event| {
        workspace.conversation_mut().core_event(core, &event, false);
    });
    workspace.conversation_mut().finish_events(&shell.core);
}

fn turn(opened: &mut ThreadShell) -> Option<RunSummary> {
    let rows = RowSnapshots::capture(opened.workspace().conversation_mut(), None)?;
    (0..)
        .map_while(|index| rows.model(index))
        .find_map(|model| model.run)
}

#[test]
fn a_turn_that_loses_its_forge_stops_its_clock_at_the_drop_and_keeps_that_time() {
    let thread = ThreadId::from("frozen");
    let run = RunId("frozen-run".into());
    let started: Timestamp = 1_700_000_000_000;
    let running = Run {
        config: None,
        id: run.clone(),
        thread_id: thread.clone(),
        engine: EngineId::Claude,
        model: None,
        input_cutoff: 0,
        state: RunState::Running,
        usage: Usage::default(),
        session_id: None,
        seq: 2,
        started_at: started,
        continuation: None,
        seat: artisan_api::Seat::Primary,
    };
    let mut state = empty_state();
    state.runs.push(running.clone());
    state.head = 2;
    let forge = editor_aqua::core::runtime::runtime().block_on(
        test_support::editor::forge::StubForge::serve(state, axum::Router::new()),
    );
    let manual = test_support::clock::ManualClock::starting_at(started + 5_000);
    let mut opened = ThreadShell::open_stubbed_at(
        &forge,
        "freezing",
        "frozen",
        Motion::Reduced,
        manual.clock(),
    );
    forge
        .take("GET", "/threads/frozen/transcript")
        .respond(ItemsPage {
            items: vec![Item {
                position: 1,
                run_id: Some(run),
                ..test_support::items::item(
                    "frozen-thought",
                    thread.clone(),
                    1,
                    test_support::items::assistant_reply("Weighing it up"),
                )
            }],
            runs: vec![running],
            more: false,
            work: Vec::new(),
        });
    test_support::wait::wait_until(
        "the running turn to show",
        test_support::wait::LIVENESS,
        || {
            pump(&mut opened);
            turn(&mut opened).is_some_and(|run| run.ended_at.is_none())
        },
    );
    forge.stop_streaming();
    let dropped = manual.clock().timestamp();
    test_support::wait::wait_until(
        "the turn's clock to stop with the dropped stream",
        test_support::wait::LIVENESS,
        || {
            pump(&mut opened);
            turn(&mut opened).is_some_and(|run| run.ended_at == Some(dropped))
        },
    );
    manual.advance(Duration::from_secs(60));
    opened.shell.core.drain_with(|_, _| {});
    let host = opened.host.id.clone();
    let event = CoreEvent::Host {
        host,
        event: HostEvent::ThreadChanged {
            thread_id: thread,
            change: ThreadChange::Run,
        },
    };
    let ThreadShell { shell, .. } = &mut opened;
    let conversation = shell
        .entry
        .workspace_mut()
        .expect("a signed-in shell on a thread shows a workspace")
        .conversation_mut();
    conversation.core_event(&mut shell.core, &event, false);
    conversation.finish_events(&shell.core);
    assert_eq!(
        turn(&mut opened).and_then(|run| run.ended_at),
        Some(dropped),
        "a rebuild during the outage keeps the time the turn lost its Forge"
    );
}

#[test]
fn a_saved_snapshot_shows_the_workspace_on_frame_one_while_connecting_and_falls_back_after_grace() {
    use editor_aqua::core::{Core, EditorFiles, Services};

    let state = artisan_api::State {
        head: 1,
        projects: vec![
            serde_json::from_value(serde_json::json!({
                "id": "proj-1", "path": "/repo", "name": "repo", "seq": 1,
                "created_at": 1_700_000_000_000_i64, "removed": false
            }))
            .unwrap(),
        ],
        ..empty_state()
    };
    let saved = test_support::editor::core::StubbedHost::start(state, axum::Router::new());
    let files = EditorFiles {
        dir: saved.directory.path().to_owned(),
    };
    let profile = saved.core.account().profile().unwrap().clone();
    let machine = saved.host.0.as_str();
    test_support::wait::wait_until(
        "the first Editor saves the project",
        test_support::wait::LIVENESS,
        || files.dir.join(format!("snapshots/{machine}.json")).exists(),
    );
    drop(saved.core);
    drop(saved.forge);
    std::fs::write(
        files.dir.join("account.json"),
        serde_json::json!({
            "base_url": "http://127.0.0.1:1",
            "session_token": profile.account_id,
            "profile": profile,
        })
        .to_string(),
    )
    .unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    std::fs::write(
        files.dir.join("hosts.json"),
        serde_json::json!({
            "hosts": [HostConfig {
                id: HostId(machine.into()),
                name: "Local Forge".into(),
                address,
                fingerprint: "0".repeat(64),
                kind: HostKind::Local,
            }],
            "last": machine,
        })
        .to_string(),
    )
    .unwrap();
    let manual = test_support::clock::ManualClock::starting_at(1_700_000_000_000);
    let services = Services::new(
        "http://127.0.0.1:1",
        editor_aqua::core::Ae::new(test_support::editor::account::ScriptedAe::new(|_| {
            Err(editor_aqua::core::ae::AeError::Failed {
                command: "account status".to_owned(),
                detail: "offline".to_owned(),
            })
        })),
        editor_aqua::core::RelayRoute::Off,
        manual.clock(),
        editor_aqua::core::Wsl::new(test_support::editor::wsl::RecordedWsl),
    );
    let core = Core::with_services(files, services).unwrap();
    let host = core
        .host(&HostId(machine.into()))
        .expect("saved local host attaches synchronously");
    assert_eq!(host.status, ConnectionStatus::Connecting);
    assert!(host.has_cached_workspace());

    let mut screen = LostScreen::default();
    let start = manual.clock().now();
    let first = screen.advance(&core, start, false);
    assert_eq!(first, Phase::Suspect { since: start });
    assert_eq!(
        first.workspace(start, false),
        Phase::Connected.workspace(start, false),
        "cached workspace renders at full visibility on frame 1"
    );

    let after_grace = screen.advance(&core, start + GRACE, false);
    assert_eq!(
        after_grace,
        Phase::Away {
            since: start + GRACE
        }
    );
    drop(listener);
}

fn outdated_forge(updates: std::sync::Arc<std::sync::atomic::AtomicUsize>) -> TlsServer {
    use axum::routing::{get, post};
    let state = artisan_api::State {
        protocol: artisan_api::PROTOCOL_VERSION - 1,
        ..empty_state()
    };
    let router = axum::Router::new()
        .route("/state", get(move || async move { axum::Json(state) }))
        .route(
            artisan_api::UPDATE_PATH,
            post(move || async move {
                updates.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                axum::http::StatusCode::ACCEPTED
            }),
        );
    editor_aqua::core::runtime::runtime().block_on(TlsServer::serve(router))
}

fn explained_texts(
    screen: &mut LostScreen,
    opened: &ThreadShell,
    clock: &editor_aqua::core::Clock,
) -> (Vec<String>, aqua::UiApp) {
    let theme = ArtisanTheme::resolved();
    let now = clock.now();
    screen.advance(&opened.shell.core, now, true);
    let cover = screen.cover(
        &opened.shell.core,
        &Cover {
            theme: &theme,
            scale: 1.0,
            now,
            reduced: true,
        },
    );
    let app = test_support::editor::ui::mounted(900.0, 700.0, cover);
    (test_support::editor::ui::painted_texts(&app), app)
}

#[test]
fn an_outdated_forge_is_asked_to_update_from_the_loading_screen() {
    let updates = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let forge = outdated_forge(std::sync::Arc::clone(&updates));
    let config = HostConfig {
        id: HostId("studio".into()),
        name: "Studio".into(),
        address: forge.address().to_owned(),
        fingerprint: forge.fingerprint().to_owned(),
        kind: HostKind::Remote,
    };
    let manual = test_support::clock::ManualClock::starting_at(1_700_000_000_000);
    let mut opened = ThreadShell::open_on_at(
        config.clone(),
        "outdated-thread",
        Motion::Reduced,
        manual.clock(),
    );
    test_support::wait::wait_until("the host goes offline", Duration::from_secs(10), || {
        opened.shell.core.drain_with(|_, _| {});
        matches!(
            opened.shell.core.host(&config.id).map(|host| &host.status),
            Some(ConnectionStatus::Offline { .. })
        )
    });
    let clock = manual.clock();
    let mut screen = LostScreen::default();
    screen.advance(&opened.shell.core, clock.now(), true);
    manual.advance(EXPLAIN_AFTER);
    let (texts, mut app) = explained_texts(&mut screen, &opened, &clock);
    for expected in [
        "Studio is outdated.",
        "Update it to reconnect.",
        "Ask Studio to update",
    ] {
        assert!(
            texts.iter().any(|text| text == expected),
            "{expected:?} in {texts:?}"
        );
    }

    test_support::editor::ui::click(&mut app, lost::FIX);
    screen.dispatch(&mut opened.shell.core);
    test_support::wait::wait_until("Forge accepts the update", Duration::from_secs(10), || {
        opened.shell.core.drain_with(|_, _| {});
        matches!(
            opened
                .shell
                .core
                .host(&config.id)
                .map(editor_aqua::core::HostData::forge_update),
            Some(editor_aqua::core::host::ForgeUpdate::Updating)
        )
    });
    assert_eq!(updates.load(std::sync::atomic::Ordering::SeqCst), 1);
    let (texts, _) = explained_texts(&mut screen, &opened, &clock);
    assert!(
        texts.iter().any(|text| text == "Studio is updating."),
        "{texts:?}"
    );
    assert!(
        !texts.iter().any(|text| text == "Ask Studio to update"),
        "no second update while one runs: {texts:?}"
    );
}

#[test]
fn a_forge_being_started_again_names_its_computer_on_one_shimmering_line() {
    use editor_aqua::core::client::ForgeFault;
    use editor_aqua::core::{Problem, WslMachine, WslRecovery, WslStatus};

    let mut opened = ThreadShell::open("studio", "restarting-thread", Motion::Full);
    let host = opened.host.id.clone();
    let name = opened.host.name.clone();
    let started = Instant::now();
    for machine in [WslMachine::Running, WslMachine::Stopped] {
        let data = opened
            .shell
            .core
            .host_mut(&host)
            .expect("the thread's computer is paired");
        data.status = ConnectionStatus::Offline {
            attempt: 1,
            reason: Problem::new("Lost the connection to Forge."),
            fault: Some(ForgeFault::Unreachable),
        };
        data.wsl = Some(WslStatus {
            distro: "Ubuntu".into(),
            machine,
            recovery: WslRecovery::Starting,
        });
        let mut screen = LostScreen::default();
        screen.advance(&opened.shell.core, started, false);
        let cover = screen.cover(
            &opened.shell.core,
            &Cover {
                theme: &ArtisanTheme::resolved(),
                scale: 1.0,
                now: started + EXPLAIN_AFTER * 2,
                reduced: false,
            },
        );
        let fonts = aqua_text::SharedFonts::new();
        editor_aqua::ui::fonts::register_bundled_fonts(&fonts);
        let mut app = aqua::UiApp::new(fonts, aqua_text::SharedRuns::new());
        app.set_viewport(900.0, 700.0, 1.0);
        test_support::editor::ui::mount(&mut app, cover);
        let texts = test_support::editor::ui::painted_texts(&app);
        assert!(
            texts.contains(&format!("{name} is restarting Artisan Editor")),
            "{texts:?}"
        );
        for replaced in ["isn't running", "starting it back up"] {
            assert!(
                !texts.iter().any(|text| text.contains(replaced)),
                "{replaced:?} in {texts:?}"
            );
        }
        assert!(
            app.tree_mut()
                .emit_scene()
                .into_iter()
                .any(|(_, item)| matches!(item, aqua_core::DisplayItem::PushHslTextShimmer(_))),
            "the line shimmers"
        );
    }
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one first connection followed from the cover to the last fade"
)]
fn a_first_connection_lands_the_thread_while_the_window_still_fades_in() {
    use editor_aqua::core::EditorFiles;
    use editor_aqua::shell::application::{NotificationStart, ShellApplication};
    use editor_aqua::shell::rebuild_stats::take_tally;
    use test_support::clock::ManualClock;
    use test_support::editor::shell::headless;
    use test_support::wait::{LIVENESS, wait_until};

    const FRAME: Duration = Duration::from_millis(16);
    let clock = ManualClock::starting_at(1_700_000_000_000);
    let forge = editor_aqua::core::runtime::runtime().block_on(
        test_support::editor::forge::StubForge::serve(empty_state(), axum::Router::new()),
    );
    let config = test_support::editor::core::stub_host("studio", "Forge", &forge);
    let mut opened = ThreadShell::open_on_at(config, "first", Motion::Full, clock.clock());
    let host = opened.host.id.clone();
    let window = opened.window("first");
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
    app.initial = None;
    let ui = app.ui.ui_mut();
    let element = app
        .views
        .build(&mut app.shell, ui, &window)
        .expect("build the window before the first connection");
    ui.mount(|_| element).expect("mount the window");
    ui.build_frame().expect("lay out the window");
    app.mounted = true;
    assert!(app.ui.ui().find_debug_selector(lost::SCREEN).is_some());

    let reply = |index: u64| {
        test_support::items::item(
            format!("reply-{index}"),
            "first",
            index,
            test_support::items::assistant_reply(format!("Reply {index}.")),
        )
    };
    wait_until("the thread to load", LIVENESS, || {
        if let Some(request) = forge.try_take("GET", "/threads/first/transcript") {
            request.respond(ItemsPage {
                items: (1..60).map(reply).collect(),
                runs: Vec::new(),
                work: Vec::new(),
                more: false,
            });
        }
        runtime.dispatch_wake(&mut app, window.id);
        app.shell
            .core
            .host(&host)
            .is_some_and(editor_aqua::core::HostData::is_live)
            && !conversation(&mut app).rows.is_empty()
    });
    let start = runtime.clock();
    let mut frame = 0;
    let mut draw = |app: &mut ShellApplication<RootViews>, runtime: &mut aqua::Aqua| {
        clock.advance(FRAME);
        runtime.dispatch_wake(app, window.id);
        runtime.draw_ready(app, start + FRAME * (frame + 1));
        app.ui.ui_mut().build_frame().expect("lay out the frame");
        frame += 1;
        runtime.dispatch_frame_completed(app, window.id, u64::from(frame));
    };
    let landed = (0..12).position(|_| {
        draw(&mut app, &mut runtime);
        !conversation(&mut app).is_landing()
    });
    assert!(
        landed.is_some(),
        "the thread waited for the window to finish growing"
    );
    let faded = body_opacity(&app);
    assert!(faded < 1.0, "the window is still fading in, at {faded}");

    for _ in 0..4 {
        draw(&mut app, &mut runtime);
    }
    let opening = take_tally();
    assert!(
        opening.rebuilds <= 3,
        "connecting and landing the thread rebuilt the window {} times for {:?}",
        opening.rebuilds,
        opening.reasons
    );
    let before = body_opacity(&app);
    for _ in 0..4 {
        draw(&mut app, &mut runtime);
    }
    let tally = take_tally();
    let after = body_opacity(&app);
    assert!(
        after > before,
        "the window keeps fading in: landed after {landed:?} frames at {faded}, then {before} and {after}"
    );
    assert_eq!(
        tally.rebuilds, 0,
        "a fading window was rebuilt for {:?}",
        tally.reasons
    );
}

fn body_opacity(app: &editor_aqua::shell::application::ShellApplication<RootViews>) -> f32 {
    let ui = app.ui.ui();
    ui.tree()
        .sole_node_with_key(aqua_ui::tree::hash_key(aqua_ui::element::Key::from(
            "workspace-body",
        )))
        .and_then(|node| ui.tree().get(node))
        .and_then(|record| record.paint().opacity)
        .expect("the window's body has an opacity")
}

fn conversation(
    app: &mut editor_aqua::shell::application::ShellApplication<RootViews>,
) -> &mut editor_aqua::conversation::controller::Conversation {
    app.shell
        .entry
        .workspace_mut()
        .expect("a signed-in shell on a thread shows a workspace")
        .conversation_mut()
}
