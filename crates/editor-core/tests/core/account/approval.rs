use artisan_account::remote::confirmation_code;
use axum::{
    Json, Router,
    http::{HeaderMap, StatusCode, header},
    routing::{get, post},
};
use editor_core::{
    AUTH_ORIGIN, Core,
    account::{AccountPhase, BrowserSignIn, passkeys::PasskeyPrompt},
    runtime::runtime,
};
use serde_json::{Value, json};
use test_support::{
    editor::core::signed_out_core,
    http::StubServer,
    wait::{LIVENESS, wait_until},
};

fn start(core: &mut Core) -> String {
    let url = core
        .account_mut()
        .begin_browser_sign_in(BrowserSignIn::ExistingSession, AUTH_ORIGIN)
        .expect("the browser should open");
    let link = url::Url::parse(&url).expect("the approval link is a URL");
    assert_eq!(
        link.path(),
        "/auth/device",
        "the link opens the approval screen"
    );
    let query = link
        .query_pairs()
        .collect::<std::collections::BTreeMap<_, _>>();
    assert_eq!(
        query["name"], "Artisan Editor",
        "the browser identifies the requesting app"
    );
    assert!(
        matches!(
            core.account().phase(),
            AccountPhase::DeviceApproval {code} if *code == confirmation_code(&query["challenge"])
        ),
        "the desktop must display the confirmation code from the browser link"
    );
    url
}

#[test]
fn a_browser_approval_opens_the_confirmed_account_without_a_provider_or_native_passkey() {
    let directory = tempfile::tempdir().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let service = Router::new()
        .route("/v1/auth/remote/redeem",post(move |Json(body): Json<Value>| async move {
            tx.send(body["verifier"].as_str().unwrap().to_owned()).unwrap();
            ([(header::SET_COOKIE,"ast_session=from-browser; HttpOnly; Path=/")],
            Json(json!({"outcome":"signed_in","session_id":"ses", "account_id":"acc", "expires_at":"2099-01-01T00:00:00Z", "totp_verified":true})))
        }))
        .route("/v1/me",get(|headers:HeaderMap| async move {
            assert_eq!(headers[header::AUTHORIZATION],"Bearer from-browser");
            Json(json!({"account_id":"acc","email":"owner@example.test","display_name":"Owner","totp_enrolled":false}))
        }));
    let server = runtime().block_on(StubServer::serve(service));
    let mut core = signed_out_core(server.url(), PasskeyPrompt::Unsupported, directory.path());
    let link = start(&mut core);
    let secret = rx.recv_timeout(LIVENESS).unwrap();
    assert!(
        !secret.is_empty() && !link.contains(&secret),
        "only Core receives the verifier"
    );
    wait_until("the approved account opens", LIVENESS, || {
        core.drain();
        core.account()
            .profile()
            .is_some_and(|profile| profile.email == "owner@example.test")
    });
    let stored = std::fs::read_to_string(directory.path().join("account.json")).unwrap();
    assert!(!stored.contains(&secret) && !stored.contains("from-browser"));
}

#[test]
fn retrying_after_cancel_or_a_failed_browser_launch_starts_a_fresh_approval() {
    let directory = tempfile::tempdir().unwrap();
    let service = Router::new().route(
        "/v1/auth/remote/redeem",
        post(|| async {
            (
                StatusCode::UNAUTHORIZED,
                Json(json!({"error":{"code":"unauthorized","message":"lapsed","request_id":"r"}})),
            )
        }),
    );
    let server = runtime().block_on(StubServer::serve(service));
    let mut core = signed_out_core(server.url(), PasskeyPrompt::Unsupported, directory.path());
    let cancelled = start(&mut core);
    core.account_mut().dismiss_error();
    assert!(matches!(
        core.account().phase(),
        AccountPhase::SignedOut { ended: None }
    ));
    let failed = start(&mut core);
    assert_ne!(cancelled, failed);
    core.account_mut()
        .browser_launch_failed(&std::io::Error::other("no handler"));
    core.drain();
    assert!(
        matches!(core.account().phase(), AccountPhase::Error{message} if message.contains("open your browser"))
    );
    let retry = start(&mut core);
    assert_ne!(retry, failed);
    wait_until("expired approval offers a new sign-in", LIVENESS, || {
        core.drain();
        matches!(core.account().phase(),AccountPhase::Error {message} if message.contains("expired"))
    });
}
