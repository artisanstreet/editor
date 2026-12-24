#[cfg(any(windows, target_os = "linux"))]
mod controls;
#[cfg(any(
    windows,
    target_os = "linux",
    all(target_os = "macos", any(feature = "platform", test))
))]
mod frame;
#[cfg(any(windows, target_os = "linux"))]
mod interactive;

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
pub mod shared;

use artisan_api::{
    DeviceId,
    desktop::{Reply, Request, Support},
};

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
mod mac;
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
use mac::Host;
#[cfg(target_os = "linux")]
mod wayland;
#[cfg(target_os = "linux")]
type Host = interactive::Desktop<wayland::Host>;
#[cfg(windows)]
#[expect(
    unsafe_code,
    reason = "the interactive Windows session calls the Win32 desktop APIs"
)]
mod windows;
#[cfg(windows)]
type Host = interactive::Desktop<windows::Host>;

#[cfg(any(
    test,
    windows,
    target_os = "linux",
    all(target_os = "macos", target_arch = "aarch64")
))]
mod session;

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub async fn support() -> Support {
    mac::support().await
}

#[cfg(target_os = "linux")]
pub fn support() -> std::future::Ready<Support> {
    std::future::ready(wayland::support())
}

#[cfg(windows)]
pub fn support() -> std::future::Ready<Support> {
    std::future::ready(windows::support())
}

#[cfg(any(
    windows,
    target_os = "linux",
    all(target_os = "macos", target_arch = "aarch64")
))]
pub async fn serve(owner: &DeviceId, request: Request) -> Reply {
    static VIEWER: session::Sessions<Host> = session::Sessions::new();
    VIEWER
        .serve(owner, request)
        .await
        .unwrap_or_else(Reply::Failed)
}

#[cfg(not(any(
    windows,
    target_os = "linux",
    all(target_os = "macos", target_arch = "aarch64")
)))]
pub fn support() -> std::future::Ready<Support> {
    std::future::ready(Support::Unsupported)
}

#[cfg(not(any(
    windows,
    target_os = "linux",
    all(target_os = "macos", target_arch = "aarch64")
)))]
pub fn serve(_owner: &DeviceId, _request: Request) -> std::future::Ready<Reply> {
    std::future::ready(Reply::Failed(artisan_api::desktop::Failure::Unsupported))
}
