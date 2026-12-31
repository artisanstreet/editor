use super::{Button, Options, Route, Session};
use crate::core::{Screen, runtime::runtime};
use aqua_core::Point;
use artisan_api::desktop::{Frame, Input, Reply, Request, Tile};
use axum::{Json, Router, routing::post};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use image::{GenericImageView as _, ImageEncoder as _};
use std::{path::Path, sync::mpsc};
use test_support::{
    editor::forge::TlsServer,
    wait::{LIVENESS, wait_until},
};

fn tiles(screen: &image::RgbaImage) -> Vec<Tile> {
    let mut tiles = Vec::new();
    for y in (0..screen.height()).step_by(256) {
        for x in (0..screen.width()).step_by(256) {
            let width = (screen.width() - x).min(256);
            let height = (screen.height() - y).min(256);
            let mut bytes = Vec::new();
            image::codecs::png::PngEncoder::new(&mut bytes)
                .write_image(
                    &screen.view(x, y, width, height).to_image(),
                    width,
                    height,
                    image::ExtendedColorType::Rgba8,
                )
                .unwrap();
            tiles.push(Tile {
                x,
                y,
                pixels: STANDARD.encode(bytes),
            });
        }
    }
    tiles
}

fn host(screen: &image::RgbaImage) -> (TlsServer, mpsc::Receiver<(u32, u32)>) {
    let (width, height) = screen.dimensions();
    let first = std::sync::Arc::new(std::sync::Mutex::new(tiles(screen)));
    let (send, clicks) = mpsc::channel();
    let route = post(move |Json(request): Json<Request>| {
        let first = std::sync::Arc::clone(&first);
        let send = send.clone();
        async move {
            Json(match request {
                Request::Open => Reply::Opened("capture".into()),
                Request::Update { poll, .. } => {
                    for input in poll.events {
                        if let Input::Click {
                            x, y, down: true, ..
                        } = input
                        {
                            send.send((x, y)).unwrap();
                        }
                    }
                    Reply::Frame(Frame {
                        width,
                        height,
                        tiles: std::mem::take(&mut *first.lock().unwrap()),
                        copies: Vec::new(),
                        clipboard: None,
                    })
                }
                Request::Close { .. } => Reply::Closed,
            })
        }
    });
    (
        runtime().block_on(TlsServer::serve(Router::new().route("/desktop", route))),
        clicks,
    )
}

fn click(session: &mut Session, key: &str) {
    let ui = session.app.ui.ui();
    let button = ui
        .tree()
        .sole_node_with_key(aqua_ui::tree::hash_key(aqua_ui::element::Key::from(
            key.to_owned(),
        )))
        .unwrap_or_else(|| panic!("missing control {key}"));
    let bounds = ui.tree().visual_rect(button).unwrap();
    session
        .click(
            Point::new(bounds.x + bounds.w / 2.0, bounds.y + bounds.h / 2.0),
            Button::Left,
        )
        .unwrap();
}

fn options(directory: &Path, logical: (f64, f64)) -> Options {
    Options {
        fixture: "tests/qualification/fixtures/capture-computers.json".into(),
        route: Route::NewThread(None),
        route_name: "new-thread".into(),
        logical,
        scale: 1.0,
        focused: true,
        out_dir: std::env::var_os("ARTISAN_AQUA_CAPTURE_DIR")
            .map_or_else(|| directory.to_owned(), Into::into),
        latency: None,
    }
}

#[test]
fn capture_progress_omits_unsubmitted_composer_text() {
    let directory = tempfile::tempdir().unwrap();
    let (logs, _guard) = test_support::logs::capture();
    super::run_script(
        options(directory.path(), (960.0, 720.0)),
        "type draft-only-input\nquit",
    )
    .unwrap();
    let output = logs.text();
    assert!(output.contains("script step"));
    assert!(!output.contains("draft-only-input"));
}

#[test]
fn invalid_viewports_fail_before_loading_a_capture_fixture() {
    let directory = tempfile::tempdir().unwrap();
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 319.0] {
        for logical in [(bad, 600.0), (800.0, bad)] {
            let mut options = options(directory.path(), logical);
            options.fixture = directory.path().join("absent.json");
            assert!(matches!(
                Session::start(options),
                Err(super::SessionError::Viewport { .. })
            ));
        }
    }
}

#[test]
fn lossless_desktop_reassembles_tiles_and_maps_clicks_below_the_titlebar() {
    let remote = image::load_from_memory(include_bytes!(
        "../qualification/baselines/aqua/thread-content.png"
    ))
    .unwrap()
    .into_rgba8();
    let (server, clicks) = host(&remote);
    let directory = tempfile::tempdir().unwrap();
    let mut session = Session::start(options(
        directory.path(),
        (
            f64::from(remote.width()),
            f64::from(remote.height()) + 100.0,
        ),
    ))
    .unwrap();
    let id = session
        .scenario
        .fixture
        .stage
        .machines
        .iter()
        .find(|machine| machine.id == "mini")
        .unwrap()
        .host();
    session.app.shell.core.host_mut(&id).unwrap().client = server.client();
    session.frame().unwrap();
    click(&mut session, "artisan-sidebar-computers");
    click(&mut session, &format!("computer-desktop-{id}"));
    click(&mut session, "desktop-connect");
    let offset = f32::midpoint(100.0, crate::shell::layout::TITLEBAR_HEIGHT);
    let start = crate::measure::saturate(offset) as usize * remote.width() as usize * 4;
    wait_until(
        "a lossless frame covering the entire desktop",
        LIVENESS,
        || {
            session.frame().unwrap();
            let pixels = session.surface.read().unwrap();
            &pixels.rgba[start..start + remote.len()] == remote.as_raw().as_slice()
        },
    );
    session
        .run(&super::parse("settle\ncapture desktop-live.png").unwrap())
        .unwrap();
    session
        .click(Point::new(515.0, offset + 260.0), Button::Left)
        .unwrap();
    assert_eq!(clicks.recv_timeout(LIVENESS).unwrap(), (515, 260));
    click(&mut session, "desktop-menu-more");
    session
        .run(
            &super::parse(
                "settle\nexpect-visible Fit to window\ncapture desktop-options.png\nkey escape",
            )
            .unwrap(),
        )
        .unwrap();
    click(&mut session, "desktop-disconnect");
    assert_eq!(session.app.shell.core.screen(), &Screen::Computers);
    session.finish();
}
