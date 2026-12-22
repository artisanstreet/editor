use super::{Access, handle};
use crate::core::{RelayPeer, RemoteDesktop};
use crate::routes::TunnelAuth;
use artisan_api::{
    DeviceId,
    desktop::{Failure, Reply, Request},
};
use axum::{Extension, Json};

#[tokio::test]
async fn hosted_or_unknown_routes_require_an_explicit_grant_even_for_existing_sessions() {
    for (grant, restricted) in [
        (None, true),
        (
            Some(Access::for_tunnel(true, RemoteDesktop::Excluded)),
            true,
        ),
        (
            Some(Access::for_tunnel(true, RemoteDesktop::Included)),
            false,
        ),
        (
            Some(Access::for_tunnel(false, RemoteDesktop::Excluded)),
            false,
        ),
    ] {
        let Json(reply) = handle(
            Extension(DeviceId::new()),
            Some(Extension(TunnelAuth {
                account: "viewer".into(),
            })),
            grant.map(Extension),
            Json(Request::Close {
                session: "missing".into(),
            }),
        )
        .await;
        if restricted {
            assert!(matches!(reply, Reply::Failed(Failure::PlusRequired)));
        } else {
            assert!(matches!(
                reply,
                Reply::Failed(Failure::Unsupported | Failure::Expired)
            ));
        }
    }
}

#[test]
fn the_remote_desktop_capability_decides_and_an_older_core_falls_back_to_plus() {
    for (reply, expected) in [
        (serde_json::json!({}), RemoteDesktop::Excluded),
        (serde_json::json!({"plus": true}), RemoteDesktop::Included),
        (
            serde_json::json!({"plus": false, "capabilities": {"remote_desktop": true}}),
            RemoteDesktop::Included,
        ),
        (
            serde_json::json!({"plus": true, "capabilities": {"remote_desktop": false}}),
            RemoteDesktop::Excluded,
        ),
        (
            serde_json::json!({"plus": true, "capabilities": {"mail": true}}),
            RemoteDesktop::Included,
        ),
    ] {
        let mut body = reply.clone();
        body["account_id"] = "acct".into();
        let peer: RelayPeer = serde_json::from_value(body).unwrap();
        assert_eq!(peer.remote_desktop, expected, "{reply}");
    }
}
