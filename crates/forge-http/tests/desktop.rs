use super::{Access, Entry};
use crate::core::{RelayPeer, RemoteDesktop};
use crate::routes::TunnelAuth;
use axum::Extension;

#[test]
fn hosted_or_unknown_routes_require_an_explicit_grant() {
    let tunnel = Extension(TunnelAuth {
        account: "viewer".into(),
    });
    for (tunnel, grant, expected) in [
        (Some(&tunnel), None, Entry::PlanRequired),
        (
            Some(&tunnel),
            Some(Access::for_tunnel(true, RemoteDesktop::Excluded)),
            Entry::PlanRequired,
        ),
        (
            Some(&tunnel),
            Some(Access::for_tunnel(true, RemoteDesktop::Included)),
            Entry::Allowed,
        ),
        (
            Some(&tunnel),
            Some(Access::for_tunnel(false, RemoteDesktop::Excluded)),
            Entry::Allowed,
        ),
        (None, None, Entry::Allowed),
    ] {
        assert_eq!(Access::entry(tunnel, grant.map(Extension)), expected);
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
