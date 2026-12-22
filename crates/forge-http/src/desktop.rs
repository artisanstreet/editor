use crate::core::RemoteDesktop;
use artisan_api::desktop::{Failure, Reply, Request};
use axum::{Extension, Json};

#[derive(Clone, Copy)]
pub(crate) enum Access {
    Direct,
    Subscriber,
    Restricted,
}

impl Access {
    pub(crate) fn for_tunnel(hosted: bool, remote_desktop: RemoteDesktop) -> Self {
        match (hosted, remote_desktop) {
            (false, _) => Self::Direct,
            (true, RemoteDesktop::Included) => Self::Subscriber,
            (true, RemoteDesktop::Excluded) => Self::Restricted,
        }
    }
}

pub(crate) async fn handle(
    Extension(device): Extension<artisan_api::DeviceId>,
    tunnel: Option<Extension<crate::routes::TunnelAuth>>,
    grant: Option<Extension<Access>>,
    Json(request): Json<Request>,
) -> Json<Reply> {
    let access = match (tunnel, grant) {
        (None, _) => Access::Direct,
        (Some(_), Some(Extension(access))) => access,
        (Some(_), None) => Access::Restricted,
    };
    if matches!(access, Access::Restricted) {
        return Json(Reply::Failed(Failure::PlusRequired));
    }
    Json(forge_desktop::serve(&device, request).await)
}

#[cfg(test)]
#[path = "../tests/desktop.rs"]
mod tests;
