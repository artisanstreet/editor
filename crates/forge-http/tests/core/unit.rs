use super::*;
use axum::Router;
use axum::routing::{get, post};

async fn enroll(body: axum::body::Bytes) -> impl axum::response::IntoResponse {
    let request: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(request["label"], "server-forge");
    assert!(request["proof"].as_str().is_some());
    axum::Json(serde_json::json!({
        "enrollment_id": "enr_00000000000000000000000001",
        "code": "ABCDEFGH",
        "expires_at": "2026-10-26T20:10:00.000Z",
        "key_fingerprint": "fp",
    }))
}

async fn status(
    headers: axum::http::HeaderMap,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> impl axum::response::IntoResponse {
    assert_eq!(id, "enr_00000000000000000000000001");
    for name in [
        "x-ast-machine",
        "x-ast-timestamp",
        "x-ast-nonce",
        "authorization",
    ] {
        assert!(
            headers.contains_key(name),
            "missing machine proof header {name}"
        );
    }
    let authorization = headers["authorization"].to_str().unwrap();
    assert!(authorization.starts_with("AST-Machine "));
    axum::Json(serde_json::json!({
        "enrollment_id": "enr_00000000000000000000000001",
        "status": "claimed",
        "account_id": "acct_00000000000000000000000000",
        "email": "op@example.invalid",
        "display_name": "Op",
        "expires_at": "2026-10-26T20:10:00.000Z",
    }))
}

async fn confirm(
    headers: axum::http::HeaderMap,
    body: axum::body::Bytes,
) -> impl axum::response::IntoResponse {
    let enrollment_id = "enr_00000000000000000000000001";
    assert_eq!(headers["x-ast-machine"], enrollment_id);
    let timestamp = headers["x-ast-timestamp"]
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    let nonce = headers["x-ast-nonce"].to_str().unwrap();
    let signature = headers["authorization"]
        .to_str()
        .unwrap()
        .strip_prefix("AST-Machine ")
        .unwrap();
    let keypair = artisan_account::MachineKeypair::from_secret([0x21_u8; 32]).unwrap();
    artisan_account::verify_machine_proof(&artisan_account::MachineProof {
        public: keypair.public(),
        body: &body,
        timestamp_sec: timestamp,
        nonce_b64u: nonce,
        method: "POST",
        path_and_query: "/v1/machines/enrollments/confirm",
        signature_b64u: signature,
        now_sec: now_sec(),
    })
    .unwrap();
    let request: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(request["enrollmentId"], enrollment_id);
    assert_eq!(request["accountId"], "acct_00000000000000000000000000");
    let confirmation = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(request["confirmation"].as_str().unwrap())
        .unwrap();
    let binding = enrollment_confirm_body(
        enrollment_id,
        "acct_00000000000000000000000000",
        &keypair.public_b64u(),
    );
    assert!(artisan_account::verify_enrollment_proof(
        keypair.public(),
        &binding,
        &confirmation,
    ));
    axum::Json(serde_json::json!({
        "machine_id": "mch_11111111111111111111111111",
        "account_id": "acct_00000000000000000000000000",
    }))
}

fn proven_by_the_machine(headers: &axum::http::HeaderMap, path: &str, body: &[u8]) {
    let keypair = artisan_account::MachineKeypair::from_secret([0x21_u8; 32]).unwrap();
    assert_eq!(headers["x-ast-machine"], "mch_11111111111111111111111111");
    assert_eq!(headers["content-type"], "application/json");
    artisan_account::verify_machine_proof(&artisan_account::MachineProof {
        public: keypair.public(),
        body,
        timestamp_sec: headers["x-ast-timestamp"]
            .to_str()
            .unwrap()
            .parse()
            .unwrap(),
        nonce_b64u: headers["x-ast-nonce"].to_str().unwrap(),
        method: "POST",
        path_and_query: path,
        signature_b64u: headers["authorization"]
            .to_str()
            .unwrap()
            .strip_prefix("AST-Machine ")
            .unwrap(),
        now_sec: now_sec(),
    })
    .unwrap();
}

async fn relay_ticket(
    headers: axum::http::HeaderMap,
    body: axum::body::Bytes,
) -> impl axum::response::IntoResponse {
    proven_by_the_machine(&headers, "/v1/relay/ticket", &body);
    axum::Json(serde_json::json!({
        "ticket": "rtk_forge-ticket",
        "expires_at": "2026-10-26T20:05:00.000Z",
        "relay_url": "wss://relay.test",
        "quota": {"plan": "free"},
    }))
}

async fn relay_peer(
    headers: axum::http::HeaderMap,
    body: axum::body::Bytes,
) -> axum::response::Response {
    use axum::response::IntoResponse as _;
    proven_by_the_machine(&headers, "/v1/relay/peer", &body);
    let request: serde_json::Value = serde_json::from_slice(&body).unwrap();
    let admitted = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode([0x07_u8; 32]);
    if request["cnfPubX"] == admitted.as_str() {
        axum::Json(serde_json::json!({"account_id": "acct_00000000000000000000000000"}))
            .into_response()
    } else {
        (
            axum::http::StatusCode::FORBIDDEN,
            axum::Json(serde_json::json!({"error": {"code": "forbidden", "message": "unknown relay peer"}})),
        )
            .into_response()
    }
}

fn stub_router() -> Router {
    Router::new()
        .route("/v1/machines/enrollments", post(enroll))
        .route("/v1/machines/enrollments/{id}/status", get(status))
        .route("/v1/machines/enrollments/confirm", post(confirm))
        .route("/v1/relay/ticket", post(relay_ticket))
        .route("/v1/relay/peer", post(relay_peer))
}

#[tokio::test]
async fn machine_journey_against_stub_core() {
    let core = test_support::http::StubServer::serve(stub_router()).await;
    let client = CoreClient::new(core.url()).unwrap();
    let keypair = artisan_account::MachineKeypair::from_secret([0x21_u8; 32]).unwrap();
    let secret = *keypair.secret();
    let public = *keypair.public();
    let created = client
        .enroll_start(&public, "server-forge", &secret)
        .await
        .unwrap();
    assert_eq!(created.code, "ABCDEFGH");
    let status = client
        .enrollment_status(&created.enrollment_id, &secret)
        .await
        .unwrap();
    assert_eq!(
        status.account_id.as_deref(),
        Some("acct_00000000000000000000000000")
    );
    let confirmed = client
        .confirm_enrollment(
            &created.enrollment_id,
            "acct_00000000000000000000000000",
            &public,
            &secret,
        )
        .await
        .unwrap();
    assert_eq!(confirmed.machine_id, "mch_11111111111111111111111111");
    let ticket = client
        .issue_relay_ticket(&confirmed.machine_id, &secret)
        .await
        .unwrap();
    assert_eq!(ticket.ticket, "rtk_forge-ticket");
    assert!(!format!("{ticket:?}").contains("rtk_forge-ticket"));
    let peer = client
        .verify_relay_peer(
            &confirmed.machine_id,
            &secret,
            &[0x07; 32],
            None,
            PeerAdmission::Hosted,
        )
        .await
        .unwrap();
    assert_eq!(peer.account_id, "acct_00000000000000000000000000");
    let stranger = client
        .verify_relay_peer(
            &confirmed.machine_id,
            &secret,
            &[0x08; 32],
            None,
            PeerAdmission::Hosted,
        )
        .await
        .unwrap_err();
    assert!(
        matches!(stranger, CoreCallError::Refused { status, .. } if status == reqwest::StatusCode::FORBIDDEN),
        "{stranger:?}"
    );
    let diagnostic = diagnostics::chain(&stranger);
    assert!(diagnostic.contains("relay peer"));
    assert!(diagnostic.contains("403"));
    assert!(!diagnostic.contains("unknown relay peer"));
    assert!(!format!("{stranger:?}").contains("unknown relay peer"));
}
