use artisan_api::{Envelope, Event};
use axum::body::Body;
use axum::http::StatusCode;
use axum::response::Response;
use editor_core::connection::{self, ConnectionStatus, Deadlines, SessionError, Update};
use std::convert::Infallible;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use test_support::editor::forge::TlsServer;
use test_support::http::{StreamEnd, event_stream};
use test_support::wait::within;

async fn state() -> axum::Json<serde_json::Value> {
    axum::Json(serde_json::json!({
        "head": 0,
        "forge_version": "test",
        "protocol": artisan_api::PROTOCOL_VERSION,
        "projects": [],
        "threads": [],
        "runs": [],
        "settings": {},
        "engines": [],
    }))
}

fn hello() -> String {
    let envelope = Envelope {
        seq: None,
        live_revision: 0,
        edits: None,
        event: Event::Hello {
            head: 0,
            protocol: artisan_api::PROTOCOL_VERSION,
            forge_version: "test".into(),
            heartbeat_ms: None,
        },
    };
    serde_json::to_string(&envelope).expect("encode Hello")
}

async fn hello_then_silence() -> Response {
    event_stream([hello()], StreamEnd::Hang)
}

fn announcing_hello(heartbeat_ms: u64) -> String {
    let envelope = Envelope {
        seq: None,
        live_revision: 0,
        edits: None,
        event: Event::Hello {
            head: 0,
            protocol: artisan_api::PROTOCOL_VERSION,
            forge_version: "test".into(),
            heartbeat_ms: Some(heartbeat_ms),
        },
    };
    serde_json::to_string(&envelope).expect("encode Hello")
}

async fn announced_hello_then_silence() -> Response {
    event_stream([announcing_hello(5_000)], StreamEnd::Hang)
}

async fn zero_heartbeat_then_silence() -> Response {
    event_stream([announcing_hello(0)], StreamEnd::Hang)
}

async fn hello_then_close() -> Response {
    event_stream([hello()], StreamEnd::Close)
}

async fn refusal_that_never_finishes() -> Response {
    Response::builder()
        .status(StatusCode::SERVICE_UNAVAILABLE)
        .body(Body::from_stream(futures::stream::pending::<
            Result<String, Infallible>,
        >()))
        .expect("build the refusal")
}

struct Follower {
    updates: tokio::sync::mpsc::Receiver<Update>,
    retry: Arc<tokio::sync::Notify>,
    _server: TlsServer,
    observe: tokio::sync::watch::Sender<Option<artisan_api::ThreadId>>,
    task: tokio::task::JoinHandle<()>,
}

impl Follower {
    async fn start(router: axum::Router, deadlines: Deadlines) -> Self {
        let server = TlsServer::serve(router.route("/state", axum::routing::get(state))).await;
        let (sender, updates) = tokio::sync::mpsc::channel(64);
        let (observe, observed) = tokio::sync::watch::channel(None);
        let retry = Arc::new(tokio::sync::Notify::new());
        let task = tokio::spawn(connection::run(
            server.client(),
            sender,
            Arc::clone(&retry),
            observed,
            deadlines,
        ));
        Self {
            updates,
            retry,
            _server: server,
            observe,
            task,
        }
    }

    async fn status(&mut self) -> ConnectionStatus {
        loop {
            match self
                .updates
                .recv()
                .await
                .expect("the connection keeps running")
            {
                Update::Status(status) => return status,
                Update::State(_)
                | Update::Sidebar(_)
                | Update::Resume(_)
                | Update::Notifications(_)
                | Update::Event(..) => {}
            }
        }
    }

    async fn offline(&mut self) -> (u32, editor_core::Problem) {
        loop {
            if let ConnectionStatus::Offline {
                attempt, reason, ..
            } = self.status().await
            {
                return (attempt, reason);
            }
        }
    }
}

impl Drop for Follower {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn current_thread<T>(limit: Duration, test: impl Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("build a current-thread runtime")
        .block_on(within("the connection scenario", limit, test))
}

#[test]
fn a_stream_that_stops_sending_heartbeats_goes_offline() {
    current_thread(Duration::from_secs(600), async {
        let mut follower = Follower::start(
            axum::Router::new().route("/events", axum::routing::get(hello_then_silence)),
            Deadlines::FORGE,
        )
        .await;
        while follower.status().await != ConnectionStatus::Live {}
        let (_, reason) = test_support::clock::paused(follower.offline()).await;
        assert!(
            reason
                .detail()
                .is_some_and(|detail| detail.contains("heartbeat")),
            "the reason names the silence: {reason:?}"
        );
    });
}

#[test]
fn a_forge_that_announces_its_heartbeat_is_called_silent_after_two_missed_beats() {
    current_thread(Duration::from_secs(600), async {
        let mut follower = Follower::start(
            axum::Router::new().route("/events", axum::routing::get(announced_hello_then_silence)),
            Deadlines::FORGE,
        )
        .await;
        while follower.status().await != ConnectionStatus::Live {}
        let started = tokio::time::Instant::now();
        let (_, reason) = test_support::clock::paused(follower.offline()).await;
        let waited = started.elapsed();
        assert!(
            reason
                .detail()
                .is_some_and(|detail| detail.contains("for 15 seconds")),
            "a 5 s heartbeat is called silent after 15 s, not the unannounced 45 s: {reason:?}"
        );
        assert!(
            waited < Deadlines::FORGE.unannounced_silence,
            "the announced cutoff ends the wait early: {waited:?}"
        );
    });
}

#[test]
fn a_forge_announcing_a_zero_heartbeat_keeps_the_unannounced_cutoff() {
    current_thread(Duration::from_secs(600), async {
        let mut follower = Follower::start(
            axum::Router::new().route("/events", axum::routing::get(zero_heartbeat_then_silence)),
            Deadlines::FORGE,
        )
        .await;
        while follower.status().await != ConnectionStatus::Live {}
        let started = tokio::time::Instant::now();
        let (_, reason) = test_support::clock::paused(follower.offline()).await;
        assert!(
            started.elapsed() >= Deadlines::FORGE.unannounced_silence,
            "a zero heartbeat doesn't shorten the wait: {reason:?}"
        );
    });
}

#[test]
fn a_stream_that_keeps_closing_backs_off_further_each_time() {
    current_thread(Duration::from_secs(20), async {
        let mut follower = Follower::start(
            axum::Router::new().route("/events", axum::routing::get(hello_then_close)),
            Deadlines::FORGE,
        )
        .await;
        let mut attempts = Vec::new();
        for _ in 0..3 {
            attempts.push(follower.offline().await.0);
            follower.retry.notify_one();
        }
        assert_eq!(attempts, [1, 2, 3]);
    });
}

#[test]
fn a_refusal_whose_body_never_arrives_still_goes_offline() {
    current_thread(Duration::from_secs(20), async {
        let mut follower = Follower::start(
            axum::Router::new().route("/events", axum::routing::get(refusal_that_never_finishes)),
            Deadlines {
                open: Duration::from_millis(300),
                ..Deadlines::FORGE
            },
        )
        .await;
        let (_, reason) = follower.offline().await;
        assert!(
            reason
                .detail()
                .is_some_and(|detail| detail.contains("did not open")),
            "the reason names the opening deadline: {reason:?}"
        );
    });
}

#[test]
fn an_event_larger_than_the_frame_limit_is_refused_instead_of_waiting_forever() {
    assert!(matches!(
        connection::admission_bytes(20 * 1024 * 1024),
        Err(SessionError::FrameTooLarge { .. })
    ));
    assert!(matches!(connection::admission_bytes(1024), Ok(1024)));
}

#[test]
fn only_a_connection_that_was_lost_reports_reconnecting() {
    current_thread(Duration::from_secs(20), async {
        let mut follower = Follower::start(
            axum::Router::new().route("/events", axum::routing::get(hello_then_close)),
            Deadlines::FORGE,
        )
        .await;
        assert_eq!(follower.status().await, ConnectionStatus::Connecting);
        assert_eq!(follower.status().await, ConnectionStatus::Live);
        assert_eq!(follower.offline().await.0, 1);
        follower.retry.notify_one();
        assert_eq!(
            follower.status().await,
            ConnectionStatus::Reconnecting { attempt: 1 },
            "a dropped stream reconnects as a reconnection"
        );
    });
}

#[test]
fn opening_another_thread_after_a_recovered_drop_does_not_report_a_lost_connection() {
    current_thread(Duration::from_secs(20), async {
        let opened = Arc::new(AtomicUsize::new(0));
        let mut follower = Follower::start(
            axum::Router::new().route(
                "/events",
                axum::routing::get(move || {
                    let first = opened.fetch_add(1, Ordering::SeqCst) == 0;
                    async move {
                        if first {
                            hello_then_close().await
                        } else {
                            hello_then_silence().await
                        }
                    }
                }),
            ),
            Deadlines::FORGE,
        )
        .await;
        assert_eq!(follower.status().await, ConnectionStatus::Connecting);
        assert_eq!(follower.status().await, ConnectionStatus::Live);
        assert_eq!(follower.offline().await.0, 1);
        follower.retry.notify_one();
        assert_eq!(
            follower.status().await,
            ConnectionStatus::Reconnecting { attempt: 1 }
        );
        assert_eq!(follower.status().await, ConnectionStatus::Live);
        follower
            .observe
            .send(Some(artisan_api::ThreadId::from("thread-b")))
            .expect("the connection observes the thread");
        assert_eq!(
            follower.status().await,
            ConnectionStatus::Live,
            "following another thread on a healthy stream is not a reconnection"
        );
    });
}

async fn hello_then_unsequenced_setting() -> Response {
    let setting = Envelope {
        seq: None,
        live_revision: 0,
        edits: None,
        event: Event::Setting {
            key: "suggestions".into(),
            value: serde_json::json!(false),
        },
    };
    event_stream(
        [
            hello(),
            serde_json::to_string(&setting).expect("encode the setting"),
        ],
        StreamEnd::Hang,
    )
}

#[test]
fn a_setting_streamed_without_its_revision_is_refused_and_resnapshots() {
    current_thread(Duration::from_secs(20), async {
        let mut follower = Follower::start(
            axum::Router::new().route(
                "/events",
                axum::routing::get(hello_then_unsequenced_setting),
            ),
            Deadlines::FORGE,
        )
        .await;
        let reason = loop {
            match follower
                .updates
                .recv()
                .await
                .expect("the connection keeps running")
            {
                Update::Event(envelope, _) => assert!(
                    !matches!(envelope.event, Event::Setting { .. }),
                    "an unsequenced setting never reaches the host"
                ),
                Update::Status(ConnectionStatus::Offline { reason, .. }) => break reason,
                Update::Status(_)
                | Update::State(_)
                | Update::Sidebar(_)
                | Update::Resume(_)
                | Update::Notifications(_) => {}
            }
        };
        assert!(
            reason
                .detail()
                .is_some_and(|detail| detail.contains("setting suggestions without its revision")),
            "the reason names the setting: {reason:?}"
        );
        follower.retry.notify_one();
        let resnapshot = loop {
            match follower
                .updates
                .recv()
                .await
                .expect("the connection keeps running")
            {
                Update::State(_) => break true,
                Update::Status(ConnectionStatus::Offline { .. }) => break false,
                Update::Status(_)
                | Update::Sidebar(_)
                | Update::Resume(_)
                | Update::Notifications(_)
                | Update::Event(..) => {}
            }
        };
        assert!(
            resnapshot,
            "the next connection starts from a fresh snapshot"
        );
    });
}

async fn never_answers() -> Response {
    std::future::pending().await
}

#[test]
fn a_forge_that_accepts_connections_but_never_answers_is_not_called_stopped() {
    current_thread(Duration::from_secs(20), async {
        let mut follower = Follower::start(
            axum::Router::new().route("/events", axum::routing::get(never_answers)),
            Deadlines {
                open: Duration::from_millis(300),
                ..Deadlines::FORGE
            },
        )
        .await;
        let fault = loop {
            if let ConnectionStatus::Offline { fault, .. } = follower.status().await {
                break fault;
            }
        };
        assert_eq!(
            fault,
            Some(editor_core::client::ForgeFault::Unresponsive),
            "a Forge that is listening but silent must not be reported as stopped"
        );
    });
}

#[test]
fn only_ordinary_drops_redial_on_the_short_backoff() {
    use artisan_account::relay_client::{HELD_REDIAL, RelayClose};
    let ordinary = connection::redial_wait(1, None).expect("an ordinary drop is redialed");
    assert!(ordinary <= Duration::from_secs(1), "{ordinary:?}");
    for close in [
        RelayClose::Unauthenticated,
        RelayClose::SendFailed,
        RelayClose::RoomFull,
        RelayClose::Other { code: 1001 },
    ] {
        assert_eq!(
            connection::redial_wait(1, Some(close)),
            Some(ordinary),
            "{close:?}"
        );
    }
    for close in [RelayClose::Revoked, RelayClose::Forbidden] {
        for attempt in [1, 4, 40] {
            assert_eq!(
                connection::redial_wait(attempt, Some(close)),
                None,
                "{close:?}"
            );
        }
    }
    for close in [
        RelayClose::OverQuota,
        RelayClose::Replaced,
        RelayClose::Protocol,
    ] {
        for attempt in [1, 4, 40] {
            assert_eq!(
                connection::redial_wait(attempt, Some(close)),
                Some(HELD_REDIAL),
                "{close:?}"
            );
        }
    }
}

#[test]
fn a_second_computer_only_sends_details_when_its_sidebar_or_thread_is_visible() {
    use editor_core::{HostConfig, Screen, runtime::runtime};
    use test_support::editor::core::{connect, remote_host, test_core};
    use test_support::wait::wait_until;
    let directory = tempfile::tempdir().unwrap();
    let mut core = test_core(directory.path());
    let first = runtime().block_on(TlsServer::serve(
        axum::Router::new()
            .route("/state", axum::routing::get(state))
            .route("/events", axum::routing::get(hello_then_silence)),
    ));
    let config = |name, server: &TlsServer| HostConfig {
        address: server.address().into(),
        fingerprint: server.fingerprint().into(),
        ..remote_host(name)
    };
    let one = config("one", &first);
    connect(&mut core, &one);
    core.navigate(Screen::NewThread {
        host: one.id,
        project: None,
    });
    let (tx, requests) = std::sync::mpsc::channel();
    let state_queries = tx.clone();
    let second = runtime().block_on(TlsServer::serve(
        axum::Router::new()
            .route(
                "/state",
                axum::routing::get(move |uri: axum::http::Uri| async move {
                    state_queries.send(uri).unwrap();
                    state().await
                }),
            )
            .route(
                "/events",
                axum::routing::get(move |uri: axum::http::Uri| async move {
                    tx.send(uri).unwrap();
                    let mut response = hello_then_silence().await;
                    response
                        .headers_mut()
                        .insert("x-artisan-event-views", "1".parse().unwrap());
                    response
                }),
            ),
    ));
    let two = config("two", &second);
    connect(&mut core, &two);
    let next = || {
        requests
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .path_and_query()
            .unwrap()
            .to_string()
    };
    let idle = next();
    assert!(
        idle.starts_with("/events?") && idle.contains("view=activity"),
        "first request was {idle}"
    );
    wait_until(
        "the idle machine becomes available",
        Duration::from_secs(5),
        || {
            core.drain_with(|_, _| {});
            core.machine_live("two")
        },
    );
    core.set_sidebar_visible(true);
    assert!(next().starts_with("/state?compact=true&view=sidebar"));
    let expanded = next();
    assert!(expanded.starts_with("/events?") && expanded.contains("view=sidebar"));
    core.set_sidebar_visible(false);
    assert!(next().contains("view=activity"));
    core.set_sidebar_visible(true);
    assert!(next().starts_with("/events?since=0&summary=true&deltas=true&view=sidebar"));
    let thread = artisan_api::ThreadId("a&b".into());
    core.host_mut(&two.id)
        .unwrap()
        .observe_thread(Some(thread.clone()));
    core.navigate(Screen::Thread {
        host: two.id,
        thread,
    });
    let promoted = next();
    assert!(
        promoted.starts_with("/state?compact=true&desktop_approval=true"),
        "promotion sent {promoted}"
    );
    let active = next();
    assert!(active.contains("thread=a%26b") && !active.contains("view=sidebar"));
}

fn replayed_change(seq: u64, alive: std::sync::mpsc::Sender<()>) -> Response<Body> {
    use futures::StreamExt as _;
    let event = serde_json::to_string(&Envelope {
        seq: Some(seq),
        live_revision: 0,
        edits: None,
        event: Event::Setting {
            key: "theme".into(),
            value: seq.into(),
        },
    })
    .expect("invariant: the synthetic setting encodes");
    let body = futures::stream::iter([Ok::<_, Infallible>(format!(
        "data: {}\n\ndata: {event}\n\n",
        hello()
    ))])
    .chain(futures::stream::once(async move {
        std::future::pending::<()>().await;
        drop(alive);
        Ok(String::new())
    }));
    let response = Response::builder()
        .header("content-type", "text/event-stream")
        .header("x-artisan-event-views", "1");
    let response = if seq == 2 {
        response.header("x-artisan-push", "1")
    } else {
        response
    };
    response
        .body(Body::from_stream(body))
        .expect("invariant: the replay has valid response headers")
}

#[test]
fn background_closes_the_stream_and_each_new_network_replays_only_missed_changes() {
    use editor_core::{HostConfig, runtime::runtime, store::Network};
    use test_support::editor::core::{connect, remote_host, test_core};
    use test_support::wait::wait_until;
    const WAIT: Duration = Duration::from_secs(5);
    let directory = tempfile::tempdir().unwrap();
    let mut core = test_core(directory.path());
    let (tx, connections) = std::sync::mpsc::channel();
    let revision = Arc::new(AtomicUsize::new(0));
    let snapshots = Arc::new(AtomicUsize::new(0));
    let calls = Arc::clone(&snapshots);
    let server = runtime().block_on(TlsServer::serve(
        axum::Router::new()
            .route(
                "/state",
                axum::routing::get(move || async move {
                    calls.fetch_add(1, Ordering::SeqCst);
                    state().await
                }),
            )
            .route(
                "/events",
                axum::routing::get(move |uri: axum::http::Uri| async move {
                    let seq = revision.fetch_add(1, Ordering::SeqCst) as u64 + 1;
                    let (alive, closed) = std::sync::mpsc::channel::<()>();
                    tx.send((uri, closed)).unwrap();
                    replayed_change(seq, alive)
                }),
            ),
    ));
    let config = HostConfig {
        address: server.address().into(),
        fingerprint: server.fingerprint().into(),
        ..remote_host("laptop")
    };
    connect(&mut core, &config);
    let advance = |core: &mut editor_core::Core, since: u64| {
        let (uri, closed) = connections.recv_timeout(WAIT).unwrap();
        assert!(
            uri.query().unwrap().starts_with(&format!("since={since}&")),
            "{uri}"
        );
        wait_until("the new stream catches up", WAIT, || {
            core.drain_with(|_, _| {});
            let host = core.host(&config.id).unwrap();
            host.is_live() && host.setting("theme") == Some(&serde_json::Value::from(since + 1))
        });
        assert_eq!(
            core.host(&config.id).unwrap().sends_notifications(),
            since == 1,
            "local alerts must resume when reconnecting to an older Forge"
        );
        closed
    };
    let closed = advance(&mut core, 0);
    assert!(core.set_network(Network::Background));
    assert!(!core.set_network(Network::Background));
    core.set_sidebar_visible(true);
    core.reconnect_now();
    assert_eq!(
        closed.recv_timeout(WAIT),
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected)
    );
    assert!(core.set_network(Network::Online(0)));
    assert!(!core.set_network(Network::Online(0)));
    let awake = advance(&mut core, 1);
    assert!(core.set_network(Network::Online(1)));
    assert!(!core.set_network(Network::Online(1)));
    let switched = advance(&mut core, 2);
    assert_eq!(
        awake.recv_timeout(WAIT),
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected)
    );
    assert!(core.set_network(Network::Offline));
    wait_until(
        "the phone stops showing the computer as connected",
        WAIT,
        || {
            core.drain_with(|_, _| {});
            !core.machine_live("laptop")
        },
    );
    assert_eq!(
        switched.recv_timeout(WAIT),
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected)
    );
    assert!(core.set_network(Network::Online(2)));
    let _live = advance(&mut core, 3);
    assert_eq!(snapshots.load(Ordering::SeqCst), 1);
}
