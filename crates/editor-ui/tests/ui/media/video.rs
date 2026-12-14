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
            sender
                .offer(Update::Frame {
                    clip,
                    data: vec![255; 1280 * 720 * 4],
                    position,
                    mode,
                })
                .await;
            Ok(())
        })
    };
    let mut session = Session {
        source: "clip.mp4".to_owned().into(),
        fetcher: MediaFetcher::new("video", |_| unreachable!("frames are supplied locally")),
        assets,
        wake: Arc::clone(&wake),
        audio: editor_audio::Player::new(),
        volume_drag: None,
        volume_anchor: None,
        playback: Playback::Loading(frame_job(Mode::Poster, Duration::ZERO)),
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
    assert!(matches!(still.status(), aqua::ImageStatus::Ready { .. }));
}
