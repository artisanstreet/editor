use artisan_api::desktop::{Failure, Reply, Request};
use axum::{Extension, Json};

#[cfg(any(test, target_os = "macos"))]
mod mac;

#[derive(Clone, Copy)]
pub(crate) enum Access {
    Direct,
    Subscriber,
    Restricted,
}

impl Access {
    pub(crate) fn for_tunnel(hosted: bool, plus: bool) -> Self {
        match (hosted, plus) {
            (false, _) => Self::Direct,
            (true, true) => Self::Subscriber,
            (true, false) => Self::Restricted,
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
    Json(serve(device, request).await)
}

#[cfg(not(any(test, target_os = "macos")))]
fn serve(_device: artisan_api::DeviceId, _request: Request) -> std::future::Ready<Reply> {
    std::future::ready(Reply::Failed(Failure::Unsupported))
}

#[cfg(any(test, target_os = "macos"))]
async fn serve(device: artisan_api::DeviceId, request: Request) -> Reply {
    mac::serve(device, request)
        .await
        .unwrap_or_else(Reply::Failed)
}

#[cfg(test)]
#[path = "../tests/desktop.rs"]
mod tests;
