use super::*;
use crate::ui::media::source::MediaFailure;
use aqua_core::{InputEvent, Key, KeyEvent, Modifiers, NamedKey, NumericRangeSemantics, Role};
use aqua_text::{SharedFonts, SharedRuns};
use aqua_ui::tree::AccessibilityRequest;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

fn media_services(fetcher: MediaFetcher) -> MediaServices {
    MediaServices {
        width: 600.0,
        fetcher,
        images: crate::ui::media::image::Images::new(),
        player: editor_audio::Player::new(),
        audio_assets: crate::ui::media::audio::AudioAssets::new(),
        model_assets: crate::ui::media::model::load::ModelAssets::new(),
        image_assets: aqua::ImageAssets::default(),
        model_capability: Rc::new(|| None),
        scale: 1.0,
        effect: Rc::new(|_| {}),
        wake: Arc::new(|| {}),
    }
}

fn said(app: &aqua::UiApp) -> Vec<String> {
    app.tree()
        .traverse()
        .into_iter()
        .filter_map(|node| match &app.tree().get(node)?.kind {
            aqua_ui::tree::NodeKind::Text(text) => Some(text.text().to_owned()),
            aqua_ui::tree::NodeKind::Box(_)
            | aqua_ui::tree::NodeKind::Media(_)
            | aqua_ui::tree::NodeKind::Scroll(_)
            | aqua_ui::tree::NodeKind::Canvas(_)
            | aqua_ui::tree::NodeKind::Viewport3D(_) => None,
        })
        .collect()
}

#[test]
fn an_unreachable_track_offers_retry_that_fetches_it_again() {
    let reachable = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&reachable);
    let fetcher = MediaFetcher::new("forge", move |_| {
        let up = flag.load(Ordering::SeqCst);
        Box::pin(async move {
            if up {
                Err(MediaLoadError::Fetch(MediaFailure::Missing))
            } else {
                Err(MediaLoadError::Fetch(MediaFailure::ForgeUnreachable(
                    Arc::new(std::io::Error::other("Forge did not answer")),
                )))
            }
        })
    })
    .owned_by(&[3], 1);
    let block: AudioBlock = serde_json::from_str(r#"{"src":"tracks/intro.ogg"}"#).unwrap();
    let media = media_services(fetcher);
    let state = AudioState::default();
    let invalidated = Rc::new(Cell::new(0));
    let render = || {
        let count = Rc::clone(&invalidated);

        let invalidate: Rc<dyn Fn()> = Rc::new(move || count.set(count.get() + 1));
        block.view(
            "audio",
            &ArtisanTheme::resolved(),
            &media,
            &state,
            &invalidate,
        )
    };
    let mount = |view: Element| {
        let mut app = aqua::UiApp::new(SharedFonts::new(), SharedRuns::new());
        app.mount(|_| view).unwrap();
        app.set_viewport(600.0, 200.0, 1.0);
        app.build_frame().unwrap();
        app
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    let failed = "Couldn't load intro.ogg.";
    let mut app = loop {
        media.audio_assets.drain();
        let app = mount(render());
        if said(&app).iter().any(|text| text == failed) {
            break app;
        }
        assert!(
            Instant::now() < deadline,
            "the unreachable fetch fails in time"
        );
        std::thread::yield_now();
    };
    assert!(said(&app).iter().any(|text| text == "Try again"));
    assert!(
        !said(&app)
            .iter()
            .any(|text| text.contains("did not answer") || text.contains("tracks/")),
        "the cause and the source path are details, not painted text: {:?}",
        said(&app)
    );
    reachable.store(true, Ordering::SeqCst);
    assert!(app.focus_key("audio-track-0-retry"));
    let enter = KeyEvent {
        key: Key::Named(NamedKey::Enter),
        modifiers: Modifiers::default(),
        repeat: false,
    };
    app.handle_input(&InputEvent::KeyDown(enter));
    app.handle_input(&InputEvent::KeyUp(enter));
    assert_eq!(invalidated.get(), 1);
    loop {
        media.audio_assets.drain();
        let app = mount(render());
        let missing = app.tree().emit_semantics().iter().any(|node| {
            node.description
                .as_deref()
                .is_some_and(|detail| detail.contains("the file does not exist"))
        });
        if missing && said(&app).iter().any(|text| text == failed) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the retried fetch settles in time"
        );
        std::thread::yield_now();
    }
}

fn mounted(view: Element) -> aqua::UiApp {
    let mut app = aqua::UiApp::new(SharedFonts::new(), SharedRuns::new());
    app.mount(|_| view).unwrap();
    app.set_viewport(600.0, 200.0, 1.0);
    app.build_frame().unwrap();
    app
}

fn press(app: &mut aqua::UiApp, key: Key) {
    let event = KeyEvent {
        key,
        modifiers: Modifiers::default(),
        repeat: false,
    };
    app.handle_input(&InputEvent::KeyDown(event));
    app.handle_input(&InputEvent::KeyUp(event));
}

fn node(app: &aqua::UiApp, role: Role, label: &str) -> aqua_core::SemanticNode {
    app.tree()
        .emit_semantics()
        .into_iter()
        .find(|node| node.role == role && node.label == label)
        .unwrap_or_else(|| panic!("no {role:?} named {label:?}"))
}

fn fire(app: &aqua::UiApp, node: aqua_core::NodeId, kind: aqua_ui::tree::ActionKind) {
    fire_request(app, node, kind, None);
}

fn fire_request(
    app: &aqua::UiApp,
    node: aqua_core::NodeId,
    kind: aqua_ui::tree::ActionKind,
    request: Option<AccessibilityRequest>,
) {
    app.tree().fire_action(aqua_ui::tree::ActionEvent {
        source: None,
        node,
        kind,
        text: None,
        focused: None,
        request,
    });
}

#[test]
fn the_play_button_is_named_and_toggles_from_keyboard_and_assistive_tech() {
    let toggles = Rc::new(Cell::new(0));
    let count = Rc::clone(&toggles);

    let button = |shown: &Shown| {
        let count = Rc::clone(&count);
        play_button(
            "row",
            &ArtisanTheme::resolved(),
            shown,
            "intro.ogg",
            move || count.set(count.get() + 1),
        )
    };
    let playing = mounted(button(&Shown::Playing {
        position: Duration::ZERO,
        duration: Some(Duration::from_secs(1)),
    }));
    node(&playing, Role::Button, "Pause intro.ogg");
    let mut app = mounted(button(&Shown::Idle));
    let play = node(&app, Role::Button, "Play intro.ogg");
    assert!(play.focusable);
    assert!(app.focus_key("row-button"));
    press(&mut app, Key::Named(NamedKey::Enter));
    assert_eq!(toggles.get(), 1);
    press(&mut app, Key::Char(' '));
    assert_eq!(toggles.get(), 2);
    fire(&app, play.node, aqua_ui::tree::ActionKind::Activate);
    assert_eq!(toggles.get(), 3);
}

#[test]
fn the_progress_line_is_a_slider_that_keyboard_and_assistive_tech_seek() {
    let seeks = Rc::new(RefCell::new(Vec::new()));
    let sink = Rc::clone(&seeks);
    let timeline = Timeline {
        position: Duration::from_secs(20),
        duration: Duration::from_secs(60),
        playing: false,
    };
    let mut app = mounted(timeline.view(
        &ArtisanTheme::resolved(),
        "row-line".to_owned(),
        "intro.ogg",
        || None,
        move |seek| match seek {
            Seek::Commit(to) => sink.borrow_mut().push(to),
            Seek::Preview(_) | Seek::Cancel => panic!("keyboard seeks commit immediately"),
        },
    ));
    let slider = node(&app, Role::Slider, "Seek intro.ogg");
    assert!(slider.focusable);
    assert_eq!(
        slider.numeric_range,
        Some(NumericRangeSemantics {
            min: 0.0,
            max: 60.0,
            value: 20.0,
            step: 5.0,
        })
    );
    assert!(app.focus_key("row-line"));
    for key in [
        Key::Named(NamedKey::Right),
        Key::Named(NamedKey::Left),
        Key::Named(NamedKey::Home),
        Key::Named(NamedKey::End),
    ] {
        press(&mut app, key);
    }
    let kind = aqua_ui::tree::ActionKind::AccessibilityRequest;
    for request in [
        AccessibilityRequest::SetValue(42.0),
        AccessibilityRequest::SetValue(600.0),
        AccessibilityRequest::SetValue(f64::NAN),
        AccessibilityRequest::Increment,
        AccessibilityRequest::Decrement,
    ] {
        fire_request(&app, slider.node, kind, Some(request));
    }
    let seconds = |value: u64| Duration::from_secs(value);
    assert_eq!(
        seeks.borrow().as_slice(),
        &[
            seconds(25),
            seconds(15),
            seconds(0),
            seconds(60),
            seconds(42),
            seconds(60),
            seconds(25),
            seconds(15),
        ]
    );
}

#[test]
fn dragging_a_cued_track_previews_without_playing_and_can_be_cancelled_or_released_outside() {
    use test_support::wait::{LIVENESS, wait_for};
    let media = media_services(
        MediaFetcher::new("forge", |_| {
            Box::pin(async { Ok(test_support::audio::wav(1, 8_000, &vec![0; 8_000 * 28]).into()) })
        })
        .owned_by(&[3], 1),
    );
    let state = AudioState::default();
    let invalidate: Rc<dyn Fn()> = Rc::new(|| {});
    let block = AudioBlock::linked(std::iter::once((
        "clip.wav".to_owned().into(),
        "Clip".into(),
    )));
    let render = || {
        media.audio_assets.drain();
        block.view(
            "clip",
            &ArtisanTheme::resolved(),
            &media,
            &state,
            &invalidate,
        )
    };
    let mut app = wait_for("the track to finish loading", LIVENESS, || {
        let app = mounted(render());
        app.tree()
            .emit_semantics()
            .iter()
            .any(|n| n.role == Role::Slider)
            .then_some(app)
    });
    let slider = |app: &aqua::UiApp| node(app, Role::Slider, "Seek Clip");
    let bar = slider(&app).bounds.unwrap();
    let pointer = |x, y, buttons| aqua_core::PointerEvent {
        detail: aqua_core::PointerDetail::NOT_REPORTED,
        contact: 0,
        kind: aqua_core::PointerKind::Mouse,
        position: aqua_core::Point::new(x, y),
        buttons,
    };
    let update = |app: &mut aqua::UiApp, event| {
        app.handle_input(&event);
        app.refresh(vec![render()]).unwrap();
        app.build_frame().unwrap();
        slider(app).numeric_range.unwrap().value
    };
    let press = InputEvent::PointerDown(
        pointer(bar.center().x, bar.center().y, 1),
        PointerButton::Primary,
    );
    let past_end = InputEvent::PointerMove(pointer(bar.right() + 15.0, bar.y - 30.0, 1));
    let before_start = InputEvent::PointerMove(pointer(bar.x - 15.0, bar.bottom() + 30.0, 1));
    assert_eq!(update(&mut app, press.clone()), 14.0);
    assert_eq!(update(&mut app, past_end.clone()), 28.0);
    assert!(said(&app).iter().any(|text| text == "0:28 / 0:28"));
    assert_eq!(
        update(&mut app, InputEvent::PointerCancel { contact: 0 }),
        0.0
    );
    assert_eq!(update(&mut app, press.clone()), 14.0);
    let escape = KeyEvent {
        key: Key::Named(NamedKey::Escape),
        modifiers: Modifiers::default(),
        repeat: false,
    };
    assert_eq!(update(&mut app, InputEvent::KeyDown(escape)), 0.0);
    assert_eq!(update(&mut app, InputEvent::KeyUp(escape)), 0.0);
    let release = InputEvent::PointerUp(
        pointer(bar.center().x, bar.center().y, 0),
        PointerButton::Primary,
    );
    assert_eq!(update(&mut app, release), 0.0);
    assert_eq!(update(&mut app, press.clone()), 14.0);
    assert_eq!(update(&mut app, InputEvent::Focused(false)), 0.0);
    assert_eq!(update(&mut app, InputEvent::Focused(true)), 0.0);
    assert_eq!(update(&mut app, press), 14.0);
    assert_eq!(update(&mut app, before_start.clone()), 0.0);
    assert_eq!(update(&mut app, past_end), 28.0);
    let up = InputEvent::PointerUp(
        pointer(bar.center().x, bar.y - 30.0, 0),
        PointerButton::Primary,
    );
    assert_eq!(update(&mut app, up), 14.0);
    assert_eq!(update(&mut app, before_start), 14.0);
    let grip = bar.center().x + 5.0;
    let grab = InputEvent::PointerDown(pointer(grip, bar.center().y, 1), PointerButton::Primary);
    assert_eq!(update(&mut app, grab), 14.0);
    let release = InputEvent::PointerUp(pointer(grip, bar.y - 40.0, 0), PointerButton::Primary);
    assert_eq!(update(&mut app, release), 14.0);
    assert_eq!(media.player.snapshot().state, PlaybackState::Idle);
}

#[test]
fn dragging_back_from_the_end_moves_immediately_as_the_time_readout_changes() {
    use aqua_core::{Point, PointerEvent, PointerKind};
    let media = media_services(MediaFetcher::new("forge", |_| {
        unreachable!("already loaded")
    }));
    let block = AudioBlock::linked(std::iter::once((
        "clip.wav".to_owned().into(),
        "Clip".into(),
    )));
    let invalidate: Rc<dyn Fn()> = Rc::new(|| {});
    let path = Path::new("clip.wav");
    let track = TrackView {
        id: "clip".to_owned(),
        name: "Clip".to_owned(),
        row: Rc::new(Row::new(Some(path.to_owned()))),
        wake: Arc::clone(&media.wake),
        track: &block.tracks[0],
        theme: &ArtisanTheme::resolved(),
        media: &media,
        invalidate: &invalidate,
    };
    let render = || {
        let shown = Shown::Ended {
            duration: Duration::from_secs(610),
        }
        .preview(track.row.drag.get());
        track.controls(path, Arc::from([]), &shown)
    };
    let fonts = SharedFonts::new();
    crate::ui::fonts::register_bundled_fonts(&fonts);
    let mut app = aqua::UiApp::new(fonts, SharedRuns::new());
    app.mount(|_| render()).unwrap();
    app.set_viewport(600.0, 200.0, 1.0);
    app.build_frame().unwrap();
    let slider = |app: &aqua::UiApp| node(app, Role::Slider, "Seek Clip");
    let bar = slider(&app).bounds.unwrap();
    let pointer = |offset| PointerEvent {
        detail: aqua_core::PointerDetail::NOT_REPORTED,
        contact: 0,
        kind: PointerKind::Mouse,
        position: Point::new(bar.right() - 2.0 - offset, bar.center().y),
        buttons: 1,
    };
    let update = |app: &mut aqua::UiApp, event| {
        app.handle_input(&event);
        app.refresh(vec![render()]).unwrap();
        app.build_frame().unwrap();
        slider(app).numeric_range.unwrap().value
    };
    let mut previous = update(
        &mut app,
        InputEvent::PointerDown(pointer(0.0), PointerButton::Primary),
    );
    for offset in [12.0, 13.0, 14.0] {
        let current = update(&mut app, InputEvent::PointerMove(pointer(offset)));
        assert!(
            current < previous,
            "a leftward drag must always move the playhead back"
        );
        previous = current;
    }
}

#[test]
fn a_track_transcript_is_parsed_and_disclosed_to_the_accessibility_tree() {
    let single: AudioBlock =
        serde_json::from_str(r#"{"src":"a.ogg","transcript":"  Hello there  "}"#).unwrap();
    assert_eq!(single.tracks[0].transcript.as_deref(), Some("Hello there"));
    let tracks: AudioBlock = serde_json::from_str(
        r#"{"tracks":[{"src":"a.ogg","transcript":"First"},{"src":"b.ogg","transcript":" "}]}"#,
    )
    .unwrap();
    assert_eq!(tracks.tracks[0].transcript.as_deref(), Some("First"));
    assert_eq!(tracks.tracks[1].transcript, None);
    let state = AudioState::default();
    let render = || {
        mounted(transcript_view(
            "row",
            &ArtisanTheme::resolved(),
            "Hello there",
            state.row("row", 0, None, false),
            Rc::new(|| {}),
        ))
    };
    let mut app = render();
    let closed = node(&app, Role::Button, "Show transcript");
    assert_eq!(closed.expanded, Some(false));
    assert!(
        !app.tree()
            .emit_semantics()
            .iter()
            .any(|node| node.label == "Hello there")
    );
    assert!(app.focus_key("row-transcript"));
    press(&mut app, Key::Named(NamedKey::Enter));
    let app = render();
    let open = node(&app, Role::Button, "Hide transcript");
    assert_eq!(open.expanded, Some(true));
    assert!(
        app.tree()
            .emit_semantics()
            .iter()
            .any(|node| node.label == "Hello there")
    );
}

fn snapshot(state: PlaybackState) -> Snapshot {
    Snapshot {
        track: Some("track.wav".into()),
        state,
        position: Duration::from_secs(75),
        duration: Some(Duration::from_secs(100)),
    }
}

fn shown(snapshot: &Snapshot, track: &str) -> (Shown, f32, Option<String>) {
    let shown = Shown::of(snapshot, Path::new(track));
    let (progress, time) = (
        shown.timeline().map_or(0.0, Timeline::share),
        shown.time(false),
    );
    (shown, progress, time)
}

#[test]
fn shared_player_renders_only_its_track_and_clamps_position() {
    let mut value = snapshot(PlaybackState::Playing);
    assert_eq!(shown(&value, "other.wav"), (Shown::Idle, 0.0, None));
    assert_eq!(
        shown(&value, "track.wav"),
        (
            Shown::Playing {
                position: Duration::from_secs(75),
                duration: Some(Duration::from_secs(100)),
            },
            0.75,
            Some("1:15 / 1:40".into())
        )
    );
    value.position = Duration::from_secs(200);
    assert_eq!(
        shown(&value, "track.wav"),
        (
            Shown::Playing {
                position: Duration::from_secs(100),
                duration: Some(Duration::from_secs(100)),
            },
            1.0,
            Some("1:40 / 1:40".into())
        )
    );
}

#[test]
fn loading_ended_and_missing_duration_keep_source_time_semantics() {
    let mut value = snapshot(PlaybackState::Loading);
    assert_eq!(
        shown(&value, "track.wav"),
        (Shown::Loading, 0.0, Some("Loading…".into()))
    );
    value.state = PlaybackState::Ended;
    value.duration = Some(Duration::from_secs(3725));
    assert_eq!(
        shown(&value, "track.wav"),
        (
            Shown::Ended {
                duration: Duration::from_secs(3725),
            },
            1.0,
            Some("1:02:05 / 1:02:05".into())
        )
    );
    value.state = PlaybackState::Paused;
    value.duration = None;
    assert_eq!(
        shown(&value, "track.wav"),
        (
            Shown::Paused {
                position: Duration::from_secs(75),
                duration: None,
            },
            0.0,
            Some("1:15".into())
        )
    );
}

#[test]
fn cueing_a_fetched_track_moves_its_slider_without_starting_or_cueing_its_replacement() {
    use test_support::wait::{LIVENESS, wait_for};
    let media = media_services(
        MediaFetcher::new("forge", |request| {
            let seconds = if request.path == "first.wav" { 3 } else { 2 };
            Box::pin(async move {
                Ok(test_support::audio::wav(1, 8_000, &vec![0; 8_000 * seconds]).into())
            })
        })
        .owned_by(&[3], 1),
    );
    let state = AudioState::default();
    let invalidate: Rc<dyn Fn()> = Rc::new(|| {});
    let render = |path: &str| {
        let block = AudioBlock::linked(std::iter::once((path.to_owned().into(), "Clip".into())));
        wait_for(
            "the loaded track to expose a seekable duration",
            LIVENESS,
            || {
                media.audio_assets.drain();
                let app = mounted(block.view(
                    "clip",
                    &ArtisanTheme::resolved(),
                    &media,
                    &state,
                    &invalidate,
                ));
                let slider = app
                    .tree()
                    .emit_semantics()
                    .into_iter()
                    .find(|node| node.role == Role::Slider && node.label == "Seek Clip")?;
                Some((app, slider.node, slider.numeric_range?))
            },
        )
    };
    let (app, slider, range) = render("first.wav");
    assert_eq!(range.max, 3.0);
    fire_request(
        &app,
        slider,
        aqua_ui::tree::ActionKind::AccessibilityRequest,
        Some(AccessibilityRequest::SetValue(1.25)),
    );
    assert_eq!(render("first.wav").2.value, 1.25);
    assert_eq!(media.player.snapshot().state, PlaybackState::Idle);
    let (_, _, replacement) = render("second.wav");
    assert_eq!(replacement.max, 2.0);
    assert_eq!(replacement.value, 0.0);
}

#[test]
fn unnamed_sources_keep_data_and_url_parameters_out_of_titles() {
    let block: AudioBlock = serde_json::from_str(
        r#"{"tracks":[{"src":"data:audio/wav;base64,SGVsbG8="},{"src":"https://example.org/scene.wav?key=private#time"},{"src":"intro.wav","name":"  Overture  "}]}"#,
    ).unwrap();
    assert_eq!(
        block
            .tracks
            .iter()
            .map(Track::shown_name)
            .collect::<Vec<_>>(),
        ["Audio", "scene.wav", "Overture"]
    );
}

#[test]
fn track_identity_uses_payload_bytes_or_remote_url() {
    let track = |source: &str| track_path(&MediaSource::from(source.to_owned()), None, "test");
    let first = track("data:audio/wav;base64,SGVsbG8=").expect("a data track has an identity");
    assert_eq!(Some(first.clone()), track("data:audio/wav;base64,SGVsbG8="));
    assert_ne!(Some(first), track("data:audio/wav;base64,V29ybGQ="));
    let remote = track("https://example.invalid/a.wav").expect("a URL identifies a track");
    assert_eq!(Some(remote.clone()), track("https://example.invalid/a.wav"));
    assert_ne!(Some(remote), track("https://example.invalid/b.wav"));
}

#[test]
fn a_long_playlist_mounts_the_current_rows_and_releases_them_on_scroll() {
    let tracks: Vec<_> = (0..120)
        .map(|n| serde_json::json!({"src":format!("recording-{n}.wav")}))
        .collect();
    let block: AudioBlock = serde_json::from_value(serde_json::json!({"tracks":tracks})).unwrap();
    let media = media_services(
        MediaFetcher::new("forge", |_| {
            Box::pin(async { Err(MediaLoadError::Fetch(MediaFailure::Missing)) })
        })
        .owned_by(&[8], 1),
    );
    let state = AudioState::default();
    let invalidate: Rc<dyn Fn()> = Rc::new(|| {});
    let render = || {
        block.view(
            "samples",
            &ArtisanTheme::resolved(),
            &media,
            &state,
            &invalidate,
        )
    };
    let mut app = mounted(render());
    assert!(said(&app).iter().any(|text| text == "recording-0.wav"));
    assert!(state.0.borrow().rows.len() < 30);
    let first = Rc::downgrade(
        &state.0.borrow().rows[&("samples".to_owned(), 0)]
            .row()
            .unwrap(),
    );
    let scroll = app
        .tree()
        .traverse()
        .into_iter()
        .find(|node| app.tree().scroll_offset(*node).is_some())
        .unwrap();
    assert!(
        app.tree_mut()
            .scroll_to(scroll, aqua_core::Point::new(0.0, 40_000.0))
    );
    app.build_frame().unwrap();
    app.refresh(vec![render()]).unwrap();
    app.build_frame().unwrap();
    assert!(
        said(&app).iter().any(|text| text == "recording-119.wav"),
        "{:?}",
        said(&app)
    );
    assert!(first.upgrade().is_none());
    drop(app);
    assert!(
        state
            .0
            .borrow()
            .rows
            .values()
            .all(|slot| slot.row().is_none())
    );
}

#[test]
fn a_buffered_track_survives_a_short_scroll_and_releases_its_bytes_far_away() {
    use test_support::wait::{LIVENESS, wait_until};
    let bytes: Arc<[u8]> = test_support::audio::wav(1, 8_000, &vec![0; 8_000]).into();
    let source = Arc::clone(&bytes);
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let count = Arc::clone(&calls);
    let media = media_services(
        MediaFetcher::new("forge", move |_| {
            count.fetch_add(1, Ordering::SeqCst);
            let track = Arc::clone(&source);
            Box::pin(async move { Ok(track) })
        })
        .owned_by(&[7], 1),
    );
    let state = AudioState::default();
    let block = AudioBlock::linked(std::iter::once((
        "song.wav".to_owned().into(),
        "Song".into(),
    )));
    let invalidate: Rc<dyn Fn()> = Rc::new(|| {});
    let show = |top| {
        let view = block.view(
            "song",
            &ArtisanTheme::resolved(),
            &media,
            &state,
            &invalidate,
        );
        mounted(
            ui::Container::new()
                .width(600.0)
                .height(200.0)
                .clip(true)
                .child(view.style(Style::new().absolute_at(Some(0.0), Some(top), None, None)))
                .build(),
        )
    };
    for _ in 0..2 {
        show(450.0);
    }
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    for expected in 1..=2 {
        wait_until("audio to enter the prefetch margin", LIVENESS, || {
            media.audio_assets.drain();
            show(245.0)
                .tree()
                .emit_semantics()
                .iter()
                .any(|node| node.label == "Seek Song")
        });
        for top in [0.0, 230.0, 0.0, 450.0, 450.0] {
            show(top);
        }
        assert_eq!(calls.load(Ordering::SeqCst), expected);
        wait_until("offscreen audio bytes to be released", LIVENESS, || {
            Arc::strong_count(&bytes) == 2
        });
    }
}

#[test]
fn adjusting_audio_volume_leaves_the_cue_and_video_volume_alone() {
    use test_support::wait::{LIVENESS, wait_for};
    let media = media_services(
        MediaFetcher::new("forge", |_| {
            Box::pin(async { Ok(test_support::audio::wav(1, 8_000, &vec![0; 8_000]).into()) })
        })
        .owned_by(&[3], 1),
    );
    let state = AudioState::default();
    let invalidate: Rc<dyn Fn()> = Rc::new(|| {});
    let block = AudioBlock::linked(std::iter::once((
        "clip.wav".to_owned().into(),
        "Clip".into(),
    )));
    let render = || {
        media.audio_assets.drain();
        ui::Container::column()
            .child(ui::Container::new().height(184.0).build())
            .child(block.view(
                "clip",
                &ArtisanTheme::resolved(),
                &media,
                &state,
                &invalidate,
            ))
            .build()
    };
    let mut app = wait_for("audio controls", LIVENESS, || {
        let mut app = aqua::UiApp::new(SharedFonts::new(), SharedRuns::new());
        app.mount(|_| render()).unwrap();
        app.set_viewport(600.0, 300.0, 1.0);
        app.build_frame().unwrap();
        app.tree()
            .emit_semantics()
            .iter()
            .any(|n| n.label == "Seek Clip")
            .then_some(app)
    });
    let original = Output::Audio.current();
    let video = Output::Video.current();
    let pointer = |position, buttons| aqua_core::PointerEvent {
        detail: aqua_core::PointerDetail::NOT_REPORTED,
        contact: 0,
        kind: aqua_core::PointerKind::Mouse,
        position,
        buttons,
    };
    let update = |app: &mut aqua::UiApp, event| {
        app.handle_input(&event);
        app.refresh(vec![render()]).unwrap();
        app.build_frame().unwrap();
        node(app, Role::Slider, "Volume for Clip")
    };
    let button = node(
        &app,
        Role::Button,
        if original.percent() == 0 {
            "Unmute Clip"
        } else {
            "Mute Clip"
        },
    );
    let center = button.bounds.unwrap().center();
    check_touch_volume(&mut app, center, render);
    let hover = InputEvent::PointerMove(pointer(center, 0));
    let bar = update(&mut app, hover).bounds.unwrap();
    let down = InputEvent::PointerDown(pointer(bar.center(), 1), PointerButton::Primary);
    assert_eq!(update(&mut app, down).numeric_range.unwrap().value, 50.0);
    assert_eq!(Output::Video.current(), video);
    assert_eq!(
        node(&app, Role::Slider, "Seek Clip")
            .numeric_range
            .unwrap()
            .value,
        0.0
    );
    update(&mut app, InputEvent::PointerCancel { contact: 0 });
    assert_eq!(Output::Audio.current(), original);
}

fn check_touch_volume(
    app: &mut aqua::UiApp,
    center: aqua_core::Point,
    render: impl Fn() -> Element,
) {
    let original = Output::Audio.current();
    let finger = |buttons| aqua_core::PointerEvent {
        kind: aqua_core::PointerKind::Touch,
        contact: 5,
        position: center,
        buttons,
        detail: aqua_core::PointerDetail::NOT_REPORTED,
    };
    let tap = |app: &mut aqua::UiApp| {
        app.handle_input(&InputEvent::PointerDown(finger(1), PointerButton::Primary));
        app.handle_input(&InputEvent::PointerUp(finger(0), PointerButton::Primary));
        app.refresh(vec![render()]).unwrap();
        app.build_frame().unwrap();
    };
    tap(app);
    let rail = node(app, Role::Slider, "Volume for Clip")
        .bounds
        .unwrap()
        .center();
    assert_eq!(Output::Audio.current(), original);
    let mut gestures = aqua::touch::TouchGestures::default();
    let press = InputEvent::PointerDown(
        aqua_core::PointerEvent {
            position: rail,
            ..finger(1)
        },
        PointerButton::Primary,
    );
    let inputs = gestures.input(&press, aqua::Instant::ZERO, |at| {
        crate::ui::touch::target(app, at, app.touch_target(at))
    });
    for event in inputs {
        app.handle_input(&event);
    }
    assert_eq!(Output::Audio.current().percent(), 50);
    app.handle_input(&InputEvent::PointerCancel { contact: 5 });
    assert_eq!(Output::Audio.current(), original);
    tap(app);
    assert!(
        !app.tree()
            .emit_semantics()
            .iter()
            .any(|node| node.label == "Volume for Clip")
    );
}
