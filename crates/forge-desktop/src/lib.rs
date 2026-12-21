use artisan_api::{
    DeviceId,
    desktop::{Reply, Request, Support},
};

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
mod mac;
#[cfg(any(test, all(target_os = "macos", target_arch = "aarch64")))]
mod session;

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub async fn support() -> Support {
    mac::support().await
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub async fn serve(owner: &DeviceId, request: Request) -> Reply {
    static VIEWER: session::Sessions<mac::Host> = session::Sessions::new();
    VIEWER
        .serve(owner, request)
        .await
        .unwrap_or_else(Reply::Failed)
}

#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
pub fn support() -> std::future::Ready<Support> {
    std::future::ready(Support::Unsupported)
}

#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
pub fn serve(_owner: &DeviceId, _request: Request) -> std::future::Ready<Reply> {
    std::future::ready(Reply::Failed(artisan_api::desktop::Failure::Unsupported))
}
