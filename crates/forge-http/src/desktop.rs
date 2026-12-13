use artisan_api::desktop::{Failure, Reply, Request, Support};
use axum::{Extension, Json};

#[cfg(any(test, target_os = "macos"))]
mod mac;

fn helper_path() -> Option<std::path::PathBuf> {
    std::env::home_dir()
        .map(|home| home.join("Applications/Artisan Screen.app/Contents/MacOS/Artisan Screen"))
}

pub(crate) async fn support() -> Support {
    if !cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        return Support::Unsupported;
    }
    match helper_path() {
        Some(path) => mac_support(&path).await,
        None => Support::Unreported,
    }
}

async fn mac_support(path: &std::path::Path) -> Support {
    match tokio::fs::metadata(path).await {
        Ok(metadata) if metadata.is_file() => Support::Mac,
        Ok(_) => Support::MacSetupRequired,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Support::MacSetupRequired,
        Err(error) => {
            tracing::warn!(path = %path.display(), error = diagnostics::chain(&error), "check Artisan Screen installation");
            Support::Unreported
        }
    }
}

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
