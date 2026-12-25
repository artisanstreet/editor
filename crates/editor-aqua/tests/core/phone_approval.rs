use axum::{
    Json, Router,
    extract::State,
    http::{StatusCode, header},
    response::{IntoResponse as _, Response},
    routing::{get, post},
};
use editor_aqua::core::account::{Challenge, PhoneWait, SecondFactor};
use editor_aqua::core::{AccountPhase, Core, EditorFiles, Services};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use test_support::http::StubServer;

const SETTLED_WITHIN: Duration = Duration::from_secs(20);

#[derive(Default)]
struct Script {
    phone: Vec<&'static str>,
    checks: usize,
    finalized: Vec<Value>,
}

type Shared = Arc<Mutex<Script>>;

async fn request() -> Json<Value> {
    Json(json!({
        "request_id": "logreq_1",
        "request_secret": "secret",
        "expires_at": "2099-01-01T00:00:00Z",
    }))
}

async fn status() -> Json<Value> {
    Json(json!({
        "request_id": "logreq_1",
        "status": "email_approved",
        "totp_required": true,
        "phone": true,
        "email": "you@example.invalid",
        "expires_at": "2099-01-01T00:00:00Z",
    }))
}

async fn phone(State(script): State<Shared>, Json(body): Json<Value>) -> Response {
    assert_eq!(
        body,
        json!({"id": "logreq_1", "secret": "secret"}),
        "the phone check names the sign-in"
    );
    let mut script = script.lock().expect("the script");
    script.checks += 1;
    let state = if script.phone.len() > 1 {
        script.phone.remove(0)
    } else {
        script.phone[0]
    };
    if state == "gone" {
        return (
            StatusCode::GONE,
            Json(json!({"error": {"code": "gone", "message": "no", "request_id": "r"}})),
        )
            .into_response();
    }
    Json(json!({"active": {
        "id": "approval-0123456789",
        "state": state,
        "expires_at": "2099-01-01T00:00:00Z",
        "label": "Pixel",
        "totp_enabled": false,
    }}))
    .into_response()
}

async fn finalize(State(script): State<Shared>, Json(body): Json<Value>) -> Response {
    let mut script = script.lock().expect("the script");
    script.finalized.push(body.clone());
    let accepted =
        body["phoneApproval"] == "approval-0123456789" || body["recoveryCode"] == "AST-1";
    if !accepted {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({"error": {"code": "forbidden", "message": "no", "request_id": "r"}})),
        )
            .into_response();
    }
    (
        [(header::SET_COOKIE, "ast_session=acct_1; Path=/; HttpOnly")],
        Json(json!({
            "session_id": "sess_1",
            "account_id": "acct_1",
            "expires_at": "2099-01-01T00:00:00Z",
            "totp_verified": true,
        })),
    )
        .into_response()
}

async fn unavailable() -> StatusCode {
    StatusCode::SERVICE_UNAVAILABLE
}

fn signing_in(phone_states: &[&'static str]) -> (tempfile::TempDir, StubServer, Core, Shared) {
    let script: Shared = Arc::new(Mutex::new(Script {
        phone: phone_states.to_vec(),
        ..Script::default()
    }));
    let server = editor_aqua::core::runtime::runtime().block_on(StubServer::serve(
        Router::new()
            .route("/v1/auth/magic/request", post(request))
            .route("/v1/auth/magic/status", post(status))
            .route("/v1/auth/phone", post(phone))
            .route("/v1/auth/magic/finalize", post(finalize))
            .route("/v1/me", get(unavailable))
            .with_state(Arc::clone(&script)),
    ));
    let directory = tempfile::tempdir().expect("a directory");
    let services = Services::new(
        server.url(),
        editor_aqua::core::Ae::new(test_support::editor::account::ScriptedAe::new(|args| {
            Err(editor_aqua::core::ae::AeError::Failed {
                command: args.join(" "),
                detail: "no ae".to_owned(),
            })
        })),
        editor_aqua::core::RelayRoute::Off,
        editor_aqua::core::Clock::system(),
        editor_aqua::core::Wsl::new(test_support::editor::wsl::RecordedWsl),
    );
    let mut core = Core::with_services(
        EditorFiles {
            dir: directory.path().to_owned(),
        },
        services,
    )
    .expect("a core");
    core.account_mut()
        .request_link("you@example.invalid", "Test".into());
    (directory, server, core, script)
}

fn wait_for(core: &mut Core, what: &str, reached: impl Fn(&AccountPhase) -> bool) {
    let deadline = Instant::now() + SETTLED_WITHIN;
    while !reached(core.account().phase()) {
        assert!(
            Instant::now() < deadline,
            "{what}: {:?}",
            core.account().phase()
        );
        core.drain_with(|_, _| {});
        std::thread::yield_now();
    }
}

fn shows(wait: &PhoneWait) -> impl Fn(&AccountPhase) -> bool + '_ {
    move |phase| {
        matches!(
            phase,
            AccountPhase::EmailApproved { approval, .. }
                if approval.challenge == Challenge::Phone(wait.clone())
        )
    }
}

#[test]
fn a_sign_in_approved_on_the_phone_finishes_without_a_code() {
    let (_directory, _server, mut core, script) = signing_in(&["pending", "approved"]);
    wait_for(
        &mut core,
        "the request shows on the phone",
        shows(&PhoneWait::Showing {
            label: "Pixel".into(),
            code: "approval-012".into(),
            authenticator: false,
        }),
    );
    wait_for(
        &mut core,
        "the phone's approval finishes the sign-in",
        |phase| matches!(phase, AccountPhase::Restoring),
    );
    let script = script.lock().expect("the script");
    assert_eq!(
        script.finalized,
        [json!({
            "requestId": "logreq_1",
            "requestSecret": "secret",
            "phoneApproval": "approval-0123456789",
        })]
    );
}

#[test]
fn a_declined_phone_stops_asking_and_a_recovery_code_still_signs_in() {
    let (_directory, _server, mut core, script) = signing_in(&["declined"]);
    wait_for(
        &mut core,
        "the declined approval shows",
        shows(&PhoneWait::Declined),
    );
    let checks = script.lock().expect("the script").checks;
    core.account_mut()
        .finish_sign_in(Some(SecondFactor::Recovery("wrong".into())));
    wait_for(&mut core, "the wrong code is rejected", |phase| {
        matches!(
            phase,
            AccountPhase::EmailApproved {
                rejected: Some(_),
                ..
            }
        )
    });
    core.account_mut()
        .finish_sign_in(Some(SecondFactor::Recovery("AST-1".into())));
    wait_for(&mut core, "the recovery code signs in", |phase| {
        matches!(phase, AccountPhase::Restoring)
    });
    let script = script.lock().expect("the script");
    assert_eq!(checks, 1, "a decline ends the phone check");
    assert_eq!(script.finalized.len(), 2);
    assert_eq!(script.finalized[1]["recoveryCode"], "AST-1");
    assert_eq!(script.finalized[1].get("phoneApproval"), None);
}

#[test]
fn a_phone_request_core_no_longer_knows_shows_as_expired_and_a_recovery_code_still_signs_in() {
    let (_directory, _server, mut core, _script) = signing_in(&["gone"]);
    wait_for(
        &mut core,
        "the expired request shows",
        shows(&PhoneWait::Expired),
    );
    core.account_mut()
        .finish_sign_in(Some(SecondFactor::Recovery("AST-1".into())));
    wait_for(&mut core, "the recovery code signs in", |phase| {
        matches!(phase, AccountPhase::Restoring)
    });
}
