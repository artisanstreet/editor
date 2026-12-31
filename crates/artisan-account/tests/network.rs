#![cfg(test)]
mod fleet;
mod settings;

use artisan_account::network::{
    AccountProfile, CoreSessionClient, CountryCode, SessionToken,
    plan::{Allowance, Extension, RelayQuota, Subscription},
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
async fn computers_keep_the_addresses_that_reach_them_without_the_relay() {
    let computer = |extra: serde_json::Value| {
        let mut computer = serde_json::json!({
            "id": "studio",
            "label": "Studio",
            "public_key": {"kty": "OKP", "crv": "Ed25519", "x": "key"},
            "created_at": "2026-12-31T00:00:00Z",
        });
        computer
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        computer
    };
    let account = serde_json::json!({
        "account_id": "account",
        "email": "test@example.invalid",
        "display_name": "Sander",
        "totp_enrolled": false,
        "machines": [computer(serde_json::json!({}))],
    });
    let listed = serde_json::json!({"machines": [computer(serde_json::json!({
        "endpoints": [{"kind": "lan", "address": "192.168.0.121", "port": 47910}],
    }))]});
    let router = axum::Router::new()
        .route("/v1/me", get(|| async move { account.to_string() }))
        .route("/v1/machines", get(|| async move { listed.to_string() }));
    let server = StubServer::serve(router).await;
    let profile = CoreSessionClient::new(server.url())
        .unwrap()
        .me(&SessionToken::new("session".into()))
        .await
        .unwrap();
    let addresses: Vec<_> = profile.machines[0]
        .endpoints
        .iter()
        .map(|endpoint| (endpoint.address.to_string(), endpoint.port))
        .collect();
    assert_eq!(addresses, [("192.168.0.121".to_owned(), 47910)]);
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
    assert_eq!(quota.subscription, Subscription::Infinite);
    assert_eq!(quota.period, "2026-11");
    assert_eq!(quota.allowance.used_percent(quota.bytes_used), Some(100));
}

fn quota(extra: &serde_json::Value) -> Result<RelayQuota, serde_json::Error> {
    let mut reply = serde_json::json!({
        "plan": "ultra",
        "period": "2026-12",
        "bytes_used": 2048,
        "bytes_limit": 4096,
    });
    for (key, value) in extra.as_object().unwrap() {
        reply[key] = value.clone();
    }
    serde_json::from_value(reply)
}

#[test]
fn a_subscription_and_allowance_take_the_place_of_the_retired_plan() {
    let staff = quota(&serde_json::json!({
        "bytes_limit": 9_007_199_254_740_991_u64,
        "subscription": {"kind": "staff"},
        "allowance": {"kind": "unlimited"},
    }))
    .unwrap();
    assert_eq!(staff.subscription, Subscription::Staff);
    assert_eq!(staff.allowance, Allowance::Unlimited);
    assert_eq!(staff.allowance.used_percent(u64::MAX), None);

    let plus = quota(&serde_json::json!({
        "plan": "a plan from later",
        "subscription": {"kind": "plus", "extensions": ["mail", "adr"]},
        "allowance": {"kind": "limited", "bytes": 8192},
    }))
    .unwrap();
    assert_eq!(
        plus.subscription,
        Subscription::Plus {
            extensions: vec![Extension::Unrecognized("mail".into()), Extension::Adr],
        }
    );
    assert_eq!(plus.allowance.used_percent(plus.bytes_used), Some(25));
}

#[test]
fn remote_desktop_over_adr_needs_the_adr_extension_or_a_plan_with_everything() {
    let includes = |subscription: serde_json::Value| {
        quota(&serde_json::json!({"subscription": subscription}))
            .unwrap()
            .subscription
            .includes_remote_desktop()
    };
    assert!(!includes(serde_json::json!({"kind": "free"})));
    assert!(!includes(
        serde_json::json!({"kind": "plus", "extensions": ["mail"]})
    ));
    assert!(includes(
        serde_json::json!({"kind": "plus", "extensions": ["adr"]})
    ));
    assert!(includes(serde_json::json!({"kind": "infinite"})));
    assert!(includes(serde_json::json!({"kind": "staff"})));
}

#[test]
fn an_unknown_plan_without_a_subscription_is_refused_instead_of_read_as_free() {
    let error = quota(&serde_json::json!({"plan": "platinum"})).unwrap_err();
    assert!(error.to_string().contains("platinum"), "{error}");
}
