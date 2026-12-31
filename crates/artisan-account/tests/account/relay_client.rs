use super::*;
use tokio::net::TcpListener;

const WAIT: Duration = Duration::from_secs(2);

async fn listen() -> (TcpListener, String) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    (listener, url)
}

#[test]
fn a_finished_mcp_sign_in_returns_the_same_server_name_over_the_tunnel_and_http() {
    for name in ["project-notes", "false", "notes \"team\"\\docs"] {
        let answer = TunnelResponse::ok("finish", serde_json::json!(name));
        let bytes = decode_tunnel_bytes(&answer).unwrap();
        let decoded: String = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(decoded, name);
    }
}

#[test]
fn a_tunneled_document_preserves_its_bytes_even_when_its_contents_look_like_json() {
    let document = br#""notes""#;
    let answer = TunnelResponse::ok(
        "read",
        serde_json::json!({
            "$bytes": {
                "content_type": "text/plain",
                "b64u": URL_SAFE_NO_PAD.encode(document),
            }
        }),
    );
    assert_eq!(decode_tunnel_bytes(&answer).unwrap(), document);
}

#[test]
fn response_bytes_allow_sibling_fields_but_validate_the_whole_envelope() {
    let mut answer = TunnelResponse::ok(
        "read",
        serde_json::json!({
            "$bytes": {"content_type": "image/png", "b64u": "-_8"},
            "name": "photo.png"
        }),
    );
    assert_eq!(decode_tunnel_bytes(&answer).unwrap(), [0xfb, 0xff]);
    answer.body["$bytes"]["b64u"] = serde_json::json!("+/8=");
    assert!(matches!(
        decode_tunnel_bytes(&answer),
        Err(TunnelBytesError::Base64(_))
    ));
    answer.body["$bytes"]["extra"] = serde_json::json!(true);
    assert!(matches!(
        decode_tunnel_bytes(&answer),
        Err(TunnelBytesError::Envelope(_))
    ));
}

#[tokio::test]
async fn the_socket_hides_presence_and_ends_on_a_relay_error() {
    let (listener, url) = listen().await;
    let relay = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
        for frame in [
            r#"{"v":1,"t":"presence","forge_online":true}"#,
            "pong",
            r#"{"v":1,"t":"ready","role":"client","forge_online":true,"quota_remaining_bytes":1024}"#,
            r#"{"v":1,"t":"error","code":"forge_offline","message":"forge is offline"}"#,
        ] {
            ws.send(Ws::Text(frame.into())).await.unwrap();
        }
        let ended = tokio::time::timeout(WAIT, ws.next()).await.unwrap();
        assert!(
            !matches!(ended, Some(Ok(Ws::Text(_)))),
            "the socket kept talking after terminal error"
        );
    });
    let mut socket = connect_socket(&url, CancellationToken::new(), RedialGate::default())
        .await
        .unwrap();
    let frame = tokio::time::timeout(WAIT, socket.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(
        matches!(
            frame,
            Inbound::Ready {
                hop: RelayHop::Hosted
            }
        ),
        "the hosted Relay omits the hop, so the Editor labels the connection ADR: {frame:?}"
    );
    let error = socket.recv().await.unwrap_err();
    assert!(
        matches!(
            &error,
            SocketError::Refused {
                code: RelayErrorCode::ForgeOffline,
                ..
            }
        ),
        "{error:?}"
    );
    tokio::time::timeout(WAIT, socket.token.cancelled())
        .await
        .expect("a terminal error marks the socket dead");
    relay.await.unwrap();
}

#[tokio::test]
async fn an_unreadable_control_frame_ends_the_socket_with_its_parse_error() {
    let (listener, url) = listen().await;
    let relay = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
        ws.send(Ws::Text(r#"{"v":1,"t":"from-a-newer-relay"}"#.into()))
            .await
            .unwrap();
        while let Some(Ok(_)) = ws.next().await {}
    });
    let mut socket = connect_socket(&url, CancellationToken::new(), RedialGate::default())
        .await
        .unwrap();
    let error = tokio::time::timeout(WAIT, socket.recv())
        .await
        .unwrap()
        .unwrap_err();
    assert!(matches!(error, SocketError::Control(_)), "{error:?}");
    relay.abort();
}

async fn error_after_close(frame: Option<(u16, &'static str)>) -> SocketError {
    let (listener, url) = listen().await;
    let relay = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
        let frame = frame.map(|(code, reason)| tungstenite::protocol::CloseFrame {
            code: code.into(),
            reason: reason.into(),
        });
        ws.close(frame).await.unwrap();
        while let Some(Ok(_)) = ws.next().await {}
    });
    let mut socket = connect_socket(&url, CancellationToken::new(), RedialGate::default())
        .await
        .unwrap();
    let error = tokio::time::timeout(WAIT, socket.recv())
        .await
        .unwrap()
        .unwrap_err();
    relay.abort();
    error
}

#[tokio::test]
async fn a_relay_close_frame_ends_the_socket_with_its_reason() {
    for (code, reason, close) in [
        (4002, "machine-revoked", RelayClose::Revoked),
        (4429, "quota-exceeded", RelayClose::OverQuota),
        (4001, "forge-replaced", RelayClose::Replaced),
        (4777, "from-a-newer-relay", RelayClose::Other { code: 4777 }),
    ] {
        let error = error_after_close(Some((code, reason))).await;
        assert_eq!(error.relay_close(), Some(close), "{error:?}");
    }
    let error = error_after_close(None).await;
    assert!(matches!(error, SocketError::PeerClosed), "{error:?}");
}

#[tokio::test]
async fn signing_out_ends_open_sockets() {
    let (listener, url) = listen().await;
    let relay = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
        let ended = tokio::time::timeout(WAIT, ws.next()).await.unwrap();
        assert!(
            !matches!(ended, Some(Ok(Ws::Text(_)))),
            "socket outlived sign-out"
        );
    });
    let client = CancellationToken::new();
    let mut socket = connect_socket(&url, client.child_token(), RedialGate::default())
        .await
        .unwrap();
    client.cancel();
    let read = tokio::time::timeout(WAIT, socket.recv()).await.unwrap();
    assert!(
        read.is_err(),
        "a reader must wake when the client signs out"
    );
    relay.await.unwrap();
}

fn disconnected_client(core_url: &str) -> RelayClient {
    RelayClient {
        route: Arc::new(Route {
            presence: std::sync::Mutex::new(None),
            gate: RedialGate::default(),
            punched: std::sync::Mutex::new(None),
            carrier: Carrier::Relay {
                base_url: "ws://127.0.0.1:1".to_owned(),
            },
            account: "acct_00000000000000000000000000".to_owned(),
            machine: "mch_11111111111111111111111111".to_owned(),
            forge: ForgeKeys {
                ed25519: [0; 32],
                ml_dsa: None,
            },
            hybrid_seen: std::sync::atomic::AtomicBool::new(false),
            issuer: TicketIssuer::Person {
                core: CoreSessionClient::new(core_url).unwrap(),
                session: SessionToken::new("session".to_owned()),
            },
        }),
        unary: Arc::new(tokio::sync::Mutex::new(None)),
        hop: Some(RelayHop::Hosted),
        cancel: CancellationToken::new(),
        exchange_deadline: EXCHANGE_DEADLINE,
    }
}

#[tokio::test]
async fn a_ticket_refusal_is_shared_by_stored_reads_and_subscriptions() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let hits = Arc::new(AtomicUsize::new(0));
    let requests = Arc::clone(&hits);
    let server = test_support::http::StubServer::serve(axum::Router::new().route(
        "/v1/relay/ticket",
        axum::routing::post(move || {
            requests.fetch_add(1, Ordering::Relaxed);
            async {
                (
                    axum::http::StatusCode::TOO_MANY_REQUESTS,
                    axum::Json(serde_json::json!({
                        "error": {"code": "quota_exceeded", "message": "quota", "request_id": "r1"}
                    })),
                )
            }
        }),
    ))
    .await;
    let client = disconnected_client(server.url());
    for method in ["GET", "HEAD"] {
        let error = client
            .clone()
            .raw_bytes(method, "/content", None, 1024)
            .await
            .unwrap_err();
        assert_eq!(error.relay_close(), Some(RelayClose::OverQuota));
    }
    let error = client.subscribe("/events").await.unwrap_err();
    assert_eq!(error.relay_close(), Some(RelayClose::OverQuota));
    assert_eq!(hits.load(Ordering::Relaxed), 1);
    client.allow_manual_retry();
    let next = client.subscribe("/events").await.unwrap_err();
    assert_eq!(next.relay_close(), Some(RelayClose::OverQuota));
    assert_eq!(hits.load(Ordering::Relaxed), 2);
}

#[tokio::test(start_paused = true)]
async fn ordinary_failures_do_not_shorten_a_hold_or_reconnect_a_removed_machine() {
    let gate = RedialGate::default();
    gate.observe(RelayClose::OverQuota);
    tokio::time::advance(HELD_REDIAL.checked_sub(Duration::from_secs(1)).unwrap()).await;
    gate.observe(RelayClose::RoomFull);
    assert_eq!(gate.blocked(), Some(RelayClose::OverQuota));
    tokio::time::advance(Duration::from_secs(1)).await;
    assert_eq!(gate.blocked(), None);
    gate.observe(RelayClose::Replaced);
    gate.observe(RelayClose::Revoked);
    gate.observe(RelayClose::Protocol);
    tokio::time::advance(HELD_REDIAL * 2).await;
    assert_eq!(gate.blocked(), Some(RelayClose::Revoked));
    gate.release();
    assert_eq!(gate.blocked(), None);
}

#[tokio::test]
async fn a_relay_hold_survives_a_resumed_route_but_leaves_direct_paths_open() {
    let client = disconnected_client("http://127.0.0.1:1");
    client.route.gate.observe(RelayClose::OverQuota);
    assert!(
        client.fresh(client.carrier()).redial_blocked(),
        "resuming the Editor forgot the Relay's refusal"
    );
    let direct = Carrier::Direct {
        endpoint: crate::endpoint::Endpoint {
            kind: crate::endpoint::EndpointKind::Lan,
            address: std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
            port: 1,
        },
    };
    assert!(
        !client.fresh(direct).redial_blocked(),
        "a spent Relay quota closed the direct path"
    );
}

#[tokio::test]
async fn an_idle_channel_remembers_why_the_relay_closed_it() {
    let (listener, url) = listen().await;
    let server = test_support::http::StubServer::serve(axum::Router::new()).await;
    let client = disconnected_client(server.url());
    let relay = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
        ws.close(Some(tungstenite::protocol::CloseFrame {
            code: 4002.into(),
            reason: "machine-revoked".into(),
        }))
        .await
        .unwrap();
    });
    let stopped = client.cancel.child_token();
    let socket = connect_socket(&url, stopped.clone(), client.route.gate.clone())
        .await
        .unwrap();
    let channel = ChannelId::new(7).unwrap();
    *client.unary.lock().await = Some(Conn {
        socket,
        hop: Some(RelayHop::Hosted),
        channel,
        noise: confirmed_pair(&channel.to_string()),
        pending: VecDeque::new(),
        reassembly: Reassembly::new(),
        stream_decoder: None,
    });
    tokio::time::timeout(WAIT, stopped.cancelled())
        .await
        .unwrap();
    relay.await.unwrap();
    let error = client
        .raw_bytes("GET", "/content", None, 1024)
        .await
        .unwrap_err();
    assert_eq!(error.relay_close(), Some(RelayClose::Revoked));
    let subscription = client.subscribe("/events").await.unwrap_err();
    assert_eq!(subscription.relay_close(), Some(RelayClose::Revoked));
}

#[tokio::test]
async fn signing_out_during_subscribe_ends_it() {
    let core = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let core_url = format!("http://{}", core.local_addr().unwrap());
    let (reached, reached_core) = tokio::sync::oneshot::channel();
    let hung_core = tokio::spawn(async move {
        let (_tcp, _) = core.accept().await.unwrap();
        reached.send(()).unwrap();
        std::future::pending::<()>().await;
    });
    let client = disconnected_client(&core_url);
    let subscribing = tokio::spawn({
        let client = client.clone();
        async move {
            Box::pin(client.subscribe("/events?since=0"))
                .await
                .map(drop)
        }
    });
    tokio::time::timeout(WAIT, reached_core)
        .await
        .expect("the subscription reaches the core")
        .unwrap();
    client.close_all();
    let outcome = tokio::time::timeout(WAIT, subscribing)
        .await
        .unwrap()
        .unwrap();
    assert!(outcome.is_err(), "a subscription survived sign-out");
    hung_core.abort();
}

#[tokio::test]
async fn every_socket_is_admitted_with_its_ticket_before_the_channel_opens() {
    let (listener, url) = listen().await;
    let client_key = ed25519_dalek::SigningKey::from_bytes(&[1; 32]).verifying_key();
    let relay = tokio::spawn(async move {
        for _ in 0..4 {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
            let hello: serde_json::Value =
                serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
            assert_eq!(hello, serde_json::json!({"v": 1, "ticket": "rtk_ticket"}));
            ws.send(Ws::Text(
                r#"{"v":1,"t":"challenge","nonce":"bm9uY2U","timeout_ms":15000}"#.into(),
            ))
            .await
            .unwrap();
            let authenticate: serde_json::Value =
                serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
            assert_eq!(authenticate["t"], "authenticate");
            let signature: [u8; 64] = URL_SAFE_NO_PAD
                .decode(authenticate["sig"].as_str().unwrap())
                .unwrap()
                .try_into()
                .unwrap();
            client_key
                .verify_strict(
                    b"relay-admit-v1\nacct_01\nmch_01\nbm9uY2U",
                    &ed25519_dalek::Signature::from_bytes(&signature),
                )
                .expect("the relay accepts the admission signature");
            ws.send(Ws::Text(
                r#"{"v":1,"t":"ready","role":"client","forge_online":true,"quota_remaining_bytes":1000}"#
                    .into(),
            ))
            .await
            .unwrap();
            let open = Frame::decode(&ws.next().await.unwrap().unwrap().into_data()).unwrap();
            assert_eq!(open.kind, FrameKind::Open, "open after admission");
            ws.send(Ws::Text(
                r#"{"v":1,"t":"error","code":"forge_offline","message":"open recorded"}"#.into(),
            ))
            .await
            .unwrap();
        }
    });
    let route = Route {
        presence: std::sync::Mutex::new(None),
        gate: RedialGate::default(),
        punched: std::sync::Mutex::new(None),
        carrier: Carrier::Relay { base_url: url },
        account: "acct_01".to_owned(),
        machine: "mch_01".to_owned(),
        forge: ForgeKeys {
            ed25519: [2; 32],
            ml_dsa: None,
        },
        hybrid_seen: std::sync::atomic::AtomicBool::new(false),
        issuer: TicketIssuer::Person {
            core: CoreSessionClient::new("http://127.0.0.1:1").unwrap(),
            session: SessionToken::new("session".to_owned()),
        },
    };
    for prefix in ["unary", "unary", "events", "events"] {
        let error = route
            .open_with(
                prefix,
                "rtk_ticket",
                &[1; 32],
                &CancellationToken::new(),
                route.current(),
                KeyExchange::Hybrid,
            )
            .await
            .err()
            .unwrap();
        assert!(
            matches!(
                &error.failure,
                OpenFailure::Handshake(ExchangeError::Socket(SocketError::Refused {
                    code: RelayErrorCode::ForgeOffline,
                    ..
                }))
            ),
            "{error:?}"
        );
    }
    relay.await.unwrap();
}

async fn admitted(
    listener: &TcpListener,
) -> tokio_tungstenite::WebSocketStream<tokio::net::TcpStream> {
    let (tcp, _) = listener.accept().await.unwrap();
    let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
    ws.next().await.unwrap().unwrap();
    ws.send(Ws::Text(
        r#"{"v":1,"t":"challenge","nonce":"bm9uY2U","timeout_ms":15000}"#.into(),
    ))
    .await
    .unwrap();
    ws.next().await.unwrap().unwrap();
    ws.send(Ws::Text(
        r#"{"v":1,"t":"ready","role":"client","forge_online":true,"quota_remaining_bytes":1000}"#
            .into(),
    ))
    .await
    .unwrap();
    ws
}

async fn next_frame(ws: &mut tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>) -> Frame {
    Frame::decode(&ws.next().await.unwrap().unwrap().into_data()).unwrap()
}

#[tokio::test]
async fn an_editor_finishes_the_handshake_a_released_forge_speaks_and_only_when_never_hybrid() {
    const RELEASED_FORGE: [u8; 32] = [7; 32];
    let core = test_support::http::StubServer::serve(axum::Router::new().route(
        "/v1/relay/ticket",
        axum::routing::post(|| {
            std::future::ready(axum::Json(serde_json::json!({
                "ticket": "rtk_ticket",
                "expires_at": "2027-01-30T12:00:30.000Z",
                "relay_url": "wss://relay.test",
                "quota": {"plan": "free"},
            })))
        }),
    ))
    .await;
    let (listener, url) = listen().await;
    let forge = tokio::spawn(async move {
        let mut finished = Vec::new();
        for _ in 0..3 {
            let mut ws = admitted(&listener).await;
            let open = next_frame(&mut ws).await;
            let prologue = format!("ast-relay-noise-v1\0acct_01\0mch_01\0{}", open.channel);
            let mut noise =
                snow::Builder::new("Noise_XX_25519_ChaChaPoly_BLAKE2b".parse().unwrap())
                    .prologue(prologue.as_bytes())
                    .unwrap()
                    .local_private_key(&RELEASED_FORGE)
                    .unwrap()
                    .build_responder()
                    .unwrap();
            let mut buffer = vec![0; 65_535];
            let first = next_frame(&mut ws).await.payload;
            noise.read_message(&first, &mut buffer).unwrap();
            let written = noise.write_message(&[], &mut buffer).unwrap();
            let answer = Frame {
                kind: FrameKind::Noise,
                channel: open.channel,
                payload: buffer[..written].to_vec(),
            };
            ws.send(Ws::Binary(answer.encode().into())).await.unwrap();
            let third = match ws.next().await {
                Some(Ok(Ws::Binary(bytes))) => Frame::decode(&bytes).unwrap(),
                Some(_) | None => continue,
            };
            if third.kind == FrameKind::Noise {
                noise.read_message(&third.payload, &mut buffer).unwrap();
                finished.push(noise.is_handshake_finished());
            }
        }
        finished
    });
    let route = Route {
        presence: std::sync::Mutex::new(None),
        gate: RedialGate::default(),
        punched: std::sync::Mutex::new(None),
        carrier: Carrier::Relay { base_url: url },
        account: "acct_01".to_owned(),
        machine: "mch_01".to_owned(),
        forge: ForgeKeys {
            ed25519: [2; 32],
            ml_dsa: None,
        },
        hybrid_seen: std::sync::atomic::AtomicBool::new(false),
        issuer: TicketIssuer::Person {
            core: CoreSessionClient::new(core.url()).unwrap(),
            session: SessionToken::new("session".to_owned()),
        },
    };
    let unconfirmed = route
        .open("unary", &CancellationToken::new(), Route::current)
        .await
        .err()
        .unwrap();
    assert!(!unconfirmed.failure.peer_is_classical(), "{unconfirmed:?}");

    route
        .hybrid_seen
        .store(true, std::sync::atomic::Ordering::Release);
    let refused = route
        .open("unary", &CancellationToken::new(), Route::current)
        .await
        .err()
        .unwrap();
    assert!(refused.failure.peer_is_classical(), "{refused:?}");
    assert_eq!(
        forge.await.unwrap(),
        [true],
        "only the first call reaches a finished classical handshake"
    );
}

#[test]
fn events_interleaved_with_a_response_are_events() {
    let message = read_message(br#"{"$event":{"stream":"events-1","end":"closed"}}"#).unwrap();
    assert!(
        matches!(&message, Message::Event(event) if event.end.as_deref() == Some("closed")),
        "event misread as a response"
    );
    let answer =
        read_message(br#"{"id":"rs2","status":200,"body":{"unsubscribed":true}}"#).unwrap();
    assert!(
        matches!(&answer, Message::Response(response) if response.id == "rs2"),
        "response misread as an event"
    );
}

#[test]
fn malformed_answers_keep_the_decode_error() {
    let error = read_message(br#"{"id":1,"status":"bogus"}"#).err().unwrap();
    assert!(matches!(&error, ExchangeError::Answer(_)), "{error:?}");
}

fn confirmed_pair(channel: &str) -> NoiseChannel {
    confirmed_ends(channel).0
}

fn confirmed_ends(channel: &str) -> (NoiseChannel, NoiseChannel) {
    let ctx = ChannelCtx {
        account: "acct_00000000000000000000000000".to_owned(),
        machine: "mch_11111111111111111111111111".to_owned(),
        channel: channel.to_owned(),
    };
    let mut editor =
        NoiseChannel::initiator(KeyExchange::Hybrid, &[3; 32], None, ctx.clone()).unwrap();
    let mut forge = NoiseChannel::responder(&[4; 32], None, ctx);
    let mut first = Vec::new();
    editor.next_handshake_message(&mut first).unwrap();
    forge.receive_handshake_message(&first).unwrap();
    let mut second = Vec::new();
    forge.next_handshake_message(&mut second).unwrap();
    editor.receive_handshake_message(&second).unwrap();
    let mut third = Vec::new();
    editor.next_handshake_message(&mut third).unwrap();
    forge.receive_handshake_message(&third).unwrap();
    let cnf_secret = [5; 32];
    let forge_secret = [6; 32];
    let public = |secret: &[u8; 32]| {
        ed25519_dalek::SigningKey::from_bytes(secret)
            .verifying_key()
            .to_bytes()
    };
    let confirm = editor
        .emit_initiator_confirm(&cnf_secret, crate::Attestation::Ed25519)
        .unwrap();
    let parsed = forge.receive_initiator_confirm(&confirm).unwrap();
    forge.accept_initiator_confirm(&parsed).unwrap();
    let reply = forge.emit_responder_confirm(&forge_secret).unwrap();
    editor
        .receive_responder_confirm(
            &reply,
            &ForgeKeys {
                ed25519: public(&forge_secret),
                ml_dsa: None,
            },
        )
        .unwrap();
    (editor, forge)
}

#[test]
fn uploads_crossing_the_plaintext_budget_send_ordered_chunks_until_the_queue_is_full() {
    let channel = ChannelId::new(7).unwrap();
    let (noise, mut forge) = confirmed_ends(&channel.to_string());
    let (out, mut sent) = mpsc::channel(2);
    let mut conn = Conn {
        socket: Socket {
            out: Writer::Dedicated(out),
            frames: mpsc::channel(1).1,
            token: CancellationToken::new(),
        },
        hop: Some(RelayHop::Hosted),
        channel,
        noise,
        pending: VecDeque::new(),
        reassembly: Reassembly::new(),
        stream_decoder: None,
    };
    let mut receive = || {
        let Outbound::Binary(bytes) = sent.try_recv().unwrap() else {
            panic!("a tunneled request must be binary");
        };
        let frame = Frame::decode(&bytes).unwrap();
        forge.receive_data(&frame.payload).unwrap()
    };
    let mut upload = request("PUT", "/blobs", Some(serde_json::json!("")));
    let envelope = serde_json::to_vec(&upload).unwrap().len();
    let budget = artisan_api::TUNNEL_PLAINTEXT_BUDGET;
    upload.body = Some(serde_json::Value::String("a".repeat(budget - envelope)));
    conn.send_request(&upload).unwrap();
    assert_eq!(receive(), serde_json::to_vec(&upload).unwrap());

    upload.body = Some(serde_json::Value::String("b".repeat(budget + 1 - envelope)));
    conn.send_request(&upload).unwrap();
    for chunk in artisan_api::chunk_bytes(&upload.id, &serde_json::to_vec(&upload).unwrap()) {
        assert_eq!(receive(), serde_json::to_vec(&chunk).unwrap());
    }

    upload.body = Some(serde_json::Value::String("c".repeat(2 * budget)));
    let error = conn.send_request(&upload).unwrap_err();
    assert!(
        matches!(error, ExchangeError::Socket(SocketError::Full)),
        "{error:?}"
    );
}

async fn silent_channel() -> (
    Conn,
    tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>,
) {
    let (listener, url) = listen().await;
    let (socket, peer) = tokio::join!(
        connect_socket(&url, CancellationToken::new(), RedialGate::default()),
        async {
            let (tcp, _) = listener.accept().await.unwrap();
            tokio_tungstenite::accept_async(tcp).await.unwrap()
        }
    );
    let channel = ChannelId::new(7).unwrap();
    let conn = Conn {
        socket: socket.unwrap(),
        hop: Some(RelayHop::Hosted),
        channel,
        noise: confirmed_pair(&channel.to_string()),
        pending: VecDeque::new(),
        reassembly: Reassembly::new(),
        stream_decoder: None,
    };
    (conn, peer)
}

#[tokio::test(start_paused = true)]
async fn an_explicit_unsubscribe_finishes_when_the_forge_keeps_the_socket_open() {
    let (conn, _peer) = silent_channel().await;
    let mut stream = RelayEventStream {
        views: true,
        push: false,
        origin: std::sync::Weak::new(),
        conn,
        stream_id: "events".to_owned(),
        liveness: Liveness::Heartbeating,
        cancel: CancellationToken::new(),
    };
    let error = tokio::time::timeout(EXCHANGE_DEADLINE + WAIT, stream.unsubscribe())
        .await
        .expect("unsubscribe must time out even outside a subscription switch")
        .unwrap_err();
    assert!(matches!(*error.failure, CallFailure::TimedOut), "{error:?}");
    assert!(stream.next_event(WAIT).await.unwrap().is_none());
}

#[tokio::test(start_paused = true)]
async fn a_forge_that_never_answers_frees_the_unary_channel_for_the_next_call() {
    let (conn, _peer) = silent_channel().await;
    let client = RelayClient {
        unary: Arc::new(tokio::sync::Mutex::new(Some(conn))),
        exchange_deadline: Duration::from_millis(100),
        ..disconnected_client("http://127.0.0.1:1")
    };
    let first = tokio::time::timeout(WAIT, client.raw_bytes("PUT", "/drafts/thread", None, 1024))
        .await
        .expect("a silent Forge holds the unary channel forever")
        .unwrap_err();
    assert!(matches!(*first.failure, CallFailure::TimedOut), "{first:?}");
    let unary = tokio::time::timeout(WAIT, client.unary.lock())
        .await
        .expect("the next call waits behind the silent one");
    assert!(unary.is_none(), "the half-used channel is kept for reuse");
}

#[tokio::test(start_paused = true)]
async fn a_heartbeating_event_stream_that_falls_silent_ends_instead_of_hanging() {
    let (listener, url) = listen().await;
    let channel_id = ChannelId::new(9).unwrap();
    let channel = channel_id.to_string();
    let (editor, mut forge) = confirmed_ends(&channel);
    let relay = tokio::spawn({
        let channel = channel.clone();
        async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
            let envelope = Envelope {
                seq: Some(7),
                live_revision: 0,
                edits: None,
                event: artisan_api::Event::Reset,
            };
            for event in [
                serde_json::json!({"$event": {"stream": channel, "envelope": envelope}}),
                serde_json::json!({"$event": {"stream": channel}}),
            ] {
                let sealed = forge.seal(&serde_json::to_vec(&event).unwrap()).unwrap();
                let bytes = Frame {
                    kind: FrameKind::Noise,
                    channel: channel_id,
                    payload: sealed,
                }
                .encode();
                ws.send(Ws::Binary(bytes.into())).await.unwrap();
            }
            while let Some(Ok(_)) = ws.next().await {}
        }
    });
    let mut stream = RelayEventStream {
        views: false,
        push: false,
        origin: std::sync::Weak::new(),
        conn: Conn {
            socket: connect_socket(&url, CancellationToken::new(), RedialGate::default())
                .await
                .unwrap(),
            hop: Some(RelayHop::Hosted),
            channel: channel_id,
            noise: editor,
            pending: VecDeque::new(),
            reassembly: Reassembly::new(),
            stream_decoder: None,
        },
        stream_id: channel.clone(),
        liveness: Liveness::Unproven,
        cancel: CancellationToken::new(),
    };
    let silence = Duration::from_secs(45);
    let first = stream.next_event(silence).await.unwrap();
    assert_eq!(first.and_then(|envelope| envelope.seq), Some(7));
    let started = tokio::time::Instant::now();
    let error = stream.next_event(silence).await.unwrap_err();
    assert!(
        matches!(&error, EventStreamError::Silent { stream, silent_for } if *stream == channel && *silent_for == silence),
        "{error:?}"
    );
    assert!(
        tokio::time::Instant::now() - started >= silence,
        "the stream is given the whole silence deadline after its heartbeat"
    );
    relay.abort();
}

#[test]
fn unary_and_streaming_zstd_payloads_decode_and_bound_decompression() {
    let raw = serde_json::to_vec(&serde_json::json!({
        "id": "r1",
        "status": 200,
        "body": {"text": "hello world ".repeat(200)}
    }))
    .unwrap();
    let compressed = zstd::bulk::compress(&raw, 3).unwrap();
    assert!(compressed.starts_with(&ZSTD_MAGIC));
    assert_eq!(decompress_zstd(&compressed).unwrap(), raw);

    let mut encoder = zstd::stream::write::Encoder::new(Vec::new(), 3).unwrap();
    let mut decoder = StreamDecoder::new().unwrap();
    let mut out = VecDeque::new();
    for seq in 1_u64..=3 {
        let msg = serde_json::to_vec(&serde_json::json!({
            "$event": {"stream": "7", "envelope": {"seq": seq, "type": "reset"}}
        }))
        .unwrap();
        let len = u32::try_from(msg.len()).unwrap();
        encoder.write_all(&len.to_be_bytes()).unwrap();
        encoder.write_all(&msg).unwrap();
        encoder.flush().unwrap();
        let chunk = std::mem::take(encoder.get_mut());
        decoder.push(&chunk, &mut out).unwrap();
        assert_eq!(out.pop_front().unwrap(), msg);
    }
    assert_eq!(with_zstd_query("/state"), "/state?zstd=1");
    assert_eq!(
        with_zstd_query("/state?compact=true"),
        "/state?compact=true&zstd=1"
    );
    assert_eq!(with_zstd_query("/state?zstd=1"), "/state?zstd=1");
}
