#[cfg(feature = "capture")]
pub mod capture;
pub use editor_composer as composer;
pub use editor_conversation as conversation;
pub use editor_core as core;
pub mod frame;
pub mod gallery;
pub use editor_inspector as inspector;
mod logging;
mod measure;
pub use editor_marketplace as marketplace;
#[cfg(feature = "qualification")]
pub mod qualification;
pub use editor_settings as settings;
#[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
pub mod setup;
pub mod shell;
pub use editor_sidebar as sidebar;
pub use editor_sources as sources;
pub use editor_ui as ui;

#[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
mod launch;
#[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
pub use launch::{LaunchError, launch};
#[cfg(target_os = "ios")]
mod phone;
pub use logging::RecordError;
#[cfg(target_os = "ios")]
pub use phone::{LaunchError, launch};

#[cfg(target_arch = "wasm32")]
mod web;
#[cfg(target_arch = "wasm32")]
pub use web::start;
