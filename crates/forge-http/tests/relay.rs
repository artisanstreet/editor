use super::tests::{ACCOUNT, MACHINE, app_in, app_with, ctx, test_app};
use super::*;
use artisan_account::NoiseChannel;
use artisan_account::endpoint::EndpointKind;
use artisan_account::relay_client::InitialTicket;
use base64::Engine as _;

#[path = "relay/eval.rs"]
mod eval;

type StubSink = WsSink;
type StubSource = WsSource;

pub(super) const FORGE_SECRET: [u8; 32] = [0x44; 32];
pub(super) const ADMITTED_CLIENT: [u8; 32] = [0x33; 32];
const UNKNOWN_CLIENT: [u8; 32] = [0x34; 32];
const WAIT: std::time::Duration = std::time::Duration::from_secs(15);

pub(super) fn public_key(secret: &[u8; 32]) -> [u8; 32] {
    ed25519_dalek::SigningKey::from_bytes(secret)
        .verifying_key()
        .to_bytes()
}

pub(super) fn forge_keys() -> artisan_account::ForgeKeys {
    artisan_account::ForgeKeys {
        ed25519: public_key(&FORGE_SECRET),
        ml_dsa: Some(artisan_account::MlDsaPair::beside_ed25519(&FORGE_SECRET).key()),
    }
}

pub(super) fn forge_ml_dsa_key() -> String {
    artisan_account::MlDsaPair::beside_ed25519(&FORGE_SECRET)
        .key()
        .encoded()
}

pub(super) fn b64u(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

#[derive(Clone, Copy)]
pub(super) enum PeerCheck {
    Answers,
    Direct,
    Hangs,
}

pub(super) async fn stub_core(check: PeerCheck) -> test_support::http::StubServer {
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
            let admitted = match check {
                PeerCheck::Answers => body.get("directTicketHash").is_none(),
                PeerCheck::Direct => {
                    use sha2::{Digest as _, Sha256};

                    body["directTicketHash"] == hex::encode(Sha256::digest("rtk_stub"))
                }
                PeerCheck::Hangs => unreachable!("a pending peer check never completes"),
            };
            if known && admitted {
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
    let (_dir, app) = test_app();
    let forge = serve_channel(Tunnel {
        ws_url: format!("wss://localhost:{port}/v1/route/{ACCOUNT}/{MACHINE}"),
        ticket: "rtk_forge".into(),
        peer: Peer {
            machine_secret: FORGE_SECRET,
            account: ACCOUNT.into(),
            machine: MACHINE.into(),
            core: crate::core::CoreClient::new("http://127.0.0.1:1")
                .expect("configure unused Core endpoint"),
            app,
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

fn direct_open() -> Vec<u8> {
    DirectTicketHash::from_ticket("rtk_stub").into_payload()
}

struct StubRelay {
    open_payload: Vec<u8>,
    sink: StubSink,
    source: StubSource,
    serve: tokio::task::JoinHandle<Result<(), ServeChannelError>>,
    _core: test_support::http::StubServer,
    _data: tempfile::TempDir,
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
        let (data, app) = test_app();
        let peer = Peer {
            machine_secret: FORGE_SECRET,
            account: ACCOUNT.into(),
            machine: MACHINE.into(),
            core: crate::core::CoreClient::new(core.url()).unwrap(),
            app,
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
            open_payload: direct_open(),
            sink: Box::pin(sink),
            source: Box::pin(source),
            serve,
            _core: core,
            _data: data,
        }
    }

    async fn admitted(check: PeerCheck) -> Self {
        let core = stub_core(check).await;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (data, app) = test_app();
        let serve = tokio::spawn(serve_channel(Tunnel {
            ws_url: format!("ws://{address}/v1/route/{ACCOUNT}/{MACHINE}"),
            ticket: "rtk_forge".into(),
            peer: Peer {
                machine_secret: FORGE_SECRET,
                account: ACCOUNT.into(),
                machine: MACHINE.into(),
                core: crate::core::CoreClient::new(core.url()).unwrap(),
                app,
                stun_server: NO_STUN.to_owned(),
            },
        }));
        let stream = tokio_tungstenite::accept_async(listener.accept().await.unwrap().0)
            .await
            .unwrap();
        let (sink, source) = stream.split();
        let mut relay = Self {
            open_payload: Vec::new(),
            sink: Box::pin(sink),
            source: Box::pin(source),
            serve,
            _core: core,
            _data: data,
        };
        let hello = relay.text().await;
        assert_eq!(
            hello,
            serde_json::json!({"v": 1, "ticket": "rtk_forge", "mcp": true})
        );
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
        self.frame(FrameKind::Open, channel, self.open_payload.clone())
            .await;
        let mut editor = NoiseChannel::initiator(
            artisan_account::KeyExchange::Hybrid,
            &[0x11_u8; 32],
            None,
            ctx(channel),
        )
        .unwrap();
        let mut first = Vec::new();
        editor.next_handshake_message(&mut first).unwrap();
        self.frame(FrameKind::Noise, channel, first).await;
        let second = self.noise(channel).await;
        editor.receive_handshake_message(&second).unwrap();
        let mut third = Vec::new();
        editor.next_handshake_message(&mut third).unwrap();
        self.frame(FrameKind::Noise, channel, third).await;
        let confirm = editor
            .emit_initiator_confirm(client, artisan_account::Attestation::WithMlDsa)
            .unwrap();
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
        .receive_responder_confirm(&confirm, &forge_keys())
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
    let mut other = NoiseChannel::initiator(
        artisan_account::KeyExchange::Hybrid,
        &[0x12_u8; 32],
        None,
        ctx(4),
    )
    .unwrap();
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
        .receive_responder_confirm(&confirm, &forge_keys())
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

pub(crate) const DESKTOP: &str = "mch_22222222222222222222222222";
pub(crate) const DESKTOP_SECRET: [u8; 32] = [0x55; 32];

pub(crate) const CONNECTED: &str = "app_44444444444444444444444444";

async fn account_core() -> test_support::http::StubServer {
    let machines = serde_json::json!({"machines": [
        {"id": DESKTOP, "label": "desktop", "public_key": {"kty": "OKP", "crv": "Ed25519", "x": b64u(&public_key(&DESKTOP_SECRET))}, "created_at": "2026-12-01T00:00:00.000Z", "revoked_at": null, "last_seen_at": null},
        {"id": MACHINE, "label": "Mac mini", "public_key": {"kty": "OKP", "crv": "Ed25519", "x": b64u(&public_key(&FORGE_SECRET))}, "ml_dsa_key": forge_ml_dsa_key(), "created_at": "2026-12-01T00:00:00.000Z", "revoked_at": null, "last_seen_at": null},
    ]});
    test_support::http::StubServer::serve(
        axum::Router::new()
            .route(
                "/v1/relay/peer",
                axum::routing::post(|| async {
                    axum::Json(serde_json::json!({"account_id": ACCOUNT}))
                }),
            )
            .route(
                "/v1/relay/ticket",
                axum::routing::post(|| async {
                    axum::Json(serde_json::json!({"ticket": "rtk_dial"}))
                }),
            )
            .route(
                "/v1/machines",
                axum::routing::get(move || {
                    let machines = machines.clone();
                    async move { axum::Json(machines) }
                }),
            )
            .route(
                "/v1/connections/confirm",
                axum::routing::post(|axum::Json(asked): axum::Json<serde_json::Value>| async move {
                    if asked["connection"] == CONNECTED {
                        Ok(axum::Json(serde_json::json!({"id": CONNECTED, "account_id": ACCOUNT, "name": "ChatGPT"})))
                    } else {
                        Err((
                            axum::http::StatusCode::NOT_FOUND,
                            axum::Json(serde_json::json!({"error": {"code": "not_found", "message": "not connected"}})),
                        ))
                    }
                }),
            ),
    )
    .await
}

async fn admit_side(listener: &tokio::net::TcpListener, role: &str) -> (StubSink, StubSource) {
    loop {
        let (connection, _) = listener.accept().await.unwrap();
        match authenticate_side(connection, role).await {
            Ok(side) => return side,
            Err(error) => tracing::warn!(role, %error, "a side left before it was admitted"),
        }
    }
}

async fn authenticate_side(
    connection: tokio::net::TcpStream,
    role: &str,
) -> Result<(StubSink, StubSource), tokio_tungstenite::tungstenite::Error> {
    let stream = tokio_tungstenite::accept_async(connection).await?;
    let (sink, source) = stream.split();
    let (mut sink, mut source): (StubSink, StubSource) = (Box::pin(sink), Box::pin(source));
    let next_text = async |source: &mut StubSource| loop {
        let message = tokio::time::timeout(WAIT, source.next())
            .await
            .unwrap()
            .ok_or(tokio_tungstenite::tungstenite::Error::ConnectionClosed)??;
        if let Ws::Text(text) = message
            && text.as_str() != RELAY_PING
        {
            return Ok::<_, tokio_tungstenite::tungstenite::Error>(
                serde_json::from_str::<serde_json::Value>(&text).unwrap(),
            );
        }
    };
    let hello = next_text(&mut source).await?;
    assert_eq!(hello["t"].as_str().unwrap_or("hello"), "hello", "{hello}");
    sink.send(Ws::Text(
        serde_json::json!({"v": 1, "t": "challenge", "nonce": "bm9uY2U", "timeout_ms": 10_000})
            .to_string()
            .into(),
    ))
    .await?;
    assert_eq!(next_text(&mut source).await?["t"], "authenticate");
    sink.send(Ws::Text(
        serde_json::json!({"v": 1, "t": "ready", "role": role, "forge_online": true, "quota_remaining_bytes": 1_000_000})
            .to_string()
            .into(),
    ))
    .await?;
    Ok((sink, source))
}

#[derive(serde::Deserialize)]
#[serde(tag = "_tag")]
enum FleetRequest {
    Open {
        route: u32,
        machine: String,
        ticket: String,
    },
    Authenticate {
        route: u32,
        sig: String,
    },
    Close {
        route: u32,
    },
}

async fn bridge(listener: tokio::net::TcpListener) {
    let (mut forge_sink, mut forge_source) = admit_side(&listener, "forge").await;
    let accept = async || {
        let (stream, _) = listener.accept().await.unwrap();
        tokio_tungstenite::accept_async(stream)
            .await
            .unwrap()
            .split()
    };
    let (mut client_sink, mut client_source) = accept().await;
    let mut routes = HashMap::<ChannelId, u32>::new();
    let mut redial = Box::pin(accept());
    loop {
        tokio::select! {
            redialed = &mut redial => {
                (client_sink, client_source) = redialed;
                redial.set(accept());
                routes.clear();
            }
            Some(Ok(message)) = forge_source.next() => match message {
                Ws::Binary(data) => {
                    let channel = Frame::decode(&data).unwrap().channel;
                    if let Some(route) = routes.get(&channel) {
                        let mut reply = route.to_be_bytes().to_vec();
                        reply.extend_from_slice(&data);
                        if client_sink.send(Ws::Binary(reply.into())).await.is_err() {
                            routes.clear();
                        }
                    }
                }
                Ws::Text(text) if text.as_str() == RELAY_PING => {
                    forge_sink.send(Ws::Text(RELAY_PONG.into())).await.unwrap();
                }
                Ws::Close(_) => return,
                Ws::Ping(_) | Ws::Pong(_) | Ws::Text(_) | Ws::Frame(_) => {}
            },
            Some(Ok(message)) = client_source.next() => match message {
                Ws::Binary(packet) => {
                    let (id, data) = packet.split_first_chunk::<4>().unwrap();
                    let channel = Frame::decode(data).unwrap().channel;
                    routes.insert(channel, u32::from_be_bytes(*id));
                    forge_sink.send(Ws::Binary(packet.slice(4..))).await.unwrap();
                }
                Ws::Text(text) if text.as_str() == RELAY_PING => {
                    client_sink.send(Ws::Text(RELAY_PONG.into())).await.unwrap();
                }
                Ws::Text(text) => {
                    let (route, reply) = match serde_json::from_str::<FleetRequest>(&text).unwrap() {
                        FleetRequest::Open { route, machine, ticket } => {
                            assert_eq!(machine, MACHINE);
                            assert_eq!(ticket, "rtk_dial");
                            (route, ServerFrame::Challenge { nonce: "bm9uY2U".into() })
                        }
                        FleetRequest::Authenticate { route, sig } => {
                            assert!(!sig.is_empty());
                            (route, ServerFrame::Ready { role: RelayRole::Client, forge_online: true, quota_remaining_bytes: 1_000_000, hop: RelayHop::Hosted })
                        }
                        FleetRequest::Close { route } => {
                            routes.retain(|_, id| *id != route);
                            continue;
                        }
                    };
                    let control = serde_json::json!({"_tag":"Control", "route":route, "text":serde_json::to_string(&reply).unwrap()});
                    client_sink.send(Ws::Text(control.to_string().into())).await.unwrap();
                }
                Ws::Close(_) => routes.clear(),
                Ws::Ping(_) | Ws::Pong(_) | Ws::Frame(_) => {}
            },
        }
    }
}

pub(crate) struct TwoMachines {
    pub(crate) desktop: crate::routes::App,
    pub(crate) mini: crate::routes::App,
    pub(crate) mini_project: artisan_api::ProjectId,
    pub(crate) caller: artisan_api::ThreadId,
    mcp: forge_mcp::ArtisanMcp,
    pub(crate) reach: forge_mcp::machines::Machines,
    pub(crate) core: test_support::http::StubServer,
    relay: tokio::task::JoinHandle<()>,
    serving: tokio::task::JoinHandle<Result<(), ServeChannelError>>,
    _data: [tempfile::TempDir; 2],
}

impl TwoMachines {
    pub(crate) fn unplug_the_mini(&self) {
        self.relay.abort();
        self.serving.abort();
    }
}

impl Drop for TwoMachines {
    fn drop(&mut self) {
        self.desktop.hub.shutdown();
        self.mini.hub.shutdown();
        self.relay.abort();
        self.serving.abort();
    }
}

pub(crate) async fn two_machines(
    mini: (tempfile::TempDir, crate::routes::App),
    engine: artisan_api::EngineId,
    caller: artisan_api::ThreadId,
) -> TwoMachines {
    linked_machines(test_app(), mini, engine, caller).await
}

async fn linked_machines(
    (desktop_dir, desktop): (tempfile::TempDir, crate::routes::App),
    (mini_dir, mini): (tempfile::TempDir, crate::routes::App),
    engine: artisan_api::EngineId,
    caller: artisan_api::ThreadId,
) -> TwoMachines {
    linked_project(
        (desktop_dir, desktop),
        (mini_dir, mini),
        engine,
        caller,
        "/home/sander/editor",
    )
    .await
}

async fn linked_project(
    (desktop_dir, desktop): (tempfile::TempDir, crate::routes::App),
    (mini_dir, mini): (tempfile::TempDir, crate::routes::App),
    engine: artisan_api::EngineId,
    caller: artisan_api::ThreadId,
    project: &str,
) -> TwoMachines {
    use artisan_api::{CreateProject, ProjectId};

    let core = account_core().await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();

    let mini_project = mini
        .hub
        .store()
        .create_project(CreateProject {
            id: ProjectId::new(),
            path: std::env::temp_dir().display().to_string(),
            name: Some("editor".into()),
        })
        .await
        .unwrap();
    let serving = tokio::spawn(serve_channel(Tunnel {
        ws_url: format!("ws://{address}/v1/route/{ACCOUNT}/{MACHINE}"),
        ticket: "rtk_forge".into(),
        peer: Peer {
            machine_secret: FORGE_SECRET,
            account: ACCOUNT.into(),
            machine: MACHINE.into(),
            core: crate::core::CoreClient::new(core.url()).unwrap(),
            app: mini.clone(),
            stun_server: NO_STUN.to_owned(),
        },
    }));
    let relay = tokio::spawn(bridge(listener));

    project_thread(&desktop, engine, &caller, project).await;
    let machines = forge_mcp::machines::Machines::enrolled(
        artisan_account::CoreMachineClient::new(
            core.url(),
            artisan_account::MachineCredential::new(ACCOUNT.into(), DESKTOP.into(), DESKTOP_SECRET),
        )
        .unwrap(),
        format!("ws://{address}"),
    );
    let mcp = forge_mcp::ArtisanMcp::new(desktop.hub.clone(), machines.clone());
    TwoMachines {
        desktop,
        mini,
        mini_project: mini_project.id,
        caller,
        mcp,
        reach: machines,
        core,
        relay,
        serving,
        _data: [desktop_dir, mini_dir],
    }
}

async fn project_thread(
    desktop: &crate::routes::App,
    engine: artisan_api::EngineId,
    caller: &artisan_api::ThreadId,
    project: &str,
) {
    use artisan_api::{CreateProject, CreateThread, EngineConfig, ProjectId};

    let desktop_project = desktop
        .hub
        .store()
        .create_project(CreateProject {
            id: ProjectId::new(),
            path: project.into(),
            name: Some("editor".into()),
        })
        .await
        .unwrap();
    desktop
        .hub
        .store()
        .create_thread(CreateThread {
            id: caller.clone(),
            project_id: desktop_project.id,
            config: EngineConfig::new(engine),
            title: Some("Plan the release".into()),
            parent_thread_id: None,
            spawned_by: None,
        })
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn browser_discovery_and_project_access_share_one_peer_connection() {
    #[derive(serde::Deserialize)]
    struct Projects {
        projects: Vec<artisan_api::Project>,
    }
    let machines = two_machines(
        test_app(),
        artisan_api::EngineId::Codex,
        artisan_api::ThreadId::new(),
    )
    .await;
    let others = machines.reach.others().await.unwrap();
    let [mini] = others.as_slice() else {
        panic!("expected just the Mac")
    };
    let reach = &machines.reach;
    let (browsers, workspace) = tokio::time::timeout(WAIT, async {
        tokio::try_join!(
            reach.call_alone::<Vec<forge_browser::PeerBrowser>>(
                mini,
                "GET",
                "/browsers",
                None,
                65536
            ),
            reach.call_alone::<Projects>(mini, "GET", "/state?compact=true", None, 65536),
        )
    })
    .await
    .unwrap()
    .unwrap();
    assert!(browsers.is_empty());
    assert_eq!(workspace.projects[0].id, machines.mini_project);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_starts_and_reads_a_thread_on_another_machine_of_its_account() {
    let machines = two_machines(
        test_app(),
        artisan_api::EngineId::Codex,
        artisan_api::ThreadId::new(),
    )
    .await;
    let TwoMachines {
        mini, mini_project, ..
    } = &machines;
    let call = async |name: &str, arguments: serde_json::Value| {
        text(&call_tool(&machines, name, arguments).await)
    };

    let hosts = call("list_hosts", serde_json::json!({})).await;
    assert!(
        hosts.contains("**desktop** · this thread's machine") && hosts.contains("**Mac mini**"),
        "{hosts}"
    );

    let started = call(
        "create_thread",
        serde_json::json!({"host": "mac mini", "title": "Build on the Mac", "prompt": "Run the macOS build"}),
    )
    .await;
    let link = started
        .split_whitespace()
        .find(|word| word.starts_with("artisan://thread/"))
        .expect(&started)
        .to_owned();
    let remote = artisan_api::ThreadId::from(link.rsplit('/').next().unwrap());
    assert_eq!(link, format!("artisan://thread/{MACHINE}/{remote}"));
    let thread = mini.hub.store().thread(&remote).await.unwrap().unwrap();
    assert_eq!(
        (thread.title.as_deref(), &thread.project_id),
        (Some("Build on the Mac"), mini_project)
    );

    let page = mini
        .hub
        .store()
        .transcript_page(
            &remote,
            None,
            artisan_api::ItemsQuery {
                before: None,
                after: None,
                limit: Some(50),
            },
        )
        .await
        .unwrap();
    let messages: Vec<(String, Option<String>, Option<String>)> = page
        .items
        .iter()
        .filter_map(|item| {
            let artisan_api::ItemKind::UserMessage { text, sender, .. } = &item.kind else {
                return None;
            };
            Some((
                text.inline().unwrap_or_default().to_owned(),
                sender.as_ref().and_then(|sender| sender.title.clone()),
                sender.as_ref().and_then(|sender| {
                    sender.machine.as_ref().map(|machine| machine.label.clone())
                }),
            ))
        })
        .collect();
    assert_eq!(
        messages,
        [(
            "Run the macOS build".to_owned(),
            Some("Plan the release".to_owned()),
            Some("desktop".to_owned())
        ),],
        "the prompt lands on the Mac, sent by the desktop agent"
    );

    let read = call("read_thread", serde_json::json!({"thread": link})).await;
    assert!(
        read.contains("Build on the Mac") && read.contains("Run the macOS build"),
        "{read}"
    );
}

use test_support::replay::Parked;

fn parked_in(
    dir: &std::path::Path,
) -> (crate::routes::App, tokio::sync::mpsc::UnboundedReceiver<()>) {
    let (harness, running) = Parked::install(dir);
    let hub = forge_runs::Hub::with_harness(
        forge_store::Store::open(dir).unwrap(),
        forge_engines::Engines::new(dir),
        dir.to_owned(),
        Arc::new(move |_| Arc::clone(&harness)),
    );
    (app_with(hub), running)
}

async fn working_machines(prompt: &str) -> (tokio::sync::mpsc::UnboundedReceiver<()>, TwoMachines) {
    let directory = tempfile::tempdir().unwrap();
    let (desktop, mut running) = parked_in(directory.path());
    let caller = artisan_api::ThreadId::new();
    let machines = linked_machines(
        (directory, desktop),
        test_app(),
        Parked::ENGINE,
        caller.clone(),
    )
    .await;
    machines
        .desktop
        .hub
        .send_message(
            &caller,
            artisan_api::SendMessage {
                draft: None,
                id: artisan_api::ItemId::new(),
                text: prompt.to_owned(),
                images: Vec::new(),
                config: None,
                steer: artisan_api::Steer::Queue,
            },
        )
        .await
        .unwrap();
    tokio::time::timeout(WAIT, running.recv())
        .await
        .unwrap()
        .unwrap();
    (running, machines)
}

async fn listening(app: &crate::routes::App) -> String {
    app.browsers.load().await.unwrap();
    let mut events = app.hub.store().subscribe();
    tokio::spawn(forge_browser::serve(
        app.browsers.clone(),
        app.shutdown.clone(),
        app.tasks.clone(),
    ));
    tokio::time::timeout(WAIT, async {
        loop {
            if let artisan_api::Browsers::Listening { address, .. } = app.browsers.browsers() {
                return address;
            }
            events.recv().await.unwrap();
        }
    })
    .await
    .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_drives_a_browser_paired_with_another_machine_of_its_account() {
    use forge_mcp::ToolSet as _;

    let (_running, machines) = working_machines("Open the dashboard").await;
    let caller = machines.caller.clone();

    let address = listening(&machines.mini).await;
    let code = machines.mini.browsers.pair_code().await.unwrap().code;
    let mut helium =
        test_support::browser::ExtensionStandIn::pair(&address, &code, "Helium on the Mac").await;
    let set = forge_browser::BrowserMcp::new(
        machines.desktop.hub.clone(),
        forge_browser::Peers::new(machines.reach.clone(), machines.desktop.browsers.clone()),
    );
    let call = |name: &'static str, arguments: serde_json::Value| {
        let (set, caller) = (set.clone(), caller.clone());
        tokio::spawn(async move { set.call(&caller, name, arguments).await })
    };
    let answered = |contents: Vec<forge_mcp::Content>| -> Vec<serde_json::Value> {
        contents
            .iter()
            .map(|content| match content {
                forge_mcp::Content::Text(text) => serde_json::from_str(text).unwrap(),
                forge_mcp::Content::Image { .. } => panic!("a picture where text was expected"),
            })
            .collect()
    };

    let opening = call("navigate", serde_json::json!({"url": "example.com"}));
    let asked = helium.hear().await;
    assert_eq!(
        (
            &asked["command"]["url"],
            &asked["thread"]["title"],
            &asked["thread"]["id"]
        ),
        (
            &"https://example.com".into(),
            &"Plan the release".into(),
            &caller.as_str().into()
        ),
        "{asked}"
    );
    helium
        .say(serde_json::json!({"type": "result", "id": asked["id"], "ok": {"tab": "t1", "url": "https://example.com/", "title": "Example", "status": 200}}))
        .await;
    let opened = answered(opening.await.unwrap().unwrap());
    assert_eq!(opened[0]["tab"], "t1", "{opened:?}");

    let clicking = call("click", serde_json::json!({"tab": "t1", "ref": "e3"}));
    let asked = helium.hear().await;
    assert_eq!(asked["command"]["ref"], "e3", "{asked}");
    helium
        .say(serde_json::json!({"type": "result", "id": asked["id"], "error": {"kind": "stale_ref", "message": "e3 is from an older snapshot; take a new snapshot"}}))
        .await;
    let refused = clicking.await.unwrap().unwrap_err();
    assert!(
        matches!(
            forge_mcp::ToolError::failure(&refused),
            forge_mcp::Failure::Refused(message) if message.contains("older snapshot") && message.contains("Mac mini")
        ),
        "{refused:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_uses_the_apps_of_the_computer_it_names() {
    use forge_mcp::ToolSet as _;

    let (_running, machines) = working_machines("Open the invoice").await;
    let caller = machines.caller.clone();
    let set = forge_computer::ComputerMcp::new(
        machines.desktop.hub.clone(),
        forge_computer::Computers::in_wsl(
            Arc::new(crate::desktop::place::WindowsComputer::named("Office")),
            machines.reach.clone(),
        ),
    );
    for (host, expected) in [
        (
            serde_json::json!({"host": "mac mini"}),
            "Mac mini: This Forge runs inside WSL",
        ),
        (
            serde_json::json!({}),
            "To use apps on Office, Artisan must be installed on Windows itself",
        ),
        (
            serde_json::json!({"host": "Studio"}),
            "No computer is called \"Studio\"",
        ),
    ] {
        let refused = set.call(&caller, "windows", host).await.unwrap_err();
        let forge_mcp::Failure::Refused(message) = forge_mcp::ToolError::failure(&refused) else {
            panic!("expected a refusal the agent can read, got {refused:?}");
        };
        assert!(message.contains(expected), "{message}");
    }
}

fn replaying_mini(
    dir: &std::path::Path,
    caller: &artisan_api::ThreadId,
) -> (crate::routes::App, test_support::replay::ReplayingEngine) {
    replaying_mini_saying(dir, caller, str::to_owned)
}

fn replaying_mini_saying(
    dir: &std::path::Path,
    caller: &artisan_api::ThreadId,
    edited: impl FnOnce(&str) -> String,
) -> (crate::routes::App, test_support::replay::ReplayingEngine) {
    let header = format!(
        "[A Claude Code agent in the Artisan thread \"Plan the release\" on desktop (artisan://thread/{DESKTOP}/{caller}) sent this message, not the user.]\n\nSay hello"
    );
    let escaped = |text: &str| {
        let quoted = serde_json::to_string(text).unwrap();
        quoted
            .strip_prefix('"')
            .and_then(|inner| inner.strip_suffix('"'))
            .unwrap()
            .to_owned()
    };
    let reply = std::fs::read_to_string(
        test_support::executable::package_dir()
            .join("../forge-engines/transcripts/replay/claude/reply.jsonl"),
    )
    .unwrap()
    .replace("Say hello", &escaped(&escaped(&header)));
    let engine = test_support::replay::ReplayingEngine::install_transcript(
        dir,
        "replay_engine",
        artisan_api::EngineId::Claude,
        &test_support::transcript::Transcript::parse(&edited(&reply)).unwrap(),
    );
    (app_in(dir.to_owned()), engine)
}

pub(crate) async fn quiet_side_queries(app: &crate::routes::App) {
    for key in [
        forge_runs::SUGGESTIONS_KEY,
        forge_runs::YOU_SHOULD_KNOW_KEY,
        forge_runs::SUMMARY_TITLES_KEY,
    ] {
        app.hub
            .store()
            .set_setting(key.to_owned(), serde_json::json!(false))
            .await
            .unwrap();
    }
}

async fn call_tool(
    machines: &TwoMachines,
    name: &str,
    arguments: serde_json::Value,
) -> serde_json::Value {
    let gateway = forge_runs::GatewayCaller {
        thread: machines.caller.clone(),
        ended: tokio_util::sync::CancellationToken::new(),
        acting: forge_runs::Acting::Run {
            stopped: tokio_util::sync::CancellationToken::new(),
        },
    };
    forge_mcp::server::handle(
        &machines.mcp,
        &gateway,
        serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": arguments}}),
    )
    .await
    .unwrap()
}

fn text(reply: &serde_json::Value) -> String {
    assert_ne!(reply["result"]["isError"], true, "{reply}");
    reply["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn agent_id(started: &str) -> String {
    started
        .split('`')
        .nth(1)
        .unwrap_or_else(|| panic!("no agent id in {started}"))
        .to_owned()
}

async fn spawn_on_the_mini(machines: &TwoMachines, background: bool) -> String {
    let started = text(
        &call_tool(
            machines,
            "spawn_agent",
            serde_json::json!({
                "host": "Mac mini",
                "task": "Greet from the Mac",
                "prompt": "Say hello",
                "background": background,
            }),
        )
        .await,
    );
    assert!(started.contains("on Mac mini"), "{started}");
    agent_id(&started)
}

#[tokio::test(flavor = "multi_thread")]
async fn waiting_for_an_agent_on_another_machine_returns_its_reply() {
    let caller = artisan_api::ThreadId::new();
    let dir = tempfile::tempdir().unwrap();
    let (mini, _engine) = replaying_mini(dir.path(), &caller);
    quiet_side_queries(&mini).await;
    let machines = two_machines((dir, mini), artisan_api::EngineId::Claude, caller).await;

    let agent = spawn_on_the_mini(&machines, false).await;
    let waited = text(
        &call_tool(
            &machines,
            "wait_for_agents",
            serde_json::json!({"agents": [agent], "timeout_seconds": 60}),
        )
        .await,
    );

    assert!(
        waited.contains("on Mac mini · done") && waited.contains("Hello from the replay."),
        "{waited}"
    );
    let item = machines
        .desktop
        .hub
        .store()
        .item(&artisan_api::ItemId::from(agent.as_str()))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(item.status, artisan_api::Status::Done);
    let listed = machines.desktop.hub.agents(&machines.caller).await.unwrap();
    assert_eq!(
        listed
            .iter()
            .map(|agent| (
                agent.machine.as_ref().map(|machine| machine.label.as_str()),
                agent.state
            ))
            .collect::<Vec<_>>(),
        [(Some("Mac mini"), artisan_api::AgentState::Done)]
    );
}

fn asking_a_colour_first(reply: &str) -> String {
    let input = serde_json::json!({"questions": [{
        "question": "Which colour do you prefer?",
        "header": "Colour",
        "options": [
            {"label": "Red", "description": "Warm"},
            {"label": "Blue", "description": "Cold"},
        ],
        "multiSelect": false,
    }]});
    let mut answered = input.clone();
    answered["answers"] = serde_json::json!({"Which colour do you prefer?": "Blue"});
    let session = "00000000-0000-4000-8000-00000000c1a0";
    let frames = [
        ("out", serde_json::json!({"type": "assistant", "message": {"id": "msg_ask", "role": "assistant", "model": "claude-haiku-5-5", "content": [{"type": "tool_use", "id": "toolu_ask", "name": "AskUserQuestion", "input": input}]}, "parent_tool_use_id": null, "session_id": session})),
        ("out", serde_json::json!({"type": "control_request", "request_id": "ask-colour", "request": {"subtype": "can_use_tool", "tool_name": "AskUserQuestion", "input": input, "tool_use_id": "toolu_ask"}})),
        ("in", serde_json::json!({"type": "control_response", "response": {"subtype": "success", "request_id": "ask-colour", "response": {"behavior": "allow", "updatedInput": answered}}})),
    ]
    .map(|(kind, frame)| serde_json::json!({"kind": kind, "text": frame.to_string()}).to_string());
    let mut lines: Vec<&str> = reply.lines().collect();
    let at = lines
        .iter()
        .position(|line| line.contains("msg_reply"))
        .unwrap();
    lines.splice(at..at, frames.iter().map(String::as_str));
    lines.join("\n")
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_on_another_machine_asks_the_thread_that_started_it() {
    let caller = artisan_api::ThreadId::new();
    let dir = tempfile::tempdir().unwrap();
    let (mini, _engine) = replaying_mini_saying(dir.path(), &caller, asking_a_colour_first);
    quiet_side_queries(&mini).await;
    let machines = two_machines((dir, mini), artisan_api::EngineId::Claude, caller).await;

    let agent = spawn_on_the_mini(&machines, false).await;
    let wait = serde_json::json!({"agents": [agent], "timeout_seconds": 60});
    let asked = text(&call_tool(&machines, "wait_for_agents", wait.clone()).await);
    assert!(
        asked.contains("Which colour do you prefer?") && asked.contains("Blue: Cold"),
        "{asked}"
    );
    let question = asked
        .split("Question `")
        .nth(1)
        .and_then(|rest| rest.split('`').next())
        .unwrap();
    let row = machines
        .desktop
        .hub
        .store()
        .item(&artisan_api::ItemId::from(agent.as_str()))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.status, artisan_api::Status::Running);

    text(
        &call_tool(
            &machines,
            "answer_agent",
            serde_json::json!({"agent": agent, "question": question, "answers": ["blue"]}),
        )
        .await,
    );
    let done = text(&call_tool(&machines, "wait_for_agents", wait).await);
    assert!(
        done.contains("done") && done.contains("Hello from the replay."),
        "{done}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_background_agent_on_another_machine_reports_back_to_the_thread_that_started_it() {
    let caller = artisan_api::ThreadId::new();
    let dir = tempfile::tempdir().unwrap();
    let (mini, _engine) = replaying_mini(dir.path(), &caller);
    quiet_side_queries(&mini).await;
    let machines = two_machines((dir, mini), artisan_api::EngineId::Claude, caller).await;

    spawn_on_the_mini(&machines, true).await;

    let desktop = machines.desktop.hub.clone();
    let caller = machines.caller.clone();
    test_support::wait::eventually(
        "the Mac agent's report to reach the desktop thread",
        std::time::Duration::from_secs(60),
        || {
            let desktop = desktop.clone();
            let caller = caller.clone();
            async move {
                let page = desktop
                    .store()
                    .transcript_page(
                        &caller,
                        None,
                        artisan_api::ItemsQuery {
                            before: None,
                            after: None,
                            limit: Some(50),
                        },
                    )
                    .await
                    .unwrap();
                page.items.iter().any(|item| {
                    let artisan_api::ItemKind::UserMessage { text, .. } = &item.kind else {
                        return false;
                    };
                    text.inline().is_some_and(|text| {
                        text.contains("(Claude Code, ")
                            && text.contains("finished")
                            && text.contains("Hello from the replay.")
                    })
                })
            }
        },
    )
    .await;
    tokio::join!(desktop.stop(WAIT), machines.mini.hub.stop(WAIT));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_direct_client_outside_the_account_is_shut_out() {
    let mut direct = StubRelay::direct(PeerCheck::Direct).await;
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
    let mut direct = StubRelay::direct(PeerCheck::Direct).await;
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
async fn bulk_content_and_legacy_previews_fit_the_same_tunnel() {
    use artisan_api::{
        CONTENT_RANGE_BYTES, ContentRange, ContentRef, CreateProject, CreateThread, EngineConfig,
        EngineId, ItemId, ItemKind, ProjectId, RESOURCE_RANGE_BYTES, Status, TUNNEL_BODY_MAX_BYTES,
        ThreadId,
    };
    let dir = tempfile::tempdir().unwrap();
    let app = app_in(dir.path().to_owned());
    let store = app.hub.store();
    let project = store
        .create_project(CreateProject {
            id: ProjectId::new(),
            path: "/bulk".into(),
            name: None,
        })
        .await
        .unwrap();
    let thread = store
        .create_thread(CreateThread {
            id: ThreadId::new(),
            project_id: project.id,
            config: EngineConfig::new(EngineId::Codex),
            title: None,
            parent_thread_id: None,
            spawned_by: None,
        })
        .await
        .unwrap();
    let text = "\0".repeat(RESOURCE_RANGE_BYTES);
    let source = ContentRef::from_text(&text);
    store
        .upsert_item(forge_store::NewItem {
            id: ItemId::new(),
            thread_id: thread.id,
            run_id: None,
            parent_id: None,
            native_id: None,
            status: Status::Done,
            kind: ItemKind::AssistantMessage {
                text: text.clone().into(),
                phase: artisan_api::Phase::Final,
            },
        })
        .await
        .unwrap();
    let core = stub_core(PeerCheck::Direct).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let shutdown = tokio_util::sync::CancellationToken::new();
    let serving = tokio::spawn(serve_direct(
        listener,
        Peer {
            app,
            ..direct_test_peer(&core).1
        },
        shutdown.clone(),
    ));
    let client = tokio::time::timeout(WAIT, direct_client(&core, EndpointKind::Lan, address))
        .await
        .unwrap()
        .unwrap();
    for (query, size) in [
        (String::new(), CONTENT_RANGE_BYTES as usize),
        (
            format!("?offset=0&limit={CONTENT_RANGE_BYTES}"),
            CONTENT_RANGE_BYTES as usize,
        ),
        (
            format!("?offset=0&limit={RESOURCE_RANGE_BYTES}"),
            RESOURCE_RANGE_BYTES,
        ),
    ] {
        let path = format!("/content/{}{query}", source.id);
        let bytes = client
            .raw_bytes("GET", &path, None, TUNNEL_BODY_MAX_BYTES)
            .await
            .unwrap();
        let page: ContentRange = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(page.id, source.id);
        assert_eq!(page.total, source.bytes);
        assert_eq!(page.end, size as u64);
        assert!(
            page.text == text.get(..size).unwrap(),
            "all escaped bytes survive the tunnel"
        );
    }
    client.close_all();
    shutdown.cancel();
    serving.await.unwrap().unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn the_editor_client_calls_forge_over_a_direct_carrier() {
    let core = stub_core(PeerCheck::Direct).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let shutdown = tokio_util::sync::CancellationToken::new();
    let (_dir, app) = test_app();
    let serving = tokio::spawn(serve_direct(
        listener,
        Peer {
            machine_secret: FORGE_SECRET,
            account: ACCOUNT.into(),
            machine: MACHINE.into(),
            core: crate::core::CoreClient::new(core.url()).unwrap(),
            app,
            stun_server: NO_STUN.to_owned(),
        },
        shutdown.clone(),
    ));
    let client = tokio::time::timeout(WAIT, direct_client(&core, EndpointKind::Lan, address))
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
    tokio::time::timeout(WAIT, async {
        let mut stream = client.subscribe("/events?view=sidebar").await.unwrap();
        assert!(
            stream.supports_push(),
            "a subscribed Editor can leave delivery to this Forge"
        );
        drop(core);
        for view in ["activity", "sidebar", "activity"] {
            stream = client
                .subscribe_reusing(&format!("/events?view={view}"), Some(stream))
                .await
                .unwrap();
            let hello = stream.next_event(WAIT).await.unwrap().unwrap();
            assert!(matches!(hello.event, artisan_api::Event::Hello { .. }));
            if view == "activity" {
                let summary = stream.next_event(WAIT).await.unwrap().unwrap();
                assert!(matches!(summary.event, artisan_api::Event::Activity { .. }));
            }
        }
    })
    .await
    .expect("changing views keeps the authenticated channel, even without Core");
    client.close_all();
    shutdown.cancel();
    serving
        .await
        .unwrap()
        .expect("the direct listener stops cleanly");
}

#[tokio::test]
async fn the_editor_reaches_forge_directly_past_a_dead_lan_address() {
    let core = stub_core(PeerCheck::Direct).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let live = listener.local_addr().unwrap();
    let dead = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .unwrap()
        .local_addr()
        .unwrap();
    let shutdown = tokio_util::sync::CancellationToken::new();
    let (_dir, app) = test_app();
    let serving = tokio::spawn(serve_direct(
        listener,
        Peer {
            machine_secret: FORGE_SECRET,
            account: ACCOUNT.into(),
            machine: MACHINE.into(),
            core: crate::core::CoreClient::new(core.url()).unwrap(),
            app,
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
            endpoint(EndpointKind::Lan, dead),
            endpoint(EndpointKind::Overlay, live),
        ],
        Some("ws://127.0.0.1:9"),
    );
    let forge_key = b64u(&public_key(&FORGE_SECRET));
    let forge_ml_dsa_key = forge_ml_dsa_key();
    let mut ticket = InitialTicket::Issued {
        ticket: "rtk_reserved_for_the_first_attempt",
        cnf_secret: &ADMITTED_CLIENT,
    };
    let (carrier, client) = tokio::time::timeout(
        WAIT,
        artisan_account::connector::race(attempts, |carrier| {
            artisan_account::relay_client::RelayClient::connect(
                carrier,
                ACCOUNT,
                MACHINE,
                ticket.take(),
                artisan_account::network::EnrolledKeys {
                    ed25519_x: &forge_key,
                    ml_dsa: Some(&forge_ml_dsa_key),
                },
                artisan_account::relay_client::TicketIssuer::Person {
                    core: artisan_account::CoreSessionClient::new(core.url()).unwrap(),
                    session: artisan_account::SessionToken::new("session".into()),
                },
            )
        }),
    )
    .await
    .expect("a path answers in time")
    .expect("the live direct address answers");
    assert_eq!(
        carrier,
        artisan_account::relay_client::Carrier::Direct {
            endpoint: endpoint(EndpointKind::Overlay, live)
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
    let core = stub_core(PeerCheck::Direct).await;
    let stun = stub_stun().await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let shutdown = tokio_util::sync::CancellationToken::new();
    let (_dir, app) = test_app();
    let serving = tokio::spawn(serve_direct(
        listener,
        Peer {
            machine_secret: FORGE_SECRET,
            account: ACCOUNT.into(),
            machine: MACHINE.into(),
            core: crate::core::CoreClient::new(core.url()).unwrap(),
            app: crate::routes::App {
                shutdown: shutdown.clone(),
                ..app
            },
            stun_server: stun.to_string(),
        },
        shutdown.clone(),
    ));
    let client = direct_client(&core, EndpointKind::Public, address)
        .await
        .expect("the client reaches Forge before punching");

    let previous = client.carrier();
    let stun = stun.to_string();
    let mut upgrade = std::pin::pin!(client.punch(&stun));
    let forge = tokio::time::timeout(
        WAIT,
        std::future::poll_fn(|cx| {
            let opening = upgrade.as_mut().poll(cx);
            if opening.is_pending() {
                assert_eq!(
                    client.carrier(),
                    previous,
                    "an unconfirmed path must not take over other calls"
                );
            }
            opening
        }),
    )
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
    shutdown.cancel();
    serving
        .await
        .unwrap()
        .expect("the direct listener stops cleanly");
    test_support::wait::eventually(
        "the Editor to retire the stopped Forge's punched path",
        WAIT,
        || async { client.carrier() == previous },
    )
    .await;
    client.close_all();
}

async fn direct_client(
    core: &test_support::http::StubServer,
    kind: EndpointKind,
    address: std::net::SocketAddr,
) -> Result<
    artisan_account::relay_client::RelayClient,
    artisan_account::relay_client::ConnectRelayError,
> {
    artisan_account::relay_client::RelayClient::connect(
        artisan_account::relay_client::Carrier::Direct {
            endpoint: artisan_account::endpoint::Endpoint {
                kind,
                address: address.ip(),
                port: address.port(),
            },
        },
        ACCOUNT,
        MACHINE,
        InitialTicket::Issued {
            ticket: "rtk_stub",
            cnf_secret: &ADMITTED_CLIENT,
        },
        artisan_account::network::EnrolledKeys {
            ed25519_x: &b64u(&public_key(&FORGE_SECRET)),
            ml_dsa: Some(&forge_ml_dsa_key()),
        },
        artisan_account::relay_client::TicketIssuer::Person {
            core: artisan_account::CoreSessionClient::new(core.url()).unwrap(),
            session: artisan_account::SessionToken::new("session".into()),
        },
    )
    .await
}

const PING_POLICY: DirectPolicy = DirectPolicy {
    max_connections: 4,
    per_peer: 4,
    auth_deadline: std::time::Duration::from_secs(5),
    ping_interval: std::time::Duration::from_millis(80),
    pong_timeout: std::time::Duration::from_millis(120),
    ..DirectPolicy::DEFAULT
};

async fn direct_server(
    core: &test_support::http::StubServer,
    policy: DirectPolicy,
) -> (
    std::net::SocketAddr,
    tokio_util::sync::CancellationToken,
    tokio::task::JoinHandle<Result<(), ServeDirectError>>,
) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let shutdown = tokio_util::sync::CancellationToken::new();
    let (directory, peer) = direct_test_peer(core);
    let stopped = shutdown.clone();
    let serving = tokio::spawn(async move {
        let _directory = directory;
        serve_direct_with(listener, peer, stopped, policy).await
    });
    (address, shutdown, serving)
}

fn direct_test_peer(core: &test_support::http::StubServer) -> (tempfile::TempDir, Peer) {
    let (dir, app) = test_app();
    let peer = Peer {
        machine_secret: FORGE_SECRET,
        account: ACCOUNT.into(),
        machine: MACHINE.into(),
        core: crate::core::CoreClient::new(core.url()).unwrap(),
        app,
        stun_server: NO_STUN.to_owned(),
    };
    (dir, peer)
}

async fn authenticate_direct_socket(
    sink: &mut StubSink,
    source: &mut StubSource,
    channel: u16,
    client: &[u8; 32],
) -> NoiseChannel {
    let send_frame = async |sink: &mut StubSink, kind: FrameKind, payload: Vec<u8>| {
        let frame = Frame {
            kind,
            channel: ChannelId::new(channel).unwrap(),
            payload,
        };
        sink.send(Ws::Binary(frame.encode().into())).await.unwrap();
    };
    let next_noise = async |source: &mut StubSource| loop {
        let message = tokio::time::timeout(WAIT, source.next())
            .await
            .expect("Forge answered the handshake in time")
            .expect("Forge kept the direct socket open during handshake")
            .expect("reading Forge's direct frame");
        match message {
            Ws::Binary(bytes) => {
                let frame = Frame::decode(&bytes).unwrap();
                assert_eq!(
                    (frame.kind, frame.channel.get()),
                    (FrameKind::Noise, channel)
                );
                return frame.payload;
            }
            Ws::Ping(_) | Ws::Pong(_) | Ws::Frame(_) => {}
            other @ (Ws::Text(_) | Ws::Close(_)) => {
                panic!("unexpected WebSocket frame during handshake: {other:?}")
            }
        }
    };

    send_frame(sink, FrameKind::Open, direct_open()).await;
    let mut editor = NoiseChannel::initiator(
        artisan_account::KeyExchange::Hybrid,
        &[0x11_u8; 32],
        None,
        ctx(channel),
    )
    .unwrap();
    let mut first = Vec::new();
    editor.next_handshake_message(&mut first).unwrap();
    send_frame(sink, FrameKind::Noise, first).await;
    let second = next_noise(source).await;
    editor.receive_handshake_message(&second).unwrap();
    let mut third = Vec::new();
    editor.next_handshake_message(&mut third).unwrap();
    send_frame(sink, FrameKind::Noise, third).await;
    let confirm = editor
        .emit_initiator_confirm(client, artisan_account::Attestation::WithMlDsa)
        .unwrap();
    send_frame(sink, FrameKind::Noise, confirm).await;
    let reply = next_noise(source).await;
    editor
        .receive_responder_confirm(&reply, &forge_keys())
        .expect("Forge proves its machine key on a direct connection");
    editor
}

#[tokio::test]
async fn an_idle_unauthenticated_direct_websocket_is_closed_after_its_auth_deadline() {
    let core = stub_core(PeerCheck::Direct).await;
    let policy = DirectPolicy {
        max_connections: 4,
        per_peer: 1,
        ..DirectPolicy::DEFAULT
    };
    let (address, shutdown, serving) = direct_server(&core, policy).await;

    let (stream, _) = tokio_tungstenite::connect_async(format!("ws://{address}"))
        .await
        .expect("idle client upgrades its direct WebSocket");
    let (_sink, mut source) = stream.split();
    tokio::time::pause();
    tokio::time::advance(policy.auth_deadline).await;
    tokio::time::resume();
    let ended = tokio::time::timeout(std::time::Duration::from_secs(3), source.next())
        .await
        .expect("Forge closes an idle unauthenticated direct WebSocket after auth_deadline");
    assert!(
        matches!(ended, None | Some(Ok(Ws::Close(_)) | Err(_))),
        "expected closed direct WebSocket after auth deadline, got {ended:?}"
    );

    let client = tokio::time::timeout(WAIT, direct_client(&core, EndpointKind::Lan, address))
        .await
        .expect("direct handshake finishes in time")
        .expect("a legitimate client connects after the idle peer timed out");
    let engines = client
        .raw_bytes("GET", "/engines", None, 1 << 20)
        .await
        .expect("Forge answers the legitimate client");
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

#[tokio::test(flavor = "multi_thread")]
async fn one_peer_cannot_exhaust_direct_connections_for_a_legitimate_client() {
    let core = stub_core(PeerCheck::Direct).await;
    let socket = socket2::Socket::new(
        socket2::Domain::IPV6,
        socket2::Type::STREAM,
        Some(socket2::Protocol::TCP),
    )
    .unwrap();
    socket.set_only_v6(false).unwrap();
    socket
        .bind(&std::net::SocketAddr::from((std::net::Ipv6Addr::UNSPECIFIED, 0)).into())
        .unwrap();
    socket.listen(128).unwrap();
    socket.set_nonblocking(true).unwrap();
    let listener = tokio::net::TcpListener::from_std(socket.into()).unwrap();
    let port = listener.local_addr().unwrap().port();
    let shutdown = tokio_util::sync::CancellationToken::new();
    let policy = DirectPolicy {
        max_connections: 64,
        per_peer: crate::handshakes::PER_PEER,
        ..DirectPolicy::DEFAULT
    };
    let (_dir, peer) = direct_test_peer(&core);
    let serving = tokio::spawn(serve_direct_with(listener, peer, shutdown.clone(), policy));

    let mut stalled = Vec::with_capacity(policy.per_peer);
    for _ in 0..policy.per_peer {
        let (stream, _) = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{port}"))
            .await
            .expect("peer can open up to per_peer unauthenticated direct sockets");
        stalled.push(stream);
    }

    let refused = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{port}")).await;
    assert!(
        refused.is_err(),
        "a single peer must be capped at per_peer unauthenticated direct sockets"
    );

    let client = tokio::time::timeout(
        WAIT,
        direct_client(
            &core,
            EndpointKind::Lan,
            std::net::SocketAddr::new(std::net::Ipv6Addr::LOCALHOST.into(), port),
        ),
    )
    .await
    .expect("the second peer connects in time")
    .expect("one peer's unauthenticated flood must not exhaust DIRECT_CONNECTIONS");
    let engines = client
        .raw_bytes("GET", "/engines", None, 1 << 20)
        .await
        .expect("Forge answers the second peer over direct carrier");
    assert!(
        serde_json::from_slice::<serde_json::Value>(&engines)
            .unwrap()
            .is_array()
    );

    drop(stalled);
    client.close_all();
    shutdown.cancel();
    serving
        .await
        .unwrap()
        .expect("the direct listener stops cleanly");
}

#[tokio::test(flavor = "multi_thread")]
async fn authenticating_a_direct_connection_releases_its_unauthenticated_peer_slot() {
    let core = stub_core(PeerCheck::Direct).await;
    let policy = DirectPolicy {
        max_connections: 4,
        per_peer: 1,
        ..DirectPolicy::DEFAULT
    };
    let (address, shutdown, serving) = direct_server(&core, policy).await;

    let (first, _) = tokio_tungstenite::connect_async(format!("ws://{address}"))
        .await
        .unwrap();
    let (first_sink, first_source) = first.split();
    let (mut first_sink, mut first_source): (StubSink, StubSource) =
        (Box::pin(first_sink), Box::pin(first_source));
    let _editor =
        authenticate_direct_socket(&mut first_sink, &mut first_source, 1, &ADMITTED_CLIENT).await;

    let (_second, _) = tokio_tungstenite::connect_async(format!("ws://{address}"))
        .await
        .expect("verified connection releases its unauthenticated per-peer slot");

    let third = tokio_tungstenite::connect_async(format!("ws://{address}")).await;
    assert!(
        third.is_err(),
        "an unauthenticated connection still enforces the per-peer cap"
    );

    shutdown.cancel();
    serving
        .await
        .unwrap()
        .expect("the direct listener stops cleanly");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_direct_connection_that_ignores_pings_is_closed_after_pong_timeout() {
    let core = stub_core(PeerCheck::Direct).await;
    let policy = PING_POLICY;
    let (address, shutdown, serving) = direct_server(&core, policy).await;

    let (dead, _) = tokio_tungstenite::connect_async(format!("ws://{address}"))
        .await
        .unwrap();
    let (dead_sink, dead_source) = dead.split();
    let (mut dead_sink, mut dead_source): (StubSink, StubSource) =
        (Box::pin(dead_sink), Box::pin(dead_source));
    let _dead_editor =
        authenticate_direct_socket(&mut dead_sink, &mut dead_source, 1, &ADMITTED_CLIENT).await;

    tokio::time::sleep(
        policy.ping_interval + policy.pong_timeout + std::time::Duration::from_millis(200),
    )
    .await;
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        loop {
            match dead_source.next().await {
                None | Some(Ok(Ws::Close(_)) | Err(_)) => return,
                Some(Ok(_)) => {}
            }
        }
    })
    .await
    .expect("Forge closes a direct connection that fails to answer pings");

    shutdown.cancel();
    serving
        .await
        .unwrap()
        .expect("the direct listener stops cleanly");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_authenticated_direct_connection_stays_alive_while_answering_pings() {
    let core = stub_core(PeerCheck::Direct).await;
    let (address, shutdown, serving) = direct_server(&core, PING_POLICY).await;

    let (live, _) = tokio_tungstenite::connect_async(format!("ws://{address}"))
        .await
        .unwrap();
    let (live_sink, live_source) = live.split();
    let (mut live_sink, mut live_source): (StubSink, StubSource) =
        (Box::pin(live_sink), Box::pin(live_source));
    let _live_editor =
        authenticate_direct_socket(&mut live_sink, &mut live_source, 2, &ADMITTED_CLIENT).await;
    let close = Frame {
        kind: FrameKind::Close,
        channel: ChannelId::new(2).unwrap(),
        payload: Vec::new(),
    };
    live_sink
        .send(Ws::Binary(close.encode().into()))
        .await
        .unwrap();

    let mut pongs_sent = 0_usize;
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        while pongs_sent < 2 {
            let message = live_source
                .next()
                .await
                .expect("live direct socket stays open while answering pings")
                .expect("reading ping from Forge");
            if let Ws::Ping(data) = message {
                live_sink.send(Ws::Pong(data)).await.unwrap();
                pongs_sent += 1;
            }
        }
    })
    .await
    .expect("Forge sent at least two pings and kept the live connection open");

    let mut editor =
        authenticate_direct_socket(&mut live_sink, &mut live_source, 3, &ADMITTED_CLIENT).await;
    let request = artisan_api::TunnelRequest {
        id: "alive-1".into(),
        method: "GET".into(),
        path: "/engines".into(),
        body: None,
    };
    let sealed = editor.seal(&serde_json::to_vec(&request).unwrap()).unwrap();
    let frame = Frame {
        kind: FrameKind::Noise,
        channel: ChannelId::new(3).unwrap(),
        payload: sealed,
    };
    live_sink
        .send(Ws::Binary(frame.encode().into()))
        .await
        .unwrap();
    let answer = tokio::time::timeout(WAIT, async {
        loop {
            match live_source.next().await.unwrap().unwrap() {
                Ws::Binary(bytes) => {
                    let frame = Frame::decode(&bytes).unwrap();
                    assert_eq!((frame.kind, frame.channel.get()), (FrameKind::Noise, 3));
                    return frame.payload;
                }
                Ws::Ping(data) => {
                    live_sink.send(Ws::Pong(data)).await.unwrap();
                }
                Ws::Text(_) | Ws::Pong(_) | Ws::Close(_) | Ws::Frame(_) => {}
            }
        }
    })
    .await
    .expect("Forge answered on the live direct connection");
    let response: artisan_api::TunnelResponse =
        serde_json::from_slice(&editor.receive_data(&answer).unwrap()).unwrap();
    assert_eq!((response.id.as_str(), response.status), ("alive-1", 200));

    shutdown.cancel();
    serving
        .await
        .unwrap()
        .expect("the direct listener stops cleanly");
}

#[tokio::test(flavor = "multi_thread")]
async fn daemon_finds_connected_projects_and_respects_the_receiving_computers_policy() {
    use artisan_api::daemon::ENABLED;
    use serde_json::{Value, json};
    let mut machines = two_machines(
        test_app(),
        artisan_api::EngineId::Codex,
        artisan_api::ThreadId::new(),
    )
    .await;
    machines.caller = artisan_api::ProjectId::scratch().conversation();
    let remote = machines.mini_project.conversation();
    for (app, thread) in [
        (&machines.desktop, &machines.caller),
        (&machines.mini, &remote),
    ] {
        let store = app.hub.store();
        store
            .set_setting(ENABLED.to_owned(), true.into())
            .await
            .unwrap();
        test_support::wait::while_progressing(
            "the personal and project assistants",
            WAIT,
            || store.head(),
            || async { store.thread(thread).await.unwrap() },
        )
        .await;
    }
    let found: Value = serde_json::from_str(&text(
        &call_tool(&machines, "daemon_projects", json!({})).await,
    ))
    .unwrap();
    let project = &found["destinations"][1];
    assert_eq!(
        project,
        &json!({"host":MACHINE,"projects":[{"name":"editor","project":machines.mini_project}]})
    );
    let request = json!({
        "project":machines.mini_project,
        "host":MACHINE,
        "task":"Review",
        "prompt":"Check the change."
    });
    let denied = call_tool(&machines, "daemon_task", request.clone()).await;
    assert_eq!(denied["result"]["isError"], true, "{denied}");
    assert!(
        denied["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("installed model"),
        "{denied}"
    );
    machines
        .mini
        .hub
        .store()
        .set_setting(ENABLED.into(), false.into())
        .await
        .unwrap();
    let declined = call_tool(&machines, "daemon_task", request).await;
    assert!(
        declined["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Daemon is off"),
        "{declined}"
    );
    let found: Value = serde_json::from_str(&text(
        &call_tool(&machines, "daemon_projects", json!({})).await,
    ))
    .unwrap();
    assert_eq!(found["destinations"].as_array().unwrap().len(), 1);
    assert!(
        machines
            .desktop
            .hub
            .agents(&machines.caller)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn an_app_core_does_not_confirm_is_answered_without_reaching_the_tools() {
    let mut relay = StubRelay::admitted(PeerCheck::Answers).await;
    relay
        .control(serde_json::json!({
            "v": 1,
            "t": "mcp",
            "id": "call-1",
            "connection": "app_unknown",
            "message": {"jsonrpc": "2.0", "id": 7, "method": "tools/list"},
        }))
        .await;

    let answer = relay.text().await;

    assert_eq!(
        (&answer["t"], &answer["id"], &answer["reply"]["id"]),
        (
            &serde_json::json!("mcp_reply"),
            &serde_json::json!("call-1"),
            &serde_json::json!(7)
        )
    );
    assert_eq!(answer["reply"]["error"]["code"], -32001, "{answer}");
    assert!(answer["reply"].get("result").is_none(), "{answer}");
}
