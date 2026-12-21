use super::*;
use aqua::ImageAssetBudget;
use test_support::wait::{LIVENESS, wait_for};

#[test]
fn a_full_cache_can_keep_the_poster_layer_visible_through_a_seek() {
    let assets = ImageAssets::new(ImageAssetBudget {
        images: 2,
        animation_reserve: 1280 * 720 * 4,
        ..ImageAssetBudget::editor()
    });
    let still = assets
        .insert(DecodedImage::from_rgba(2048, 2048, vec![255; 2048 * 2048 * 4]).unwrap())
        .unwrap();
    let clip = Arc::new(Clip {
        input: decoder::Input::new(tempfile::NamedTempFile::new().unwrap()).unwrap(),
        audio: None,
        width: 1280,
        height: 720,
        duration: Some(Duration::from_secs(2)),
    });
    let wake: aqua::mailbox::Wake = Arc::new(|| {});
    let frame_job = |mode, position| {
        let clip = Arc::clone(&clip);
        Job::new(&wake, move |sender| async move {
            sender.show(DecodedFrame {
                clip,
                data: Arc::from(vec![255; 1280 * 720 * 4]),
                position,
                mode,
            });
            Ok(())
        })
    };
    let mut session = Session {
        demand: PreviewDemand::default(),
        expanded: 0,
        source: "clip.mp4".to_owned().into(),
        fetcher: MediaFetcher::new("video", |_| unreachable!("frames are supplied locally")),
        assets,
        wake: Arc::clone(&wake),
        audio: editor_audio::Player::new(),
        decode,
        speaker: SpeakerState::default(),
        playback: Playback::Loading(frame_job(Mode::Poster, Duration::ZERO), Poster::default()),
    };
    wait_for("video poster", LIVENESS, || session.drain().then_some(()));
    let Playback::Ready(poster) = &mut session.playback else {
        panic!("the poster could not be displayed");
    };
    let previous = poster.surface.image();
    let target = Duration::from_secs(1);
    poster.transport = Transport::Seeking(frame_job(Mode::Seek, target));
    wait_for("seek frame", LIVENESS, || session.drain().then_some(()));
    let Playback::Ready(frame) = &session.playback else {
        panic!("the replacement frame could not be displayed");
    };
    assert_eq!(frame.surface.image().id(), previous.id());
    assert_eq!(frame.position, target);
    assert!(matches!(frame.transport, Transport::Paused));
    session.expanded = 1;
    assert!(!session.update_demand());
    session.expanded = 0;
    assert!(session.update_demand());
    let Playback::Dormant(poster) = session.playback else {
        panic!("the paused video releases its surface")
    };
    assert_eq!(poster.position, target);
    assert_eq!(poster.aspect, clip.aspect());
    assert!(matches!(still.status(), aqua::ImageStatus::Ready { .. }));
}

#[test]
fn a_busy_window_catches_up_and_keeps_the_last_frame_when_playback_ends() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let clip = Arc::new(Clip {
        input: decoder::Input::new(tempfile::NamedTempFile::new().unwrap()).unwrap(),
        audio: None,
        width: 1,
        height: 1,
        duration: None,
    });
    let wakes = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&wakes);
    let frames = Frames {
        pending: Mutex::default(),
        wake: Arc::new(move || {
            count.fetch_add(1, Ordering::Relaxed);
        }),
    };
    let show = |value| {
        frames.show(DecodedFrame {
            clip: Arc::clone(&clip),
            data: Arc::from([value; 4]),
            position: Duration::from_millis(u64::from(value)),
            mode: Mode::Play,
        });
    };
    show(1);
    show(2);
    show(3);
    let Pending::Frame(current) = frames.take() else {
        panic!("the window missed an available frame")
    };
    assert_eq!(current.data.as_ref(), &[3; 4]);
    assert_eq!(current.position, Duration::from_millis(3));
    assert_eq!(wakes.load(Ordering::Relaxed), 1);
    show(4);
    show(5);
    frames.finish();
    let Pending::Ended(Some(last)) = frames.take() else {
        panic!("playback ended without showing the final frame")
    };
    assert_eq!(last.data.as_ref(), &[5; 4]);
    assert_eq!(wakes.load(Ordering::Relaxed), 2);
    assert!(matches!(frames.take(), Pending::Empty));
}

fn video_with_previews(duration: Duration, wake: aqua::mailbox::Wake) -> Video {
    let assets = ImageAssets::default();
    let clip = Arc::new(Clip {
        input: decoder::Input::new(tempfile::NamedTempFile::new().unwrap()).unwrap(),
        audio: None,
        width: 2,
        height: 1,
        duration: Some(duration),
    });
    let image = DecodedImage::from_rgba(2, 1, vec![255; 8]).unwrap();
    let frame = Frame {
        clip,
        surface: assets.video_surface(image).unwrap(),
        position: Duration::from_secs(3),
        transport: Transport::Paused,
    };
    let session = Session {
        demand: PreviewDemand::default(),
        expanded: 0,
        source: "clip.mp4".to_owned().into(),
        fetcher: MediaFetcher::new("video", |_| unreachable!("frames are supplied locally")),
        assets,
        wake,
        audio: editor_audio::Player::new(),
        decode: |clip, wake, position, mode| {
            let job = Job::new(wake, |_| std::future::pending());
            job.updates.show(DecodedFrame {
                clip: Arc::clone(clip),
                data: Arc::from([255; 8]),
                position,
                mode,
            });
            job
        },
        speaker: SpeakerState::default(),
        playback: Playback::Ready(frame),
    };
    Video {
        key: "recording".to_owned(),
        name: "Clip".to_owned(),
        session: Rc::new(RefCell::new(session)),
        active: Rc::default(),
        invalidate: Rc::new(|| {}),
    }
}

#[test]
#[ignore = "requires FFmpeg, FFprobe and an audio output device"]
fn a_seek_into_the_sound_after_the_last_picture_starts_at_the_playhead() {
    let file = tempfile::NamedTempFile::new().unwrap();
    let status = std::process::Command::new("ffmpeg")
        .args([
            "-nostdin",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "color=black:s=16x16:r=2:d=1",
            "-f",
            "lavfi",
            "-i",
            "anullsrc=r=24000:cl=mono:d=2.4",
            "-c:v",
            "mpeg4",
            "-c:a",
            "aac",
            "-threads",
            "1",
            "-f",
            "mp4",
        ])
        .arg(file.path())
        .status()
        .unwrap();
    assert!(status.success());
    let bytes: Arc<[u8]> = std::fs::read(file.path()).unwrap().into();
    let mut session = Session {
        demand: PreviewDemand::default(),
        expanded: 0,
        source: "clip.mp4".to_owned().into(),
        fetcher: MediaFetcher::new("video", move |_| {
            let data = Arc::clone(&bytes);
            Box::pin(async move { Ok(data) })
        })
        .owned_by(&[1], 1),
        assets: ImageAssets::default(),
        wake: Arc::new(|| {}),
        audio: editor_audio::Player::new(),
        decode,
        speaker: SpeakerState::default(),
        playback: Playback::Dormant(Poster::default()),
    };
    let next = |session: &mut Session| {
        wait_for("the next frame", LIVENESS, || session.drain().then_some(()));
    };
    session.load(Poster::default());
    next(&mut session);
    let start = Duration::from_millis(1_500);
    session.scrub(Seek::Commit(start));
    next(&mut session);
    session.toggle();
    next(&mut session);
    let snapshot = wait_for("video sound to start", LIVENESS, || {
        let snapshot = session.audio.snapshot();
        (snapshot.state != PlaybackState::Loading).then_some(snapshot)
    });
    assert_eq!(snapshot.state, PlaybackState::Playing);
    assert!(
        snapshot.position >= start,
        "the sound restarted from {:?}",
        snapshot.position
    );
    session.scrub(Seek::Commit(Duration::from_millis(500)));
    next(&mut session);
    let earlier = session.audio.snapshot();
    session.toggle();
    assert_eq!(earlier.state, PlaybackState::Playing);
    assert!(earlier.position < Duration::from_secs(1));
    assert_eq!(earlier.track, snapshot.track);
}

#[test]
fn video_scrubbing_tracks_the_pointer_through_redraws_and_delayed_previews() {
    use aqua_core::{InputEvent, Point, PointerButton, PointerEvent, PointerKind, Role};
    use std::sync::atomic::{AtomicUsize, Ordering};

    let requests = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&requests);
    let video = video_with_previews(
        Duration::from_secs(20),
        Arc::new(move || {
            count.fetch_add(1, Ordering::Relaxed);
        }),
    );
    let render = || video.expanded(&ArtisanTheme::resolved(), 480.0, 240.0, Rc::new(|| {}));
    let mut app = aqua::UiApp::new(aqua_text::SharedFonts::new(), aqua_text::SharedRuns::new());
    app.mount(|_| render()).unwrap();
    app.set_viewport(480.0, 240.0, 1.25);
    app.build_frame().unwrap();
    let slider = |app: &aqua::UiApp| {
        app.tree()
            .emit_semantics()
            .into_iter()
            .find(|n| n.role == Role::Slider && n.label == "Seek Clip")
            .unwrap()
    };
    let bar = slider(&app).bounds.unwrap();
    let pointer = |x, y, buttons| PointerEvent {
        detail: aqua_core::PointerDetail::NOT_REPORTED,
        contact: 7,
        kind: PointerKind::Touch,
        position: Point::new(x, y),
        buttons,
    };
    let refresh = |app: &mut aqua::UiApp| {
        app.refresh(vec![render()]).unwrap();
        app.build_frame().unwrap();
        Duration::from_secs_f64(slider(app).numeric_range.unwrap().value)
    };
    let press = InputEvent::PointerDown(
        pointer(bar.center().x, bar.center().y, 1),
        PointerButton::Primary,
    );
    app.handle_input(&press);
    assert!(!video.session.borrow_mut().update_demand());
    assert_eq!(refresh(&mut app), Duration::from_secs(10));
    for (x, expected) in [(bar.x - 3.0, 0), (bar.right() + 5.0, 20)] {
        app.handle_input(&InputEvent::PointerMove(pointer(x, bar.y - 40.0, 1)));
        assert_eq!(refresh(&mut app), Duration::from_secs(expected));
    }
    assert_eq!(
        requests.load(Ordering::Relaxed),
        1,
        "only one preview may be decoding"
    );
    assert!(video.refresh());
    assert_eq!(
        refresh(&mut app),
        Duration::from_secs(20),
        "a late preview must not move the playhead back"
    );
    assert_eq!(
        requests.load(Ordering::Relaxed),
        2,
        "the next preview skips intermediate positions"
    );
    app.handle_input(&InputEvent::PointerCancel { contact: 7 });
    assert_eq!(refresh(&mut app), Duration::from_secs(3));
    assert!(video.refresh());
    app.handle_input(&press);
    refresh(&mut app);
    app.handle_input(&InputEvent::PointerUp(
        pointer(bar.center().x, bar.y - 50.0, 0),
        PointerButton::Primary,
    ));
    assert!(video.refresh());
    app.handle_input(&InputEvent::PointerMove(pointer(bar.x, bar.center().y, 1)));
    assert_eq!(refresh(&mut app), Duration::from_secs(10));
    assert!(
        app.tree()
            .emit_semantics()
            .iter()
            .any(|n| n.label == "Play Clip")
    );
    video.toggle();
    refresh(&mut app);
    app.handle_input(&press);
    refresh(&mut app);
    app.handle_input(&InputEvent::PointerUp(
        pointer(bar.x - 8.0, bar.y - 50.0, 0),
        PointerButton::Primary,
    ));
    assert_eq!(refresh(&mut app), Duration::ZERO);
    assert!(
        app.tree()
            .emit_semantics()
            .iter()
            .any(|n| n.label == "Pause Clip")
    );
}

#[test]
fn seeking_to_the_end_shows_the_full_length_and_play_restarts_the_video() {
    use aqua_core::{InputEvent, Key, KeyEvent, Modifiers, NamedKey, Role};

    let video = video_with_previews(Duration::from_millis(4_250), Arc::new(|| {}));
    let render = || video.expanded(&ArtisanTheme::resolved(), 480.0, 240.0, Rc::new(|| {}));
    let mut app = aqua::UiApp::new(aqua_text::SharedFonts::new(), aqua_text::SharedRuns::new());
    app.mount(|_| render()).unwrap();
    app.set_viewport(480.0, 240.0, 1.25);
    app.build_frame().unwrap();
    let position = |app: &mut aqua::UiApp| {
        app.refresh(vec![render()]).unwrap();
        app.build_frame().unwrap();
        app.tree()
            .emit_semantics()
            .into_iter()
            .find(|n| n.role == Role::Slider && n.label == "Seek Clip")
            .unwrap()
            .numeric_range
            .unwrap()
            .value
    };
    assert!(app.focus_key("recording-preview-timeline"));
    let end = KeyEvent {
        key: Key::Named(NamedKey::End),
        modifiers: Modifiers::default(),
        repeat: false,
    };
    app.handle_input(&InputEvent::KeyDown(end));
    app.handle_input(&InputEvent::KeyUp(end));
    assert!(video.refresh());
    assert_eq!(position(&mut app), 4.25);
    assert!(
        app.tree()
            .emit_semantics()
            .iter()
            .any(|n| n.label == "0:05")
    );
    video.toggle();
    assert_eq!(position(&mut app), 0.0);
    assert!(
        app.tree()
            .emit_semantics()
            .iter()
            .any(|n| n.label == "Pause Clip")
    );
}
