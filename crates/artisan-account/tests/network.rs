#![cfg(test)]
#[path = "network/fleet.rs"]
mod fleet;
#[path = "network/settings.rs"]
mod settings;

use artisan_account::network::{
    AccountProfile, CoreSessionClient, CountryCode, PlanTier, SessionToken,
};
use axum::http::{HeaderMap, StatusCode, Uri, header::AUTHORIZATION};
use axum::routing::get;
use std::sync::{Arc, Mutex};
use test_support::http::StubServer;

#[derive(Clone)]
struct Core {
    details: (StatusCode, String),
    requests: Arc<Mutex<Vec<(String, bool)>>>,
}

fn authorized(headers: &HeaderMap) -> bool {
    headers
        .get(AUTHORIZATION)
        .is_some_and(|value| value.as_bytes() == b"Bearer session")
}

async fn read_profile(details_status: u16, details: &str) -> AccountProfile {
    let core = Core {
        details: (
            StatusCode::from_u16(details_status).unwrap(),
            details.to_owned(),
        ),
        requests: Arc::default(),
    };
    let record = |core: &Core, uri: &Uri, headers: &HeaderMap| {
        core.requests
            .lock()
            .unwrap()
            .push((uri.path().to_owned(), authorized(headers)));
    };
    let router = axum::Router::new()
        .route(
            "/v1/me",
            get(
                move |axum::extract::State(core): axum::extract::State<Core>,
                      uri: Uri,
                      headers: HeaderMap| async move {
                    record(&core, &uri, &headers);
                    serde_json::json!({"account_id":"account", "email":"test@example.invalid", "display_name":"Sander", "totp_enrolled":false}).to_string()
                },
            ),
        )
        .route(
            "/v1/account/profile",
            get(
                move |axum::extract::State(core): axum::extract::State<Core>,
                      uri: Uri,
                      headers: HeaderMap| async move {
                    record(&core, &uri, &headers);
                    core.details
                },
            ),
        )
        .with_state(core.clone());
    let server = StubServer::serve(router).await;
    let profile = CoreSessionClient::new(server.url())
        .unwrap()
        .me(&SessionToken::new("session".into()))
        .await
        .unwrap();
    let requests = core.requests.lock().unwrap().clone();
    assert!(
        requests.iter().any(|(path, _)| path == "/v1/me"),
        "the account is read from /v1/me: {requests:?}"
    );
    assert!(
        requests.iter().all(|(_, authorized)| *authorized),
        "every request carries the session token: {requests:?}"
    );
    profile
}

#[tokio::test]
async fn account_reads_the_username_from_the_profile_endpoint() {
    let profile = read_profile(
        200,
        r#"{"username":"ss","display_name":"Sander","avatar_url":null,"phone":null}"#,
    )
    .await;
    assert_eq!(profile.username.as_deref(), Some("ss"));
    let cached = serde_json::to_value(&profile).unwrap();
    assert_eq!(cached["username"], "ss");
}

#[tokio::test]
async fn an_unavailable_profile_does_not_discard_a_valid_account() {
    let profile = read_profile(404, "{}").await;
    assert_eq!(profile.account_id, "account");
    assert_eq!(profile.username, None);
}

#[tokio::test]
async fn account_country_comes_from_this_session_not_other_devices() {
    let router = axum::Router::new()
        .route(
            "/v1/me",
            get(|| async {
                serde_json::json!({"account_id":"account", "email":"test@example.invalid", "display_name":"Sander", "totp_enrolled":false}).to_string()
            }),
        )
        .route(
            "/v1/sessions",
            get(|headers: HeaderMap| async move {
                assert!(authorized(&headers), "the session list carries the session token");
                serde_json::json!({"sessions": [
                    {"id": "phone", "is_current": false, "country_code": "SE"},
                    {"id": "editor", "is_current": true, "country_code": "NO"},
                ]})
                .to_string()
            }),
        );
    let server = StubServer::serve(router).await;
    let profile = CoreSessionClient::new(server.url())
        .unwrap()
        .me(&SessionToken::new("session".into()))
        .await
        .unwrap();
    assert_eq!(
        profile.country.as_ref().map(CountryCode::as_str),
        Some("NO")
    );
    let cached = serde_json::to_value(&profile).unwrap();
    assert_eq!(cached["country"], "NO");
    let restored: AccountProfile = serde_json::from_value(cached).unwrap();
    assert_eq!(restored.country, profile.country);
}

#[tokio::test]
async fn an_unknown_session_country_leaves_the_account_without_one() {
    let router = axum::Router::new()
        .route(
            "/v1/me",
            get(|| async {
                serde_json::json!({"account_id":"account", "email":"test@example.invalid", "display_name":"Sander", "totp_enrolled":false}).to_string()
            }),
        )
        .route(
            "/v1/sessions",
            get(|| async {
                serde_json::json!({"sessions": [{"id": "editor", "is_current": true, "country_code": "XX"}]}).to_string()
            }),
        );
    let server = StubServer::serve(router).await;
    let profile = CoreSessionClient::new(server.url())
        .unwrap()
        .me(&SessionToken::new("session".into()))
        .await
        .unwrap();
    assert_eq!(profile.account_id, "account");
    assert_eq!(profile.country, None);
}

#[test]
fn session_token_never_prints() {
    let token = SessionToken::new("STUB-SESSION-SECRET".to_owned());
    let rendered = format!("{token:?}");
    assert!(!rendered.contains("STUB-SESSION-SECRET"), "{rendered}");
    assert!(rendered.contains("redacted"));
    assert_eq!(token.as_str(), "STUB-SESSION-SECRET");
}

type SeenTicketRequest = Arc<Mutex<Option<(bool, serde_json::Value)>>>;

#[tokio::test]
async fn a_relay_ticket_is_asked_for_the_target_machine_and_key_and_never_logged() {
    let seen: SeenTicketRequest = Arc::default();
    let router = axum::Router::new()
        .route(
            "/v1/relay/ticket",
            axum::routing::post(
                move |axum::extract::State(seen): axum::extract::State<SeenTicketRequest>,
                      headers: HeaderMap,
                      axum::Json(body): axum::Json<serde_json::Value>| async move {
                    *seen.lock().unwrap() = Some((authorized(&headers), body));
                    axum::Json(serde_json::json!({
                        "ticket": "rtk_secret-7f3a",
                        "expires_at": "2026-11-30T12:00:30.000Z",
                        "relay_url": "wss://relay.test",
                        "quota": {"plan": "free"},
                    }))
                },
            ),
        )
        .with_state(Arc::clone(&seen));
    let server = StubServer::serve(router).await;
    let ticket = CoreSessionClient::new(server.url())
        .unwrap()
        .issue_relay_ticket(
            &SessionToken::new("session".into()),
            "mch_11111111111111111111111111",
            "client-key-x",
        )
        .await
        .unwrap();
    assert_eq!(ticket.ticket, "rtk_secret-7f3a");
    assert_eq!(
        seen.lock().unwrap().clone(),
        Some((
            true,
            serde_json::json!({
                "machineId": "mch_11111111111111111111111111",
                "cnfPubX": "client-key-x",
            })
        ))
    );
    let logged = format!("{ticket:?}");
    assert!(!logged.contains("rtk_secret-7f3a"), "{logged}");
}

#[tokio::test]
async fn the_relay_quota_reads_cores_monthly_usage_and_caps_the_share_used() {
    let router = axum::Router::new().route(
        "/v1/relay/quota",
        get(|headers: HeaderMap| async move {
            assert!(authorized(&headers), "the quota is read with the session");
            serde_json::json!({
                "plan": "pro",
                "period": "2026-11",
                "bytes_used": 120_000_000_000_u64,
                "bytes_limit": 107_374_182_400_u64,
                "bytes_remaining": 0,
                "resets_at": "2026-12-01T00:00:00.000Z",
            })
            .to_string()
        }),
    );
    let server = StubServer::serve(router).await;
    let quota = CoreSessionClient::new(server.url())
        .unwrap()
        .relay_quota(&SessionToken::new("session".into()))
        .await
        .unwrap();
    assert_eq!(quota.plan, PlanTier::Pro);
    assert_eq!(quota.period, "2026-11");
    assert_eq!(quota.used_percent(), 100);
}
