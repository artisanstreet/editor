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
        file: tempfile::NamedTempFile::new().unwrap(),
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
                data: vec![255; 1280 * 720 * 4],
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
        volume_drag: None,
        volume_anchor: None,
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
        file: tempfile::NamedTempFile::new().unwrap(),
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
            data: vec![value; 4],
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
    assert_eq!(current.data, [3; 4]);
    assert_eq!(current.position, Duration::from_millis(3));
    assert_eq!(wakes.load(Ordering::Relaxed), 1);
    show(4);
    show(5);
    frames.finish();
    let Pending::Ended(Some(last)) = frames.take() else {
        panic!("playback ended without showing the final frame")
    };
    assert_eq!(last.data, [5; 4]);
    assert_eq!(wakes.load(Ordering::Relaxed), 2);
    assert!(matches!(frames.take(), Pending::Empty));
}
