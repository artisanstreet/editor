#![allow(
    clippy::unwrap_used,
    reason = "fixture HTTP and headers fail the test if missing"
)]

use axum::{
    Json, Router,
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use futures::{SinkExt as _, StreamExt as _};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use std::{net::Ipv4Addr, path::PathBuf, sync::Arc, time::Duration};
use tokio_tungstenite::tungstenite::{self, Message, client::IntoClientRequest as _};

const UPSTREAM_SESSION: &str = "test-core-session";

async fn serve(router: Router, listener: tokio::net::TcpListener) {
    axum::serve(listener, router).await.unwrap();
}

async fn listener() -> tokio::net::TcpListener {
    tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap()
}

fn preview_post(http: &reqwest::Client, origin: &str, path: &str) -> reqwest::RequestBuilder {
    http.post(format!("{origin}/v1/{path}"))
        .header("sec-fetch-site", "same-origin")
        .header(header::ORIGIN, origin)
        .header(header::CONTENT_TYPE, "application/json")
}

fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap()
}

fn value(response: &reqwest::Response, name: header::HeaderName) -> &str {
    response.headers().get(name).unwrap().to_str().unwrap()
}

fn cookie(response: &reqwest::Response, name: &str) -> String {
    let set = response
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .map(|value| value.to_str().unwrap())
        .find(|value| value.starts_with(name))
        .unwrap();
    assert!(
        set.contains("HttpOnly"),
        "OAuth credentials must be inaccessible to scripts"
    );
    assert!(
        set.contains("SameSite=Lax"),
        "the pending cookie must survive the top-level OAuth return"
    );
    set.split(';').next().unwrap().to_owned()
}

fn signed_in(headers: &HeaderMap) -> Response {
    if headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        != Some("Bearer test-core-session")
    {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    Json(json!({"account_id": "acct_test"})).into_response()
}

fn relay_closes() -> [Option<tungstenite::protocol::CloseFrame>; 3] {
    [
        Some(tungstenite::protocol::CloseFrame {
            code: 4002.into(),
            reason: "machine-revoked".into(),
        }),
        Some(tungstenite::protocol::CloseFrame {
            code: 4429.into(),
            reason: "quota-exceeded".into(),
        }),
        None,
    ]
}

fn leaving_thread() -> tungstenite::protocol::CloseFrame {
    tungstenite::protocol::CloseFrame {
        code: 1000.into(),
        reason: "leaving thread".into(),
    }
}

async fn expect_close(
    socket: &mut (impl futures::Stream<Item = tungstenite::Result<Message>> + Unpin),
    frame: Option<tungstenite::protocol::CloseFrame>,
) {
    let received = tokio::time::timeout(Duration::from_secs(2), socket.next())
        .await
        .unwrap();
    assert_eq!(
        received.unwrap().unwrap(),
        Message::Close(frame),
        "the gateway must preserve the close code and reason at both ends of the route"
    );
}

async fn echo_relay(listener: tokio::net::TcpListener) {
    for path in ["/v1/route/acct_test/mch_test", "/v1/fleet/acct_test"] {
        let (connection, _) = listener.accept().await.unwrap();
        #[expect(
            clippy::result_large_err,
            reason = "the websocket callback requires an ErrorResponse"
        )]
        let check = |request: &tungstenite::handshake::server::Request,
                     response: tungstenite::handshake::server::Response| {
            assert_eq!(
                request.uri().path(),
                path,
                "the bridge opens the correct upstream"
            );
            assert!(
                !request.headers().contains_key(header::COOKIE),
                "the browser cookie must stay in the preview"
            );
            assert!(
                !request.headers().contains_key(header::AUTHORIZATION),
                "the Core token must stay in the preview"
            );
            Ok(response)
        };
        let mut socket = tokio_tungstenite::accept_hdr_async(connection, check)
            .await
            .unwrap();
        for _ in 0..2 {
            let frame = socket.next().await.unwrap().unwrap();
            socket.send(frame).await.unwrap();
        }
        expect_close(&mut socket, Some(leaving_thread())).await;
        socket.flush().await.unwrap();
        for close in relay_closes() {
            let (connection, _) = listener.accept().await.unwrap();
            let mut closing = tokio_tungstenite::accept_async(connection).await.unwrap();
            closing.close(close.clone()).await.unwrap();
            expect_close(&mut closing, close).await;
        }
    }
}

fn relay_request(
    origin: &str,
    path: &str,
    from: &str,
    session: Option<&str>,
) -> tungstenite::handshake::client::Request {
    let base = origin.replacen("http://", "ws://", 1);
    let mut request = format!("{base}{path}").into_client_request().unwrap();
    request
        .headers_mut()
        .insert(header::ORIGIN, from.parse().unwrap());
    if let Some(session) = session {
        request
            .headers_mut()
            .insert(header::COOKIE, session.parse().unwrap());
    }
    request
}

#[tokio::test]
async fn the_hosted_relay_rejects_an_untrusted_certificate_without_losing_the_http_response() {
    let core = listener().await;
    let upstream = format!("http://{}", core.local_addr().unwrap());
    let _core = tokio::spawn(serve(passkey_routes(), core));
    let relay = listener().await;
    let address = relay.local_addr().unwrap();
    let data = tempfile::tempdir().unwrap();
    let (origin, _, _preview) = start_preview(
        &upstream,
        &format!("wss://{address}"),
        &data.path().join("sessions.json"),
    )
    .await;
    let signed = preview_post(&client(), &origin, "auth/passkey/finish")
        .body(json!({"request_id":"pkreq_ok"}).to_string())
        .send()
        .await
        .unwrap();
    let session = cookie(&signed, "artisan_editor_session=");
    let identity = artisan_api::tls::Identities::generate("relay").unwrap();
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(
        artisan_api::tls::server_config(&identity).unwrap(),
    ));
    let serve_relay = async {
        let (connection, _) = relay.accept().await.unwrap();
        acceptor
            .accept(connection)
            .await
            .expect_err("the preview rejects the test certificate");
    };
    let request = relay_request(&origin, "/v1/fleet/acct_test", &origin, Some(&session));
    let ((), result) = tokio::time::timeout(Duration::from_secs(10), async {
        tokio::join!(serve_relay, tokio_tungstenite::connect_async(request))
    })
    .await
    .unwrap();
    let tungstenite::Error::Http(response) = result.unwrap_err() else {
        panic!("the preview must return a gateway error");
    };
    assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
}

async fn check_relay(origin: &str, cookie: &str) {
    for route in ["/v1/route/acct_test/mch_test", "/v1/fleet/acct_test"] {
        let request = |account: &str, from: &str, session: Option<&str>| {
            relay_request(origin, &route.replace("acct_test", account), from, session)
        };
        for (attempt, status) in [
            (request("acct_test", origin, None), StatusCode::UNAUTHORIZED),
            (
                request("acct_other", origin, Some(cookie)),
                StatusCode::FORBIDDEN,
            ),
            (
                request("acct_test", "https://elsewhere.invalid", Some(cookie)),
                StatusCode::FORBIDDEN,
            ),
        ] {
            let error = tokio_tungstenite::connect_async(attempt).await.unwrap_err();
            let tungstenite::Error::Http(response) = error else {
                panic!("the bridge must reject this upgrade at the HTTP boundary");
            };
            assert_eq!(
                response.status(),
                status,
                "the bridge must enforce the browser session and origin"
            );
        }
        let (mut socket, _) =
            tokio_tungstenite::connect_async(request("acct_test", origin, Some(cookie)))
                .await
                .unwrap();
        for frame in [
            Message::Text("hello".into()),
            Message::Binary(vec![128; 256 * 1024 + 4].into()),
        ] {
            socket.send(frame.clone()).await.unwrap();
            let echo = tokio::time::timeout(Duration::from_secs(2), socket.next())
                .await
                .unwrap();
            assert_eq!(
                echo.unwrap().unwrap(),
                frame,
                "Relay frames must cross the bridge unchanged"
            );
        }
        socket.close(Some(leaving_thread())).await.unwrap();
        expect_close(&mut socket, Some(leaving_thread())).await;
        for close in relay_closes() {
            let (mut closing, _) =
                tokio_tungstenite::connect_async(request("acct_test", origin, Some(cookie)))
                    .await
                    .unwrap();
            expect_close(&mut closing, close).await;
        }
    }
    let (mut local, _) = tokio_tungstenite::connect_async(relay_request(
        origin,
        &format!("/v1/route/acct_test/{LOCAL_MACHINE}"),
        origin,
        Some(cookie),
    ))
    .await
    .unwrap();
    local.send(Message::Text("hello".into())).await.unwrap();
    let answer = tokio::time::timeout(Duration::from_secs(2), local.next())
        .await
        .unwrap();
    assert_eq!(
        answer.unwrap().unwrap(),
        Message::Text(LOCAL_FORGE_ANSWER.into()),
        "a route to this machine reaches the local Forge, not the hosted Relay"
    );
}

async fn check_preview_binding(origin: &str, cookie: &str, data: &std::path::Path) {
    let profile = || {
        client()
            .get(format!("{origin}/v1/me"))
            .header(header::COOKIE, cookie)
            .header("sec-fetch-site", "same-origin")
            .send()
    };
    let local = |account: &str| artisan_account::MachineAccount::Enrolled {
        key: artisan_account::MachineKeypair::generate().unwrap(),
        machine_id: LOCAL_MACHINE.to_owned(),
        account_id: account.to_owned(),
        email: None,
    };
    let path = data.join("ast_account.json");
    for account in ["acct_other", "acct_test"] {
        std::fs::write(&path, local(account).encode()).unwrap();
        let response = profile().await.unwrap();
        assert_eq!(
            response.status(),
            StatusCode::OK,
            "enrollment changes must leave the signed-in profile readable"
        );
        assert_eq!(
            response.headers()["x-artisan-fleet"],
            "1",
            "the preview advertises shared routing"
        );
        assert_eq!(
            response
                .headers()
                .get("x-artisan-local-machine")
                .map(|id| id.to_str().unwrap()),
            (account == "acct_test").then_some(LOCAL_MACHINE),
            "only an enrolled computer belonging to the session uses the local route"
        );
    }
    std::fs::remove_file(path).unwrap();
    let no_local = profile().await.unwrap();
    assert_eq!(
        no_local.headers()["x-artisan-fleet"],
        "1",
        "a missing local Forge still permits shared routing"
    );
    assert!(
        !no_local.headers().contains_key("x-artisan-local-machine"),
        "unenrolling must clear the local route"
    );
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "one OAuth session is followed from provider selection through logout"
)]
async fn oauth_callback_consumes_browser_state_and_keeps_core_credentials_server_side() {
    let core = listener().await;
    let core_origin = format!("http://{}", core.local_addr().unwrap());
    let got = Arc::new(std::sync::Mutex::new(Vec::new()));
    let redeems = Arc::clone(&got);
    let upstream = Router::new()
        .route(
            "/v1/auth/desktop/redeem",
            post(move |Json(body): Json<Value>| {
                let redeems = Arc::clone(&redeems);
                async move {
                    redeems.lock().unwrap().push(body);
                    (
                        [(
                            header::SET_COOKIE,
                            format!("ast_session={UPSTREAM_SESSION}; HttpOnly"),
                        )],
                        Json(json!({
                            "account_id": "acct_test",
                            "session_id": "sess_test",
                            "expires_at": "2030-01-01T00:00:00Z",
                            "totp_verified": false
                        })),
                    )
                }
            }),
        )
        .route(
            "/v1/me",
            get(|headers: HeaderMap| async move { signed_in(&headers) }),
        )
        .route(
            "/v1/sessions/current/revoke",
            post(|headers: HeaderMap| async move { signed_in(&headers) }),
        );
    let _core = tokio::spawn(serve(upstream, core));
    let upstream_socket = listener().await;
    let relay_origin = format!("ws://{}", upstream_socket.local_addr().unwrap());
    let relay_task = tokio::spawn(echo_relay(upstream_socket));
    let data = tempfile::tempdir().unwrap();
    let sessions = data.path().join("web-sessions.json");
    let (origin, port, _preview) = start_preview(&core_origin, &relay_origin, &sessions).await;
    let http = client();

    let blocked = http
        .get(format!("{origin}/oauth/start/github"))
        .send()
        .await
        .unwrap();
    assert_eq!(blocked.status(), StatusCode::FORBIDDEN);
    let start = http
        .get(format!("{origin}/oauth/start/github"))
        .header("sec-fetch-site", "same-origin")
        .send()
        .await
        .unwrap();
    assert_eq!(start.status(), StatusCode::SEE_OTHER);
    let pending = cookie(&start, "artisan_editor_pending");
    let authorization = reqwest::Url::parse(value(&start, header::LOCATION)).unwrap();
    let fields: std::collections::HashMap<_, _> =
        authorization.query_pairs().into_owned().collect();
    assert_eq!(authorization.path(), "/auth/desktop");
    assert_eq!(fields["provider"], "github");
    assert_eq!(fields["port"], port.to_string());

    let callback = format!(
        "{origin}/callback?code=approved-code&state={}",
        fields["state"]
    );
    let missing_cookie = http.get(&callback).send().await.unwrap();
    assert_eq!(missing_cookie.status(), StatusCode::BAD_REQUEST);
    let mismatched = http
        .get(format!("{origin}/callback?code=approved-code&state=other"))
        .header(header::COOKIE, &pending)
        .send()
        .await
        .unwrap();
    assert_eq!(mismatched.status(), StatusCode::BAD_REQUEST);
    assert!(
        got.lock().unwrap().is_empty(),
        "the invalid callback must not reach Core"
    );

    let complete = http
        .get(&callback)
        .header(header::COOKIE, &pending)
        .send()
        .await
        .unwrap();
    assert_eq!(complete.status(), StatusCode::SEE_OTHER);
    assert_eq!(value(&complete, header::LOCATION), "/");
    let session = cookie(&complete, "artisan_editor_session");
    assert!(
        !session.contains(UPSTREAM_SESSION),
        "the browser must not receive a Core bearer token"
    );
    {
        let redeems = got.lock().unwrap();
        let [request] = redeems.as_slice() else {
            panic!("Core must receive exactly one redemption");
        };
        assert_eq!(request["code"], "approved-code");
        let verifier = request["verifier"].as_str().unwrap();
        assert_eq!(
            URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes())),
            fields["challenge"]
        );
    }
    let replay = http
        .get(&callback)
        .header(header::COOKIE, pending)
        .send()
        .await
        .unwrap();
    assert_eq!(replay.status(), StatusCode::BAD_REQUEST);

    let me = format!("{origin}/v1/me");
    let blocked = http
        .get(&me)
        .header(header::COOKIE, &session)
        .header("sec-fetch-site", "cross-site")
        .send()
        .await
        .unwrap();
    assert_eq!(blocked.status(), StatusCode::FORBIDDEN);
    let account = http
        .get(&me)
        .header(header::COOKIE, &session)
        .header("sec-fetch-site", "same-origin")
        .send()
        .await
        .unwrap();
    assert_eq!(account.status(), StatusCode::OK);
    check_preview_binding(&origin, &session, data.path()).await;
    check_relay(&origin, &session).await;
    tokio::time::timeout(Duration::from_secs(2), relay_task)
        .await
        .unwrap()
        .unwrap();

    let (origin, _, _restarted) = start_preview(&core_origin, &relay_origin, &sessions).await;
    let me = format!("{origin}/v1/me");
    let restored = http
        .get(&me)
        .header(header::COOKIE, &session)
        .header("sec-fetch-site", "same-origin")
        .send()
        .await
        .unwrap();
    assert_eq!(
        restored.status(),
        StatusCode::OK,
        "a restarted Editor server keeps the browser signed in"
    );

    let logout = format!("{origin}/v1/sessions/current/revoke");
    let cross_origin = http
        .post(&logout)
        .header(header::COOKIE, &session)
        .header("sec-fetch-site", "same-origin")
        .header(header::ORIGIN, "http://elsewhere.invalid")
        .body("{}")
        .send()
        .await
        .unwrap();
    assert_eq!(cross_origin.status(), StatusCode::FORBIDDEN);

    let revoked = http
        .post(&logout)
        .header(header::COOKIE, &session)
        .header("sec-fetch-site", "same-origin")
        .header(header::ORIGIN, &origin)
        .body("{}")
        .send()
        .await
        .unwrap();
    assert_eq!(revoked.status(), StatusCode::OK);
    let expired = http
        .get(me)
        .header(header::COOKIE, &session)
        .header("sec-fetch-site", "same-origin")
        .send()
        .await
        .unwrap();
    assert_eq!(expired.status(), StatusCode::UNAUTHORIZED);

    let (origin, _, _after_sign_out) = start_preview(&core_origin, &relay_origin, &sessions).await;
    let forgotten = http
        .get(format!("{origin}/v1/me"))
        .header(header::COOKIE, session)
        .header("sec-fetch-site", "same-origin")
        .send()
        .await
        .unwrap();
    assert_eq!(
        forgotten.status(),
        StatusCode::UNAUTHORIZED,
        "signing out survives a restart"
    );
}

const LOCAL_MACHINE: &str = "mch_local";
const LOCAL_FORGE_ANSWER: &str = "answered by the local Forge";

async fn local_forge() -> std::net::SocketAddr {
    let forge = listener().await;
    let address = forge.local_addr().unwrap();
    let identity = artisan_api::tls::Identities::generate("forge").unwrap();
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(
        artisan_api::tls::server_config(&identity).unwrap(),
    ));
    tokio::spawn(async move {
        while let Ok((connection, _)) = forge.accept().await {
            let acceptor = acceptor.clone();
            tokio::spawn(async move {
                let stream = acceptor.accept(connection).await.unwrap();
                #[expect(
                    clippy::result_large_err,
                    reason = "tungstenite's handshake callback refuses with its own ErrorResponse"
                )]
                let answering =
                    |request: &tungstenite::handshake::server::Request,
                     response: tungstenite::handshake::server::Response| {
                        if request.uri().path() == format!("/v1/route/acct_test/{LOCAL_MACHINE}") {
                            Ok(response)
                        } else {
                            let mut refusal =
                                tungstenite::handshake::server::ErrorResponse::new(None);
                            *refusal.status_mut() = StatusCode::NOT_FOUND;
                            Err(refusal)
                        }
                    };
                let Ok(mut socket) = tokio_tungstenite::accept_hdr_async(stream, answering).await
                else {
                    return;
                };
                while let Some(Ok(_)) = socket.next().await {
                    socket
                        .send(Message::Text(LOCAL_FORGE_ANSWER.into()))
                        .await
                        .unwrap();
                }
            });
        }
    });
    address
}

async fn start_preview(
    core_origin: &str,
    relay_origin: &str,
    sessions: &std::path::Path,
) -> (String, u16, tokio::task::JoinHandle<()>) {
    let preview = listener().await;
    let port = preview.local_addr().unwrap().port();
    let app = editor_web::router(
        port,
        PathBuf::new(),
        core_origin.to_owned(),
        "https://artisan.st/auth".into(),
        relay_origin.to_owned(),
        editor_web::LocalForge {
            address: local_forge().await,
            enrollment: sessions.with_file_name("ast_account.json"),
        },
        sessions.to_owned(),
    )
    .unwrap();
    (
        format!("http://127.0.0.1:{port}"),
        port,
        tokio::spawn(serve(app, preview)),
    )
}

fn passkey_routes() -> Router {
    let require_session = |headers: HeaderMap| async move { signed_in(&headers) };
    Router::new()
        .route(
            "/v1/auth/passkey/options",
            post(|headers: HeaderMap| async move {
                assert!(
                    !headers.contains_key(header::AUTHORIZATION),
                    "a public challenge must not forward the saved token"
                );
                Json(json!({"challenge":"example"}))
            }),
        )
        .route(
            "/v1/auth/passkey/finish",
            post(|Json(answer): Json<Value>| async move {
                if answer["request_id"] != "pkreq_ok" {
                    return StatusCode::UNAUTHORIZED.into_response();
                }
                (
                    [(
                        header::SET_COOKIE,
                        format!("ast_session={UPSTREAM_SESSION}; HttpOnly"),
                    )],
                    Json(json!({"account_id":"acct_test","totp_verified":true})),
                )
                    .into_response()
            }),
        )
        .route(
            "/v1/account/passkeys",
            get(require_session).post(require_session),
        )
        .route("/v1/account/passkeys/options", post(require_session))
        .route("/v1/account/passkeys/{id}/revoke", post(require_session))
}

#[tokio::test]
async fn passkeys_open_a_private_session_and_management_cannot_bypass_it() {
    let core = listener().await;
    let upstream = format!("http://{}", core.local_addr().unwrap());
    let _core = tokio::spawn(serve(passkey_routes(), core));
    let data = tempfile::tempdir().unwrap();
    let (origin, _, server) =
        start_preview(&upstream, &upstream, &data.path().join("sessions.json")).await;
    let http = client();
    let request = |path: &str| preview_post(&http, &origin, path);
    let denied = request("account/passkeys/options")
        .body("{}")
        .send()
        .await
        .unwrap();
    assert_eq!(denied.status(), StatusCode::UNAUTHORIZED);
    let challenge = request("auth/passkey/options")
        .body("{}")
        .send()
        .await
        .unwrap();
    assert_eq!(challenge.status(), StatusCode::OK);
    let failed = request("auth/passkey/finish")
        .body("{}")
        .send()
        .await
        .unwrap();
    assert_eq!(failed.status(), StatusCode::UNAUTHORIZED);
    assert!(
        failed.headers().get(header::SET_COOKIE).is_none(),
        "a refused assertion must not set a cookie"
    );
    let signed = request("auth/passkey/finish")
        .body(json!({"request_id":"pkreq_ok"}).to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(signed.status(), StatusCode::OK);
    let session = cookie(&signed, "artisan_editor_session=");
    assert!(
        !session.contains(UPSTREAM_SESSION),
        "the browser must only see its local session key"
    );
    assert!(
        !signed.text().await.unwrap().contains(UPSTREAM_SESSION),
        "the response must not contain the Core token"
    );
    let list = http
        .get(format!("{origin}/v1/account/passkeys"))
        .header("sec-fetch-site", "same-origin")
        .header(header::COOKIE, &session)
        .send()
        .await
        .unwrap();
    assert_eq!(list.status(), StatusCode::OK);
    for action in ["options", "", "pky_A1/revoke"] {
        let path = format!("account/passkeys/{action}");
        let result = request(path.trim_end_matches('/'))
            .header(header::COOKIE, &session)
            .body("{}")
            .send()
            .await
            .unwrap();
        assert_eq!(result.status(), StatusCode::OK);
    }
    for path in [
        "account/passkeys/other/revoke",
        "account/passkeys/pky_id%2Fextra/revoke",
    ] {
        let result = request(path)
            .header(header::COOKIE, &session)
            .body("{}")
            .send()
            .await
            .unwrap();
        assert_eq!(result.status(), StatusCode::NOT_FOUND);
    }
    let foreign = http
        .post(format!("{origin}/v1/account/passkeys/pky_A1/revoke"))
        .header("sec-fetch-site", "cross-site")
        .header(header::ORIGIN, "https://elsewhere.test")
        .header(header::COOKIE, &session)
        .body("{}")
        .send()
        .await
        .unwrap();
    assert_eq!(foreign.status(), StatusCode::FORBIDDEN);
    server.abort();
}

#[tokio::test]
async fn using_a_saved_session_keeps_the_browser_signed_in_for_another_month() {
    let core = listener().await;
    let core_origin = format!("http://{}", core.local_addr().unwrap());
    let upstream = Router::new().route(
        "/v1/me",
        get(|headers: HeaderMap| async move { signed_in(&headers) }),
    );
    let _core = tokio::spawn(serve(upstream, core));
    let data = tempfile::tempdir().unwrap();
    let sessions = data.path().join("web-sessions.json");
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let hour = 60 * 60;
    std::fs::write(
        &sessions,
        json!({
            "nearly-idle": {"account": "acct_test", "token": UPSTREAM_SESSION, "expires_at": now + hour},
            "long-idle": {"account": "acct_test", "token": UPSTREAM_SESSION, "expires_at": now - hour},
        })
        .to_string(),
    )
    .unwrap();
    let (origin, _, _preview) = start_preview(&core_origin, "ws://127.0.0.1:9", &sessions).await;
    let me = |key: &str| {
        client()
            .get(format!("{origin}/v1/me"))
            .header(header::COOKIE, format!("artisan_editor_session={key}"))
            .header("sec-fetch-site", "same-origin")
            .send()
    };

    assert_eq!(me("nearly-idle").await.unwrap().status(), StatusCode::OK);
    assert_eq!(
        me("long-idle").await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
    let saved: Value = serde_json::from_slice(&std::fs::read(&sessions).unwrap()).unwrap();
    let expires = saved["nearly-idle"]["expires_at"].as_u64().unwrap();
    assert!(
        expires >= now + 29 * 24 * hour,
        "a session in use must be pushed a month out, got {} hours",
        (expires - now) / hour
    );
}

#[tokio::test]
async fn a_local_session_can_read_and_update_its_own_fleet_preferences() {
    let core = listener().await;
    let upstream = format!("http://{}", core.local_addr().unwrap());
    let route = get(|headers: HeaderMap| async move {
        assert_eq!(signed_in(&headers).status(), StatusCode::OK);
        Json(json!({"revision":2,"preferences":{"continue_after_restart":"false"}}))
    })
    .post(|headers: HeaderMap, Json(change): Json<Value>| async move {
        assert_eq!(signed_in(&headers).status(), StatusCode::OK);
        assert!(!headers.contains_key(header::COOKIE));
        assert_eq!(change["initialize"], false);
        Json(json!({"revision":3,"preferences":change["preferences"]}))
    });
    let service = tokio::spawn(serve(
        passkey_routes().route("/v1/config/fleet", route),
        core,
    ));
    let directory = tempfile::tempdir().unwrap();
    let (origin, _, preview) = start_preview(
        &upstream,
        &upstream,
        &directory.path().join("sessions.json"),
    )
    .await;
    let http = client();
    let path = format!("{origin}/v1/config/fleet");
    let read = || http.get(&path).header("sec-fetch-site", "same-origin");
    assert_eq!(
        read().send().await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
    let signed = http
        .post(format!("{origin}/v1/auth/passkey/finish"))
        .header("sec-fetch-site", "same-origin")
        .header(header::ORIGIN, &origin)
        .json(&json!({"request_id":"pkreq_ok"}))
        .send()
        .await
        .unwrap();
    let session = cookie(&signed, "artisan_editor_session=");
    let initial = read()
        .header(header::COOKIE, &session)
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    assert_eq!(initial["preferences"]["continue_after_restart"], "false");
    let models = json!({"example":{"description":"a".repeat(78_000)}}).to_string();
    let preferences = json!({"continue_after_restart":"true","model_customizations":models});
    let save = |sender: &str| {
        http.post(&path)
            .header("sec-fetch-site", "same-origin")
            .header(header::ORIGIN, sender)
            .header(header::COOKIE, &session)
            .json(&json!({"initialize":false,"preferences":preferences}))
    };
    let denied = http
        .post(format!("{origin}/v1/config/other"))
        .header("sec-fetch-site", "same-origin")
        .header(header::ORIGIN, &origin)
        .header(header::COOKIE, &session)
        .json(&preferences);
    for (attempt, status, code) in [
        (
            save("https://unrelated.test"),
            StatusCode::FORBIDDEN,
            "forbidden",
        ),
        (denied, StatusCode::NOT_FOUND, "not_found"),
    ] {
        let rejected = attempt.send().await.unwrap();
        assert_eq!(rejected.status(), status);
        assert_eq!(
            rejected.headers().get(header::CONNECTION),
            Some(&header::HeaderValue::from_static("close")),
            "the next save must not reuse an interrupted upload"
        );
        let failure: Value = serde_json::from_str(&rejected.text().await.unwrap()).unwrap();
        assert_eq!(failure["error"]["code"], code);
        let accepted = save(&origin)
            .send()
            .await
            .unwrap()
            .json::<Value>()
            .await
            .unwrap();
        assert_eq!(accepted, json!({"revision":3,"preferences":preferences}));
    }
    let other = http
        .get(format!("{origin}/v1/config/other"))
        .header("sec-fetch-site", "same-origin")
        .header(header::COOKIE, &session)
        .send()
        .await
        .unwrap();
    assert_eq!(other.status(), StatusCode::NOT_FOUND);
    preview.abort();
    service.abort();
}

async fn settings_upstream(
    axum::extract::OriginalUri(uri): axum::extract::OriginalUri,
    headers: HeaderMap,
    bytes: axum::body::Bytes,
) -> Response {
    if uri.path() == "/v1/auth/phone" {
        assert!(
            !headers.contains_key(header::AUTHORIZATION),
            "phone approval uses the sign-in challenge without forwarding an unrelated session"
        );
        return Json(json!({"active":null})).into_response();
    }
    let checked = signed_in(&headers);
    if !checked.status().is_success() {
        return checked;
    }
    Json(json!({"path":uri.path(), "bytes":bytes.len()})).into_response()
}

#[tokio::test]
async fn browser_settings_forward_changes_with_the_saved_session_and_end_it_on_disable() {
    let core = listener().await;
    let upstream = format!("http://{}", core.local_addr().unwrap());
    let _core = tokio::spawn(serve(passkey_routes().fallback(settings_upstream), core));
    let data = tempfile::tempdir().unwrap();
    let (origin, _, server) =
        start_preview(&upstream, &upstream, &data.path().join("sessions.json")).await;
    let http = client();
    let post = |path: &str| preview_post(&http, &origin, path);
    let signed = post("auth/passkey/finish")
        .body(json!({"request_id":"pkreq_ok"}).to_string())
        .send()
        .await
        .unwrap();
    let session = cookie(&signed, "artisan_editor_session=");
    let change = |path: &str| post(path).header(header::COOKIE, &session);
    let photo = json!({"avatar":"A".repeat(348_000)}).to_string();
    let updated = change("account/profile/avatar")
        .body(photo.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(updated.status(), StatusCode::OK);
    let result: Value = serde_json::from_str(&updated.text().await.unwrap()).unwrap();
    assert_eq!(result["bytes"], photo.len());
    for (path, payload) in [
        ("account/profile/phone", photo),
        ("account/profile/avatar", "A".repeat(450_000)),
        ("config/fleet", "A".repeat(1_100_000)),
    ] {
        let rejected = change(path).body(payload).send().await.unwrap();
        assert_eq!(rejected.status(), StatusCode::PAYLOAD_TOO_LARGE, "{path}");
        assert_eq!(
            rejected.headers().get(header::CONNECTION),
            Some(&header::HeaderValue::from_static("close")),
            "an interrupted HTTP/1 upload cannot carry the next settings change"
        );
        let failure: Value = serde_json::from_str(&rejected.text().await.unwrap()).unwrap();
        assert_eq!(failure["error"]["code"], "payload_too_large", "{path}");
        let edit = change("account/profile/name")
            .body("{}")
            .send()
            .await
            .unwrap();
        assert_eq!(edit.status(), StatusCode::OK, "edit after rejecting {path}");
    }
    for path in [
        "account/profile/name",
        "account/profile/username",
        "account/profile/phone",
        "account/sign-in-methods/email",
        "account/sign-in-methods/google/remove",
        "account/sign-in-methods/github/remove",
        "account/sign-in-methods/email/remove",
        "auth/totp/enroll",
        "auth/totp/verify",
        "auth/totp/disable",
        "account/deletion/request",
        "account/deletion/cancel",
    ] {
        let reply = change(path).body("{}").send().await.unwrap();
        assert_eq!(reply.status(), StatusCode::OK, "{path}");
        let received: Value = serde_json::from_str(&reply.text().await.unwrap()).unwrap();
        assert_eq!(received["path"], format!("/v1/{path}"));
        let signed_out = post(path).body("{}").send().await.unwrap();
        assert_eq!(signed_out.status(), StatusCode::UNAUTHORIZED, "{path}");
    }
    let phone = change("auth/phone").body("{}").send().await.unwrap();
    assert_eq!(phone.status(), StatusCode::OK);
    let machines = || {
        http.get(format!("{origin}/v1/machines"))
            .header("sec-fetch-site", "same-origin")
            .header(header::COOKIE, &session)
    };
    assert_eq!(machines().send().await.unwrap().status(), StatusCode::OK);
    let unknown = change("account/profile/delete").send().await.unwrap();
    assert_eq!(unknown.status(), StatusCode::NOT_FOUND);
    let disabled = change("account/disable").body("{}").send().await.unwrap();
    assert_eq!(disabled.status(), StatusCode::OK);
    assert_eq!(
        machines().send().await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
    server.abort();
}
