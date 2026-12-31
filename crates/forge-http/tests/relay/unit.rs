use super::*;
use crate::events::EnvelopeSink as _;
use artisan_account::NoiseChannel;

pub(crate) const ACCOUNT: &str = "acct_00000000000000000000000000";
pub(crate) const MACHINE: &str = "mch_11111111111111111111111111";

pub(super) fn ctx(channel: u16) -> ChannelCtx {
    ChannelCtx {
        account: ACCOUNT.into(),
        machine: MACHINE.into(),
        channel: channel.to_string(),
    }
}

fn channel_one() -> ChannelId {
    ChannelId::new(1).unwrap()
}

#[tokio::test]
async fn a_channel_runs_a_bounded_number_of_requests_and_closing_it_cancels_them() {
    let mut channels = HashMap::from([(
        channel_one(),
        Channel {
            instance: 1,
            noise: NoiseChannel::responder(&[0x12_u8; 32], None, ctx(1)).unwrap(),
            client: Client::Verified {
                remote_desktop: crate::core::RemoteDesktop::Excluded,
                account: ACCOUNT.into(),
            },
            stream: None,
            stream_encoder: None,
            requests: tokio::task::JoinSet::new(),
        },
    )]);
    let channel = channels.get_mut(&channel_one()).unwrap();
    let mut waiting = Vec::new();
    for _ in 0..CHANNEL_REQUESTS {
        let (held, gone) = tokio::sync::oneshot::channel::<()>();
        assert!(start_request(channel, async move {
            let _held = held;
            std::future::pending::<()>().await;
        }));
        waiting.push(gone);
    }
    assert!(!start_request(channel, async {}));
    channels.remove(&channel_one());
    for gone in waiting {
        tokio::time::timeout(std::time::Duration::from_secs(5), gone)
            .await
            .expect("closing the channel cancels its requests")
            .unwrap_err();
    }
}

#[tokio::test]
async fn a_tunneled_stream_nobody_reads_holds_at_most_the_connection_budget() {
    let (tx, mut rx) = tokio::sync::mpsc::channel(256);
    let outbound = Outbound {
        tx,
        budget: Arc::new(tokio::sync::Semaphore::new(QUEUED_BYTES)),
    };
    let sink = TunnelSink {
        generation: 1,
        channel: channel_one(),
        outbound: outbound.clone(),
    };
    let envelope = artisan_api::Envelope {
        seq: None,
        live_revision: 0,
        edits: None,
        event: artisan_api::Event::Suggestion {
            thread_id: artisan_api::ThreadId("thread".into()),
            text: Some("x".repeat(512 * 1024)),
        },
    };
    let send = || sink.send(envelope.clone().into());
    test_support::wait::within(
        "the stream to fill the byte budget",
        test_support::wait::LIVENESS,
        async {
            send().await.expect("queue the first frame");
            let frame_bytes = QUEUED_BYTES
                .checked_sub(outbound.budget.available_permits())
                .expect("the byte budget cannot grow");
            assert!(
                frame_bytes >= 512 * 1024,
                "the event must charge for its payload"
            );
            let capacity = QUEUED_BYTES / frame_bytes;
            for _ in 1..capacity {
                send().await.expect("fill the remaining budget");
            }
            assert_eq!(rx.len(), capacity);
            assert_eq!(
                outbound.budget.available_permits(),
                QUEUED_BYTES % frame_bytes
            );
            let next = tokio::task::unconstrained(send());
            tokio::pin!(next);
            assert!(
                futures::poll!(&mut next).is_pending(),
                "the next frame needs room in the byte budget"
            );
            let (_, msg) = rx.recv().await.expect("read one event");
            let StreamMsg::Event { frame, .. } = msg else {
                panic!("expected an event")
            };
            assert_eq!(frame.bytes.len(), frame_bytes);
            drop(frame);
            next.await
                .expect("the released permits admit one more frame");
            assert_eq!(rx.len(), capacity);
        },
    )
    .await;
    drop(rx);
    assert_eq!(outbound.budget.available_permits(), QUEUED_BYTES);
}

#[tokio::test(start_paused = true)]
async fn a_quiet_tunneled_stream_still_sends_a_heartbeat_the_editor_can_time() {
    let (tx, mut rx) = tokio::sync::mpsc::channel(4);
    let sink = TunnelSink {
        generation: 1,
        channel: channel_one(),
        outbound: Outbound {
            tx,
            budget: Arc::new(tokio::sync::Semaphore::new(QUEUED_BYTES)),
        },
    };
    let interval = crate::events::Since::from_events_path("/events?view=activity")
        .unwrap()
        .heartbeat();
    let beating = tokio::spawn(async move { sink.beat(interval).await });
    let started = tokio::time::Instant::now();
    for beat in 0..3_u32 {
        let (channel, frame) = rx.recv().await.expect("the stream keeps beating");
        assert_eq!(channel, channel_one());
        let StreamMsg::Event {
            frame: Charged { bytes, .. },
            ..
        } = frame
        else {
            panic!("a heartbeat is an ordinary frame on the stream");
        };
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&bytes).unwrap(),
            serde_json::json!({"$event": {"stream": "1"}})
        );
        assert_eq!(
            tokio::time::Instant::now() - started,
            interval * beat,
            "heartbeat {beat} arrives on schedule"
        );
    }
    beating.abort();
}

#[tokio::test]
async fn tunneled_downloads_preserve_bytes_and_content_type() {
    let request = artisan_api::TunnelRequest {
        id: "r1".into(),
        method: "GET".into(),
        path: "/blobs/file".into(),
        body: None,
    };
    for (mime, bytes) in [
        ("image/webp", b"\xfb\xff".as_slice()),
        ("application/octet-stream", b""),
        ("application/octet-stream", b"[ 1,  2 ]\n"),
        ("text/plain", br#"{ "value": true }"#),
        ("application/jsonl", b"[ 1 ]\n"),
        ("text/plain", b" null\n"),
    ] {
        let app =
            axum::Router::new().fallback(move || async move { ([("content-type", mime)], bytes) });
        let response = dispatch_request(
            &request,
            &app,
            crate::routes::TunnelAuth {
                account: ACCOUNT.into(),
            },
        )
        .await;
        assert_eq!(response.status, 200);
        assert_eq!(response.content_type.as_deref(), Some(mime));
        let (content_type, decoded) =
            artisan_api::request_body_bytes(Some(&response.body)).unwrap();
        assert_eq!(content_type, mime);
        assert_eq!(decoded, bytes);
    }
}

#[tokio::test]
async fn a_tunneled_call_with_a_broken_bytes_body_is_refused_with_the_reason() {
    let request = artisan_api::TunnelRequest {
        id: "r1".into(),
        method: "POST".into(),
        path: "/blobs".into(),
        body: Some(serde_json::json!({ "$bytes": { "content_type": "image/png" } })),
    };

    let response = dispatch_request(
        &request,
        &axum::Router::new(),
        crate::routes::TunnelAuth {
            account: ACCOUNT.into(),
        },
    )
    .await;

    assert_eq!(response.status, 400);
    assert!(
        response
            .body
            .to_string()
            .contains("without a content type and base64url bytes"),
        "{response:?}"
    );
}

pub(crate) fn test_app() -> (tempfile::TempDir, crate::routes::App) {
    let dir = tempfile::tempdir().unwrap();
    let app = app_in(dir.path().to_owned());
    (dir, app)
}

pub(crate) fn app_in(dir: std::path::PathBuf) -> crate::routes::App {
    let store = forge_store::Store::open(&dir).unwrap();
    let engines = forge_engines::Engines::new(&dir);
    app_with(forge_runs::Hub::new(store, engines, dir))
}

pub(crate) fn app_with(hub: forge_runs::Hub) -> crate::routes::App {
    let browsers =
        forge_browser::Broker::new(hub.clone(), "127.0.0.1:0".parse().unwrap(), "test".into());
    crate::routes::App {
        hub,
        forge_version: "test".into(),
        shutdown: tokio_util::sync::CancellationToken::new(),
        tasks: tokio_util::task::TaskTracker::new(),
        repositories: Arc::new(crate::repository::Repositories::new().unwrap()),
        icons: Arc::default(),
        pair_limiter: Arc::default(),
        folders: Arc::default(),
        browsers,
        updates: Arc::new(crate::update::Updates::new(crate::update::Detached)),
        settled: Arc::default(),
        desktop: Arc::new(crate::desktop::place::Desktop::InWsl(Arc::new(
            crate::desktop::place::WindowsComputer::named("Office"),
        ))),
        computers: crate::desktop::computer::tests::office(),
        machines: forge_mcp::machines::Machines::Unenrolled,
    }
}
