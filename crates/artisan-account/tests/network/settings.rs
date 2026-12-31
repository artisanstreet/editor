use super::{CoreSessionClient, SessionToken, StubServer, authorized};
use artisan_account::network::settings::{Change, Method, MethodState, Outcome, Sessions};
use axum::{
    http::HeaderMap,
    routing::{get, post},
};
use serde_json::json;

#[test]
fn the_session_list_shows_this_device_first_and_excludes_expired_and_revoked_tokens() {
    let session = |name: &str, current: bool, day: usize, revoked: bool| {
        json!({
            "device_name": name, "id": name, "is_current": current,
            "created_at": format!("2026-01-{day:02}T08:00:00Z"),
            "expires_at": format!("2026-02-{day:02}T08:00:00Z"),
            "revoked_at": revoked.then_some("2026-01-24T00:00:00Z")
        })
    };
    let sessions: Sessions = serde_json::from_value(json!({"sessions": [
        session("Mac", false, 15, false),
        session("Expired", false, 1, false),
        session("Desktop", true, 10, false),
        session("Revoked", false, 20, true),
        session("Portable", false, 18, false)
    ]}))
    .unwrap();
    let now = chrono::DateTime::parse_from_rfc3339("2026-02-01T08:00:00Z").unwrap();
    assert_eq!(
        sessions
            .active(now.timestamp())
            .into_iter()
            .map(|s| s.device_name)
            .collect::<Vec<_>>(),
        ["Desktop", "Portable", "Mac"]
    );
}

#[test]
fn a_session_is_named_after_whatever_the_server_knows_about_it() {
    let label = |browser: Option<&str>, device: Option<&str>, device_name: &str| {
        let sessions: Sessions = serde_json::from_value(json!({"sessions": [{
            "id": "session", "device_name": device_name, "browser": browser, "device": device,
            "created_at": "2026-01-15T08:00:00Z", "expires_at": "2026-02-15T08:00:00Z"
        }]}))
        .unwrap();
        sessions.active(0)[0].label()
    };
    assert_eq!(
        label(Some("Safari"), Some("iPhone"), "").as_deref(),
        Some("Safari on iPhone")
    );
    assert_eq!(label(None, Some(""), "Studio").as_deref(), Some("Studio"));
    assert_eq!(label(Some("Safari"), None, " ").as_deref(), Some("Safari"));
    assert_eq!(label(None, Some(" "), ""), None);
}

#[tokio::test]
async fn unlink_uses_the_current_session_and_includes_a_factor_only_when_required() {
    let router = axum::Router::new()
        .route(
            "/v1/account/sign-in-methods/google/remove",
            post(|headers: HeaderMap, body: String| async move {
                assert!(authorized(&headers), "unlink requires the current session");
                assert_eq!(
                    serde_json::from_str::<serde_json::Value>(&body).unwrap(),
                    json!({"totpCode":"012345"})
                );
                "{}"
            }),
        )
        .route(
            "/v1/account/sign-in-methods/email/remove",
            post(|headers: HeaderMap, body: String| async move {
                assert!(authorized(&headers), "unlink requires the current session");
                assert_eq!(body, "{}");
                "{}"
            }),
        );
    let server = StubServer::serve(router).await;
    let client = CoreSessionClient::new(server.url()).unwrap();
    let session = SessionToken::new("session".into());
    for change in [
        Change::Unlink(Method::Google, Some("012345".into())),
        Change::Unlink(Method::Email, None),
    ] {
        assert!(
            matches!(
                client.account_change(&session, change).await.unwrap(),
                Outcome::Saved
            ),
            "removing a method should keep the user signed in"
        );
    }
}

#[tokio::test]
async fn adding_a_key_retires_email_and_keeps_the_last_usable_method() {
    for (legacy, keys, linked, email, multiple) in [
        (true, 0, "github", MethodState::EnableEmail, false),
        (false, 0, "google", MethodState::Retired, false),
        (false, 1, "email", MethodState::Retired, false),
        (true, 1, "google", MethodState::Retired, true),
        (false, 2, "", MethodState::Retired, true),
    ] {
        let timestamp = "2026-12-01T12:00:00Z";
        let methods: Vec<_> = (!linked.is_empty())
            .then(|| json!({"kind":linked, "created_at":timestamp}))
            .into_iter()
            .collect();
        let passkeys: Vec<_> = (0..keys).map(|n| json!({
            "id":format!("pky_{n}"), "name":format!("Device {n}"), "created_at":timestamp, "last_used_at":null
        })).collect();
        let router = axum::Router::new()
            .route("/v1/account/profile", get(|| async { r#"{"phone":null}"# }))
            .route(
                "/v1/account/deletion",
                get(|| async { r#"{"status":"none"}"# }),
            )
            .route("/v1/sessions", get(|| async { r#"{"sessions":[]}"# }))
            .route(
                "/v1/account/sign-in-methods",
                get(move || async move {
                    axum::Json(json!({"legacy_email":legacy, "methods":methods}))
                }),
            )
            .route(
                "/v1/account/passkeys",
                get(move || async move { axum::Json(json!({"passkeys":passkeys})) }),
            );
        let server = StubServer::serve(router).await;
        let client = CoreSessionClient::new(server.url()).unwrap();
        let out = client
            .account_change(&SessionToken::new("session".into()), Change::Reload)
            .await
            .unwrap();
        let Outcome::Loaded(settings) = out else {
            panic!("reloading sign-in methods must return the current settings");
        };
        assert_eq!(settings.method(Method::Email), email);
        assert_eq!(settings.multiple_methods(), multiple);
    }
}
