pub mod composer_glide;
pub mod connection;
pub mod context_meter;
pub mod duo;
pub mod layout;
pub mod lost;
pub use crate::ui::menu_keys;
pub(crate) mod reveal;

pub mod action_failure;
pub mod application;
pub use crate::ui::dialogs;
pub mod entry;
pub mod host;
pub mod live_batch;
pub mod live_throttle;
pub mod native_notifications;
pub mod notifications;
pub mod palette;
pub use crate::core::diagnostics::rebuild_stats;
pub use crate::ui::preferences;
#[cfg(not(target_arch = "wasm32"))]
pub mod browser;
#[cfg(target_arch = "wasm32")]
#[path = "browser/web.rs"]
pub(crate) mod browser;
pub mod cache_banner;
pub mod refresh;
pub mod repository;
pub mod root;
pub mod selection;
pub mod settings_frame;
pub mod source;
pub(crate) mod stopwatch;
pub mod thread_navigation;
pub mod titlebar;
pub(crate) mod view;
pub mod wheel;
pub mod workspace;
pub mod zoom;

#[derive(Debug, thiserror::Error)]
pub enum OpenUrlError {
    #[error("the URL is not one the Editor opens")]
    Target(#[source] aqua::prelude::OpenError),
    #[cfg(any(windows, target_os = "ios"))]
    #[error("the system could not open the URL")]
    Execute(#[source] aqua::prelude::OpenError),
    #[cfg(target_arch = "wasm32")]
    #[error("the Editor has no browser window")]
    NoWindow,
    #[cfg(target_arch = "wasm32")]
    #[error("the browser refused to open the URL: {reason}")]
    BrowserRefused { reason: String },
    #[cfg(not(any(windows, target_arch = "wasm32", target_os = "ios")))]
    #[error("the Aqua native URL service runs on Windows only")]
    Unsupported,
}

#[cfg(any(windows, target_os = "ios"))]
fn open_url(url: &str) -> Result<(), OpenUrlError> {
    aqua::prelude::OpenTarget::url(url)
        .map_err(OpenUrlError::Target)?
        .execute()
        .map_err(OpenUrlError::Execute)
}

#[cfg(not(any(windows, target_arch = "wasm32", target_os = "ios")))]
fn open_url(url: &str) -> Result<(), OpenUrlError> {
    aqua::prelude::OpenTarget::url(url).map_err(OpenUrlError::Target)?;
    Err(OpenUrlError::Unsupported)
}

#[cfg(target_arch = "wasm32")]
fn open_url(url: &str) -> Result<(), OpenUrlError> {
    aqua::prelude::OpenTarget::url(url).map_err(OpenUrlError::Target)?;
    web_sys::window()
        .ok_or(OpenUrlError::NoWindow)?
        .open_with_url_and_target_and_features(url, "_blank", "noopener,noreferrer")
        .map(drop)
        .map_err(|refusal| OpenUrlError::BrowserRefused {
            reason: format!("{refusal:?}"),
        })
}

#[cfg(target_arch = "wasm32")]
fn navigate_to_sign_in(url: &str) -> Result<(), OpenUrlError> {
    aqua::prelude::OpenTarget::url(url).map_err(OpenUrlError::Target)?;
    web_sys::window()
        .ok_or(OpenUrlError::NoWindow)?
        .location()
        .assign(url)
        .map_err(|refusal| OpenUrlError::BrowserRefused {
            reason: format!("{refusal:?}"),
        })
}
