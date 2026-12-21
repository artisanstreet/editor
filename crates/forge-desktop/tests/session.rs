use super::{Backend, Sessions};
use artisan_api::{
    DeviceId,
    desktop::{Failure, Frame, Keyboard, Poll, Quality, Reply, Request},
};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::time::advance;

struct Monitor {
    released: Arc<AtomicBool>,
    source: Source,
}

enum Source {
    Ready,
    Stalled,
}

impl Backend for Monitor {
    fn open(_owner: &DeviceId) -> Result<Self, Failure> {
        Ok(Self {
            released: Arc::default(),
            source: Source::Ready,
        })
    }

    async fn exchange(&mut self, _owner: &DeviceId, _poll: Poll) -> Result<Reply, Failure> {
        match self.source {
            Source::Ready => Ok(Reply::Frame(Frame {
                width: 256,
                height: 128,
                clipboard: None,
                copies: Vec::new(),
                tiles: Vec::new(),
            })),
            Source::Stalled => std::future::pending().await,
        }
    }

    async fn stop(self, _owner: &DeviceId) {
        self.released.store(true, Ordering::Release);
    }
}

async fn open(sessions: &'static Sessions<Monitor>, owner: &DeviceId) -> (String, Arc<AtomicBool>) {
    let Ok(Reply::Opened(id)) = sessions.serve(owner, Request::Open).await else {
        panic!("expected a desktop session")
    };
    let guard = sessions.0.lock().await;
    let session = guard.as_ref().expect("session was opened");
    (id, Arc::clone(&session.backend.released))
}

fn update(session: &str, sequence: u64) -> Request {
    Request::Update {
        session: session.to_owned(),
        sequence,
        poll: Poll {
            capture: true,
            keyboard: Keyboard::default(),
            quality: Quality::default(),
            mbps: None,
            events: vec![],
        },
    }
}

#[tokio::test(start_paused = true)]
async fn a_second_device_and_replayed_updates_cannot_control_or_displace_the_viewer() {
    static SESSIONS: Sessions<Monitor> = Sessions::new();
    let owner = DeviceId::new();
    let other = DeviceId::new();
    let (session, released) = open(&SESSIONS, &owner).await;
    let close = || Request::Close {
        session: session.clone(),
    };
    assert!(matches!(
        SESSIONS.serve(&other, Request::Open).await,
        Err(Failure::Busy)
    ));
    assert!(matches!(
        SESSIONS.serve(&other, update(&session, 0)).await,
        Err(Failure::Expired)
    ));
    assert!(matches!(
        SESSIONS.serve(&other, close()).await,
        Err(Failure::Expired)
    ));
    assert!(matches!(
        SESSIONS.serve(&owner, update("old", 0)).await,
        Err(Failure::Expired)
    ));
    assert!(matches!(
        SESSIONS.serve(&owner, update(&session, 0)).await,
        Ok(Reply::Frame(_))
    ));
    assert!(matches!(
        SESSIONS.serve(&owner, update(&session, 0)).await,
        Err(Failure::Expired)
    ));
    assert!(matches!(
        SESSIONS.serve(&owner, update(&session, 2)).await,
        Err(Failure::Expired)
    ));
    assert!(matches!(
        SESSIONS.serve(&owner, update(&session, 1)).await,
        Ok(Reply::Frame(_))
    ));
    assert!(!released.load(Ordering::Acquire));
    assert!(matches!(
        SESSIONS.serve(&owner, close()).await,
        Ok(Reply::Closed)
    ));
    assert!(released.load(Ordering::Acquire));
    let (next, _) = open(&SESSIONS, &other).await;
    assert_ne!(next, session);
    assert!(matches!(
        SESSIONS.serve(&owner, close()).await,
        Err(Failure::Expired)
    ));
}

#[tokio::test(start_paused = true)]
async fn only_a_successful_poll_delays_the_automatic_release_of_held_input() {
    static SESSIONS: Sessions<Monitor> = Sessions::new();
    let owner = DeviceId::new();
    let (session, released) = open(&SESSIONS, &owner).await;
    tokio::task::yield_now().await;
    advance(Duration::from_secs(10)).await;
    assert!(matches!(
        SESSIONS.serve(&owner, update(&session, 0)).await,
        Ok(Reply::Frame(_))
    ));
    advance(Duration::from_secs(10)).await;
    tokio::task::yield_now().await;
    assert!(!released.load(Ordering::Acquire));
    assert!(matches!(
        SESSIONS.serve(&owner, update(&session, 0)).await,
        Err(Failure::Expired)
    ));
    advance(Duration::from_secs(6)).await;
    tokio::task::yield_now().await;
    assert!(released.load(Ordering::Acquire));
    assert!(matches!(
        SESSIONS.serve(&owner, update(&session, 1)).await,
        Err(Failure::Expired)
    ));
}

#[tokio::test(start_paused = true)]
async fn a_stalled_capture_releases_input_before_the_next_session_opens() {
    static SESSIONS: Sessions<Monitor> = Sessions::new();
    let owner = DeviceId::new();
    let (session, released) = open(&SESSIONS, &owner).await;
    SESSIONS
        .0
        .lock()
        .await
        .as_mut()
        .expect("opened session")
        .backend
        .source = Source::Stalled;
    assert!(matches!(
        SESSIONS.serve(&owner, update(&session, 0)).await,
        Err(Failure::Capture)
    ));
    assert!(released.load(Ordering::Acquire));
    let (next, _) = open(&SESSIONS, &DeviceId::new()).await;
    assert_ne!(next, session);
}
