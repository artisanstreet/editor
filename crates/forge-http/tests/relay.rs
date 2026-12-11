use super::tests::{ACCOUNT, MACHINE, ctx, test_app};
use super::*;
use artisan_account::NoiseChannel;
use base64::Engine as _;

type StubSink = WsSink;
type StubSource = WsSource;

const FORGE_SECRET: [u8; 32] = [0x44; 32];
const ADMITTED_CLIENT: [u8; 32] = [0x33; 32];
const UNKNOWN_CLIENT: [u8; 32] = [0x34; 32];
const WAIT: std::time::Duration = std::time::Duration::from_secs(15);

fn public_key(secret: &[u8; 32]) -> [u8; 32] {
    ed25519_dalek::SigningKey::from_bytes(secret)
        .verifying_key()
        .to_bytes()
}

fn b64u(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

#[derive(Clone, Copy)]
enum PeerCheck {
    Answers,
    Hangs,
}

async fn stub_core(check: PeerCheck) -> test_support::http::StubServer {
    let admitted = Arc::new(std::sync::Mutex::new(std::collections::HashSet::from([
        b64u(&public_key(&ADMITTED_CLIENT)),
    ])));
    let ticketed = Arc::clone(&admitted);
    let ticket = axum::routing::post(move |axum::Json(body): axum::Json<serde_json::Value>| {
        let ticketed = Arc::clone(&ticketed);
        async move {
            ticketed
                .lock()
                .unwrap()
                .insert(body["cnfPubX"].as_str().unwrap().to_owned());
            axum::Json(serde_json::json!({"ticket": "rtk_stub"}))
        }
    });
    let peer = axum::routing::post(move |axum::Json(body): axum::Json<serde_json::Value>| {
        let admitted = Arc::clone(&admitted);
        async move {
            if matches!(check, PeerCheck::Hangs) {
                std::future::pending::<()>().await;
            }
            let known = body["cnfPubX"]
                .as_str()
                .is_some_and(|key| admitted.lock().unwrap().contains(key));
            if known {
                axum::response::IntoResponse::into_response(axum::Json(
                    serde_json::json!({"account_id": ACCOUNT}),
                ))
            } else {
                axum::response::IntoResponse::into_response((
                    axum::http::StatusCode::FORBIDDEN,
                    axum::Json(
                        serde_json::json!({"error": {"code": "forbidden", "message": "unknown relay peer"}}),
                    ),
                ))
            }
        }
    });
    test_support::http::StubServer::serve(
        axum::Router::new()
            .route("/v1/relay/peer", peer)
            .route("/v1/relay/ticket", ticket),
    )
    .await
}

async fn stub_stun() -> std::net::SocketAddr {
    let socket = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let address = socket.local_addr().unwrap();
    tokio::spawn(async move {
        let mut request = [0_u8; 64];
        loop {
            let (bytes, from) = socket.recv_from(&mut request).await.unwrap();
            if bytes < 20 {
                continue;
            }
            let std::net::SocketAddr::V4(from_v4) = from else {
                continue;
            };
            let cookie = 0x2112_A442_u32.to_be_bytes();
            let mut answer = vec![0x01, 0x01, 0x00, 0x0c];
            answer.extend_from_slice(&request[4..20]);
            answer.extend_from_slice(&[0x00, 0x20, 0x00, 0x08, 0x00, 0x01]);
            answer.extend_from_slice(&(from.port() ^ 0x2112).to_be_bytes());
            answer.extend(
                from_v4
                    .ip()
                    .octets()
                    .iter()
                    .zip(cookie)
                    .map(|(byte, key)| byte ^ key),
            );
            socket.send_to(&answer, from).await.unwrap();
        }
    });
    address
}

const NO_STUN: &str = "127.0.0.1:9";

#[tokio::test]
async fn forge_rejects_an_untrusted_relay_certificate_without_panicking() {
    use tokio_rustls::rustls::{CertificateError, Error, ServerConfig, crypto::ring};

    let identity = artisan_api::tls::Identity::generate("localhost")
        .expect("generate a self-signed Relay identity");
    let config = ServerConfig::builder_with_provider(Arc::new(ring::default_provider()))
        .with_safe_default_protocol_versions()
        .expect("ring supports the default TLS protocols")
        .with_no_client_auth()
        .with_single_cert(
            vec![
                identity
                    .certificate_der()
                    .expect("decode Relay certificate"),
            ],
            identity.key_der().expect("decode Relay key"),
        )
        .expect("configure Relay TLS");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("listen on a loopback port");
    let port = listener
        .local_addr()
        .expect("read the Relay address")
        .port();
    let relay = async {
        let (stream, _) = listener
            .accept()
            .await
            .expect("accept Forge TCP connection");
        let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
        assert!(
            acceptor.accept(stream).await.is_err(),
            "Forge must not complete TLS with an untrusted Relay"
        );
    };
    let forge = serve_channel(Tunnel {
        ws_url: format!("wss://localhost:{port}/v1/route/{ACCOUNT}/{MACHINE}"),
        ticket: "rtk_forge".into(),
        peer: Peer {
            machine_secret: FORGE_SECRET,
            account: ACCOUNT.into(),
            machine: MACHINE.into(),
            core: crate::core::CoreClient::new("http://127.0.0.1:1")
                .expect("configure unused Core endpoint"),
            app: test_app(),
            stun_server: NO_STUN.to_owned(),
        },
    });
    let exchange = Box::pin(tokio::time::timeout(WAIT, async {
        tokio::join!(forge, relay)
    }));
    let (error, ()) = exchange
        .await
        .expect("certificate rejection completes without a timeout");
    let ServeChannelError::Connect { source, .. } = error.expect_err("Forge must reject the Relay")
    else {
        panic!("expected a Relay connection error");
    };
    let WsError::Io(io) = *source else {
        panic!("expected a TLS I/O error, got {source}");
    };
    assert!(
        matches!(
            io.get_ref().and_then(|cause| cause.downcast_ref::<Error>()),
            Some(Error::InvalidCertificate(CertificateError::UnknownIssuer))
        ),
        "expected rejection by the certificate verifier, got {io:?}",
    );
}

struct StubRelay {
    sink: StubSink,
    source: StubSource,
    serve: tokio::task::JoinHandle<Result<(), ServeChannelError>>,
    _core: test_support::http::StubServer,
}

impl Drop for StubRelay {
    fn drop(&mut self) {
        self.serve.abort();
    }
}

impl StubRelay {
    async fn direct(check: PeerCheck) -> Self {
        let core = stub_core(check).await;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let peer = Peer {
            machine_secret: FORGE_SECRET,
            account: ACCOUNT.into(),
            machine: MACHINE.into(),
            core: crate::core::CoreClient::new(core.url()).unwrap(),
            app: test_app(),
            stun_server: NO_STUN.to_owned(),
        };
        let serve = tokio::spawn(async move {
            let served =
                serve_direct(listener, peer, tokio_util::sync::CancellationToken::new()).await;
            served.map_err(|error| panic!("direct listener failed: {error}"))
        });
        let (stream, _) = tokio_tungstenite::connect_async(format!("ws://{address}"))
            .await
            .expect("connect to Forge's direct listener");
        let (sink, source) = stream.split();
        Self {
            sink: Box::pin(sink),
            source: Box::pin(source),
            serve,
            _core: core,
        }
    }

    async fn admitted(check: PeerCheck) -> Self {
        let core = stub_core(check).await;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let serve = tokio::spawn(serve_channel(Tunnel {
            ws_url: format!("ws://{address}/v1/route/{ACCOUNT}/{MACHINE}"),
            ticket: "rtk_forge".into(),
            peer: Peer {
                machine_secret: FORGE_SECRET,
                account: ACCOUNT.into(),
                machine: MACHINE.into(),
                core: crate::core::CoreClient::new(core.url()).unwrap(),
                app: test_app(),
                stun_server: NO_STUN.to_owned(),
            },
        }));
        let stream = tokio_tungstenite::accept_async(listener.accept().await.unwrap().0)
            .await
            .unwrap();
        let (sink, source) = stream.split();
        let mut relay = Self {
            sink: Box::pin(sink),
            source: Box::pin(source),
            serve,
            _core: core,
        };
        let hello = relay.text().await;
        assert_eq!(hello, serde_json::json!({"v": 1, "ticket": "rtk_forge"}));
        relay
            .control(serde_json::json!({"v": 1, "t": "challenge", "nonce": "bm9uY2U", "timeout_ms": 10_000}))
            .await;
        let authenticate = relay.text().await;
        assert_eq!(authenticate["t"], "authenticate");
        let signature: [u8; 64] = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(authenticate["sig"].as_str().unwrap())
            .unwrap()
            .try_into()
            .unwrap();
        ed25519_dalek::VerifyingKey::from_bytes(&public_key(&FORGE_SECRET))
            .unwrap()
            .verify_strict(
                format!("relay-admit-v1\n{ACCOUNT}\n{MACHINE}\nbm9uY2U").as_bytes(),
                &ed25519_dalek::Signature::from_bytes(&signature),
            )
            .expect("Forge signs the Relay's challenge with its machine key");
        relay
            .control(serde_json::json!({"v": 1, "t": "ready", "role": "forge", "forge_online": true, "quota_remaining_bytes": 1_000_000}))
            .await;
        relay
    }

    async fn control(&mut self, value: serde_json::Value) {
        self.sink
            .send(Ws::Text(value.to_string().into()))
            .await
            .unwrap();
    }

    async fn frame(&mut self, kind: FrameKind, channel: u16, payload: Vec<u8>) {
        let frame = Frame {
            kind,
            channel: ChannelId::new(channel).unwrap(),
            payload,
        };
        self.sink
            .send(Ws::Binary(frame.encode().into()))
            .await
            .unwrap();
    }

    async fn next(&mut self) -> Ws {
        loop {
            let message = tokio::time::timeout(WAIT, self.source.next())
                .await
                .expect("the relay stub waited too long for Forge")
                .expect("Forge closed the relay connection")
                .expect("reading Forge's relay frame");
            if !matches!(&message, Ws::Text(text) if text.as_str() == RELAY_PING) {
                return message;
            }
        }
    }

    async fn text(&mut self) -> serde_json::Value {
        let Ws::Text(text) = self.next().await else {
            panic!("Forge sent a binary frame where a control frame belongs");
        };
        serde_json::from_str(&text).unwrap()
    }

    async fn binary(&mut self) -> Frame {
        let Ws::Binary(bytes) = self.next().await else {
            panic!("Forge sent a control frame where a channel frame belongs");
        };
        Frame::decode(&bytes).unwrap()
    }

    async fn noise(&mut self, channel: u16) -> Vec<u8> {
        let frame = self.binary().await;
        assert_eq!(
            (frame.kind, frame.channel.get()),
            (FrameKind::Noise, channel)
        );
        frame.payload
    }

    async fn handshake(&mut self, channel: u16, client: &[u8; 32]) -> NoiseChannel {
        self.frame(FrameKind::Open, channel, Vec::new()).await;
        let mut editor = NoiseChannel::initiator(&[0x11_u8; 32], None, ctx(channel)).unwrap();
        let mut first = Vec::new();
        editor.next_handshake_message(&mut first).unwrap();
        self.frame(FrameKind::Noise, channel, first).await;
        let second = self.noise(channel).await;
        editor.receive_handshake_message(&second).unwrap();
        let mut third = Vec::new();
        editor.next_handshake_message(&mut third).unwrap();
        self.frame(FrameKind::Noise, channel, third).await;
        let confirm = editor.emit_initiator_confirm(client).unwrap();
        self.frame(FrameKind::Noise, channel, confirm).await;
        editor
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_editor_core_vouches_for_gets_answers_through_the_relay() {
    let mut relay = StubRelay::admitted(PeerCheck::Answers).await;
    let mut editor = relay.handshake(7, &ADMITTED_CLIENT).await;
    let confirm = relay.noise(7).await;
    editor
        .receive_responder_confirm(&confirm, &public_key(&FORGE_SECRET))
        .expect("Forge proves it holds the enrolled machine key");
    assert_eq!(editor.phase(), Phase::Open);

    let request = artisan_api::TunnelRequest {
        id: "r1".into(),
        method: "GET".into(),
        path: "/engines".into(),
        body: None,
    };
    let sealed = editor.seal(&serde_json::to_vec(&request).unwrap()).unwrap();
    relay.frame(FrameKind::Noise, 7, sealed).await;
    let answer = relay.noise(7).await;
    let response: artisan_api::TunnelResponse =
        serde_json::from_slice(&editor.receive_data(&answer).unwrap()).unwrap();
    assert_eq!((response.id.as_str(), response.status), ("r1", 200));
    assert!(response.body.is_array(), "{response:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_client_core_never_admitted_is_shut_out_before_any_call() {
    let mut relay = StubRelay::admitted(PeerCheck::Answers).await;
    let _editor = relay.handshake(9, &UNKNOWN_CLIENT).await;
    let refused = relay.binary().await;
    assert_eq!(
        (refused.kind, refused.channel.get(), refused.payload.len()),
        (FrameKind::Close, 9, 0),
        "Forge closes the channel instead of confirming itself to an unknown client"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_slow_core_check_does_not_stall_other_channels() {
    let mut relay = StubRelay::admitted(PeerCheck::Hangs).await;
    let _waiting = relay.handshake(3, &ADMITTED_CLIENT).await;
    relay.frame(FrameKind::Open, 4, Vec::new()).await;
    let mut other = NoiseChannel::initiator(&[0x12_u8; 32], None, ctx(4)).unwrap();
    let mut first = Vec::new();
    other.next_handshake_message(&mut first).unwrap();
    relay.frame(FrameKind::Noise, 4, first).await;
    let second = relay.noise(4).await;
    other
        .receive_handshake_message(&second)
        .expect("Forge keeps handshaking on other channels while Core is slow");
}

#[tokio::test(flavor = "multi_thread")]
async fn zstd_opt_in_compresses_unary_and_streaming_relay_frames() {
    use std::io::Read as _;
    let mut relay = StubRelay::admitted(PeerCheck::Answers).await;
    let mut editor = relay.handshake(11, &ADMITTED_CLIENT).await;
    let confirm = relay.noise(11).await;
    editor
        .receive_responder_confirm(&confirm, &public_key(&FORGE_SECRET))
        .unwrap();

    let send_req = |editor: &mut NoiseChannel, id: &str, method: &str, path: &str| {
        let req = artisan_api::TunnelRequest {
            id: id.into(),
            method: method.into(),
            path: path.into(),
            body: None,
        };
        editor.seal(&serde_json::to_vec(&req).unwrap()).unwrap()
    };

    let sealed = send_req(&mut editor, "u1", "GET", "/state?compact=true&zstd=1");
    relay.frame(FrameKind::Noise, 11, sealed).await;
    let compressed = editor.receive_data(&relay.noise(11).await).unwrap();
    assert_eq!(&compressed[..4], &[0x28, 0xB5, 0x2F, 0xFD]);
    let mut plain = Vec::new();
    zstd::stream::read::Decoder::new(compressed.as_slice())
        .unwrap()
        .read_to_end(&mut plain)
        .unwrap();
    assert!(compressed.len() < plain.len());
    let response: artisan_api::TunnelResponse = serde_json::from_slice(&plain).unwrap();
    assert_eq!((response.id.as_str(), response.status), ("u1", 200));

    let sealed = send_req(
        &mut editor,
        "s1",
        artisan_api::METHOD_SUBSCRIBE,
        "/events?since=0&deltas=true&zstd=1",
    );
    relay.frame(FrameKind::Noise, 11, sealed).await;
    let sub_ok: artisan_api::TunnelResponse =
        serde_json::from_slice(&editor.receive_data(&relay.noise(11).await).unwrap()).unwrap();
    assert_eq!((sub_ok.id.as_str(), sub_ok.status), ("s1", 200));

    let mut dec = zstd::stream::write::Decoder::new(Vec::new()).unwrap();
    let mut saw_hello = false;
    for _ in 0..8 {
        let stream_chunk = editor.receive_data(&relay.noise(11).await).unwrap();
        assert_eq!(stream_chunk[0], STREAM_ZSTD_PREFIX);
        dec.write_all(&stream_chunk[1..]).unwrap();
        dec.flush().unwrap();
        let buf = dec.get_mut();
        while buf.len() >= 4 {
            let frame_len = u32::from_be_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
            let event: serde_json::Value = serde_json::from_slice(&buf[4..4 + frame_len]).unwrap();
            buf.drain(..4 + frame_len);
            if event["$event"]["envelope"]["type"] == "hello" {
                saw_hello = true;
            }
        }
        if saw_hello {
            break;
        }
    }
    assert!(saw_hello, "streaming zstd relay delivered hello");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_direct_client_gets_answers_without_the_relay() {
    let mut direct = StubRelay::direct(PeerCheck::Answers).await;
    let mut editor = direct.handshake(7, &ADMITTED_CLIENT).await;
    let confirm = direct.noise(7).await;
    editor
        .receive_responder_confirm(&confirm, &public_key(&FORGE_SECRET))
        .expect("Forge proves its machine key on a direct connection too");
    let request = artisan_api::TunnelRequest {
        id: "d1".into(),
        method: "GET".into(),
        path: "/engines".into(),
        body: None,
    };
    let sealed = editor.seal(&serde_json::to_vec(&request).unwrap()).unwrap();
    direct.frame(FrameKind::Noise, 7, sealed).await;
    let answer = direct.noise(7).await;
    let response: artisan_api::TunnelResponse =
        serde_json::from_slice(&editor.receive_data(&answer).unwrap()).unwrap();
    assert_eq!((response.id.as_str(), response.status), ("d1", 200));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_direct_client_outside_the_account_is_shut_out() {
    let mut direct = StubRelay::direct(PeerCheck::Answers).await;
    let _editor = direct.handshake(9, &UNKNOWN_CLIENT).await;
    let refused = direct.binary().await;
    assert_eq!(
        (refused.kind, refused.channel.get(), refused.payload.len()),
        (FrameKind::Close, 9, 0),
        "a direct connection gets no Forge confirm without Core's admission"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_direct_client_cannot_speak_relay_control() {
    let mut direct = StubRelay::direct(PeerCheck::Answers).await;
    direct
        .control(serde_json::json!({"v": 1, "t": "ready", "role": "forge", "forge_online": true, "quota_remaining_bytes": 1}))
        .await;
    let ended = tokio::time::timeout(WAIT, direct.source.next())
        .await
        .expect("Forge ends the direct connection promptly");
    assert!(
        matches!(ended, None | Some(Ok(Ws::Close(_)) | Err(_))),
        "Forge drops a direct client that speaks Relay control, got {ended:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_editor_client_calls_forge_over_a_direct_carrier() {
    let core = stub_core(PeerCheck::Answers).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let shutdown = tokio_util::sync::CancellationToken::new();
    let serving = tokio::spawn(serve_direct(
        listener,
        Peer {
            machine_secret: FORGE_SECRET,
            account: ACCOUNT.into(),
            machine: MACHINE.into(),
            core: crate::core::CoreClient::new(core.url()).unwrap(),
            app: test_app(),
            stun_server: NO_STUN.to_owned(),
        },
        shutdown.clone(),
    ));
    let client = tokio::time::timeout(
        WAIT,
        artisan_account::relay_client::RelayClient::connect(
            artisan_account::relay_client::Carrier::Direct {
                endpoint: artisan_account::endpoint::Endpoint {
                    kind: artisan_account::endpoint::EndpointKind::Lan,
                    address: address.ip(),
                    port: address.port(),
                },
            },
            ACCOUNT,
            MACHINE,
            "rtk_unused_on_direct",
            &ADMITTED_CLIENT,
            &b64u(&public_key(&FORGE_SECRET)),
            artisan_account::CoreSessionClient::new(core.url()).unwrap(),
            artisan_account::SessionToken::new("session".into()),
        ),
    )
    .await
    .expect("the direct handshake finishes in time")
    .expect("the client opens a channel straight to Forge");
    let engines = client
        .raw_bytes("GET", "/engines", None, 1 << 20)
        .await
        .expect("Forge answers over the direct carrier");
    assert!(
        serde_json::from_slice::<serde_json::Value>(&engines)
            .unwrap()
            .is_array()
    );
    client.close_all();
    shutdown.cancel();
    serving
        .await
        .unwrap()
        .expect("the direct listener stops cleanly");
}

#[tokio::test]
async fn the_editor_reaches_forge_directly_past_a_dead_lan_address() {
    let core = stub_core(PeerCheck::Answers).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let live = listener.local_addr().unwrap();
    let dead = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .unwrap()
        .local_addr()
        .unwrap();
    let shutdown = tokio_util::sync::CancellationToken::new();
    let serving = tokio::spawn(serve_direct(
        listener,
        Peer {
            machine_secret: FORGE_SECRET,
            account: ACCOUNT.into(),
            machine: MACHINE.into(),
            core: crate::core::CoreClient::new(core.url()).unwrap(),
            app: test_app(),
            stun_server: NO_STUN.to_owned(),
        },
        shutdown.clone(),
    ));
    let endpoint = |kind, address: std::net::SocketAddr| artisan_account::endpoint::Endpoint {
        kind,
        address: address.ip(),
        port: address.port(),
    };
    let attempts = artisan_account::connector::ladder(
        &[
            endpoint(artisan_account::endpoint::EndpointKind::Lan, dead),
            endpoint(artisan_account::endpoint::EndpointKind::Overlay, live),
        ],
        Some("ws://127.0.0.1:9"),
    );
    let forge_key = b64u(&public_key(&FORGE_SECRET));
    let (carrier, client) = tokio::time::timeout(
        WAIT,
        artisan_account::connector::race(attempts, |carrier| {
            artisan_account::relay_client::RelayClient::connect(
                carrier,
                ACCOUNT,
                MACHINE,
                "rtk_unused_on_direct",
                &ADMITTED_CLIENT,
                &forge_key,
                artisan_account::CoreSessionClient::new(core.url()).unwrap(),
                artisan_account::SessionToken::new("session".into()),
            )
        }),
    )
    .await
    .expect("a path answers in time")
    .expect("the live direct address answers");
    assert_eq!(
        carrier,
        artisan_account::relay_client::Carrier::Direct {
            endpoint: endpoint(artisan_account::endpoint::EndpointKind::Overlay, live)
        }
    );
    client
        .raw_bytes("GET", "/engines", None, 1 << 20)
        .await
        .expect("Forge answers over the direct carrier");
    client.close_all();
    shutdown.cancel();
    serving
        .await
        .unwrap()
        .expect("the direct listener stops cleanly");
}

#[tokio::test]
async fn an_editor_moves_onto_a_punched_quic_path_and_keeps_talking_to_forge() {
    let core = stub_core(PeerCheck::Answers).await;
    let stun = stub_stun().await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let shutdown = tokio_util::sync::CancellationToken::new();
    let serving = tokio::spawn(serve_direct(
        listener,
        Peer {
            machine_secret: FORGE_SECRET,
            account: ACCOUNT.into(),
            machine: MACHINE.into(),
            core: crate::core::CoreClient::new(core.url()).unwrap(),
            app: test_app(),
            stun_server: stun.to_string(),
        },
        shutdown.clone(),
    ));
    let client = artisan_account::relay_client::RelayClient::connect(
        artisan_account::relay_client::Carrier::Direct {
            endpoint: artisan_account::endpoint::Endpoint {
                kind: artisan_account::endpoint::EndpointKind::Public,
                address: address.ip(),
                port: address.port(),
            },
        },
        ACCOUNT,
        MACHINE,
        "rtk_unused_on_direct",
        &ADMITTED_CLIENT,
        &b64u(&public_key(&FORGE_SECRET)),
        artisan_account::CoreSessionClient::new(core.url()).unwrap(),
        artisan_account::SessionToken::new("session".into()),
    )
    .await
    .expect("the client reaches Forge before punching");

    let forge = tokio::time::timeout(WAIT, client.punch(&stun.to_string()))
        .await
        .expect("the punch finishes in time")
        .expect("Forge and the Editor punch a QUIC path");

    assert!(matches!(
        client.carrier(),
        artisan_account::relay_client::Carrier::Punched { path } if path.forge() == forge
    ));
    let engines = client
        .raw_bytes("GET", "/engines", None, 1 << 20)
        .await
        .expect("Forge answers over the punched path");
    assert!(
        serde_json::from_slice::<serde_json::Value>(&engines)
            .unwrap()
            .is_array()
    );
    client.close_all();
    shutdown.cancel();
    serving
        .await
        .unwrap()
        .expect("the direct listener stops cleanly");
}
