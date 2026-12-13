use super::{Access, handle};
use crate::routes::TunnelAuth;
use artisan_api::{
    DeviceId,
    desktop::{Failure, Reply, Request, Support},
};
use axum::{Extension, Json};

#[tokio::test]
async fn installing_or_removing_the_mac_helper_changes_the_setup_offer_without_launching_it() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("Artisan Screen");
    assert_eq!(super::mac_support(&path).await, Support::MacSetupRequired);
    tokio::fs::write(&path, []).await.unwrap();
    assert_eq!(super::mac_support(&path).await, Support::Mac);
    tokio::fs::remove_file(&path).await.unwrap();
    assert_eq!(super::mac_support(&path).await, Support::MacSetupRequired);
}

#[tokio::test]
async fn hosted_or_unknown_routes_require_an_explicit_grant_even_for_existing_sessions() {
    for (grant, restricted) in [
        (None, true),
        (Some(Access::for_tunnel(true, false)), true),
        (Some(Access::for_tunnel(true, true)), false),
        (Some(Access::for_tunnel(false, false)), false),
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
