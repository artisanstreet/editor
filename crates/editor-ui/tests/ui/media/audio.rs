use super::*;
use crate::ui::media::source::MediaFailure;
use std::sync::mpsc;
use std::time::Duration;
use tokio::sync::oneshot;

type Reply = oneshot::Sender<Result<Arc<[u8]>, MediaLoadError>>;

const LIMIT: Duration = Duration::from_secs(10);

struct Fixture {
    assets: AudioAssets,
    fetcher: MediaFetcher,
    calls: mpsc::Receiver<Reply>,
    wake: mpsc::Receiver<()>,
}

impl Fixture {
    fn new() -> Self {
        let (calls, requests) = mpsc::channel();
        let fetcher = MediaFetcher::new("forge", move |_| {
            let (reply, receive) = oneshot::channel();
            calls.send(reply).expect("the test listens for fetches");
            Box::pin(async move {
                receive
                    .await
                    .unwrap_or(Err(MediaLoadError::Fetch(MediaFailure::Unreadable(
                        Arc::new(std::io::Error::other("unreadable")),
                    ))))
            })
        })
        .owned_by(&[7], 1);
        let assets = AudioAssets::new();
        let (wake, incoming) = mpsc::channel();
        assets
            .loads
            .wake_mailbox()
            .set_waker(Arc::new(move || match wake.send(()) {
                Ok(()) | Err(mpsc::SendError(())) => {}
            }));
        Self {
            assets,
            fetcher,
            calls: requests,
            wake: incoming,
        }
    }

    fn request(&self, src: &str) -> Option<Result<Arc<[u8]>, AudioLoadError>> {
        self.assets.request(
            Some(&self.fetcher),
            &MediaSource::from(src.to_owned()),
            "audio",
            1,
            Arc::new(|| {}),
        )
    }

    fn reply(&self, bytes: Result<Arc<[u8]>, MediaLoadError>) {
        self.calls
            .recv_timeout(LIMIT)
            .expect("the track was fetched")
            .send(bytes)
            .expect("the fetch still waits");
        self.wake
            .recv_timeout(LIMIT)
            .expect("the reply woke the view");
        assert!(self.assets.drain());
    }
}

#[test]
fn a_missing_track_says_the_file_does_not_exist() {
    let fixture = Fixture::new();
    assert!(fixture.request("tracks/intro.ogg").is_none());
    fixture.reply(Err(MediaLoadError::Fetch(MediaFailure::Missing)));
    let error = fixture
        .request("tracks/intro.ogg")
        .expect("the failure is cached")
        .expect_err("a missing file does not play");
    assert_eq!(
        error,
        AudioLoadError::Load(MediaLoadError::Fetch(MediaFailure::Missing))
    );
    assert_eq!(error.to_string(), "the file does not exist");
}

#[test]
fn an_unreachable_host_is_told_apart_from_a_missing_file() {
    let fixture = Fixture::new();
    assert!(fixture.request("tracks/outro.ogg").is_none());
    fixture.reply(Err(MediaLoadError::Fetch(MediaFailure::ForgeUnreachable(
        Arc::new(std::io::Error::other("Forge did not answer")),
    ))));
    assert_eq!(
        fixture.request("tracks/outro.ogg"),
        Some(Err(AudioLoadError::Load(MediaLoadError::Fetch(
            MediaFailure::ForgeUnreachable(Arc::new(std::io::Error::other("Forge did not answer")))
        ))))
    );
}

#[test]
fn a_remote_track_starts_loading_without_asking_forge() {
    let fixture = Fixture::new();
    let url = "https://127.0.0.1/intro.ogg";
    assert!(fixture.request(url).is_none());
    fixture.wake.recv_timeout(LIMIT).unwrap();
    assert!(fixture.assets.drain());
    assert!(matches!(
        fixture.request(url),
        Some(Err(AudioLoadError::Load(MediaLoadError::Fetch(
            MediaFailure::ServerUnreachable(_)
        ))))
    ));
    fixture.calls.try_recv().unwrap_err();
}

#[test]
fn an_embedded_track_at_the_size_limit_plays_without_pinning_it_in_the_cache() {
    use base64::Engine as _;
    let fixture = Fixture::new();
    let payload = vec![7_u8; 32 * 1024 * 1024];
    let source = MediaSource::from(format!(
        "data:audio/ogg;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(&payload)
    ));
    let request = || {
        fixture
            .assets
            .request(Some(&fixture.fetcher), &source, "audio", 1, Arc::new(|| {}))
    };
    let first = request()
        .expect("the track is embedded")
        .expect("the track plays");
    let second = request()
        .expect("the track is available")
        .expect("the track plays");
    assert!(Arc::ptr_eq(&first, &second));
    assert_eq!(&*first, payload);
    let held = Arc::downgrade(&first);
    drop(first);
    drop(second);
    drop(source);
    assert!(held.upgrade().is_none());
}

#[test]
fn a_large_recording_is_reused_until_its_view_leaves() {
    let fixture = Fixture::new();
    let path = "recording.wav";
    let lease = fixture.assets.lease(Some(&fixture.fetcher), 1);
    assert!(fixture.request(path).is_none());
    let recording: Arc<[u8]> = vec![7; 20 * 1024 * 1024].into();
    fixture.reply(Ok(Arc::clone(&recording)));
    for _ in 0..3 {
        let bytes = fixture.request(path).unwrap().unwrap();
        assert!(Arc::ptr_eq(&bytes, &recording));
    }
    drop(lease);
    assert_eq!(Arc::strong_count(&recording), 1);
    assert!(fixture.request(path).is_none());
    fixture.reply(Err(MediaLoadError::Fetch(MediaFailure::Missing)));
}
