use editor_aqua::core::{ConnectionStatus, HostConfig, HostId, HostKind, Screen, SettingsPage};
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
            opened
                .shell
                .core
                .host(&host)
                .is_some_and(|host| host.status != ConnectionStatus::Live)
        },
    );
    let dropped = start + Duration::from_secs(1);
    assert_eq!(
        screen.advance(&opened.shell.core, dropped, true),
        Phase::Suspect { since: dropped }
    );
    assert!(matches!(
        screen.advance(&opened.shell.core, dropped + GRACE, true),
        Phase::Away { .. }
    ));
}
