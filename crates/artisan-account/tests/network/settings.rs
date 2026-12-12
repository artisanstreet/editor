use super::{CoreSessionClient, SessionToken, StubServer, authorized};
use artisan_account::network::settings::{Change, Method, Outcome, Sessions};
use axum::{http::HeaderMap, routing::post};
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
