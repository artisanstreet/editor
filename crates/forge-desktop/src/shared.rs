#[cfg(any(feature = "platform", test))]
mod agent;
mod clipboard;
mod computer;
mod floor;
mod held;
#[cfg(any(feature = "platform", test))]
mod helper;
mod hub;
mod keys;
mod legacy;
mod link;
#[cfg(any(feature = "platform", test))]
mod platform;

#[cfg(any(feature = "platform", test))]
pub use agent::AgentError;
pub use clipboard::ClipboardItem;
pub use computer::{Computer, Done, Effect, Ground, Manner, TaskFailure};
pub use floor::{Entrant, Floor};
pub use held::Action;
#[cfg(any(feature = "platform", test))]
pub use helper::{HelperError, run as run_helper};
pub use hub::{Agent, Hub, Turn, Viewer, refuse};
pub use legacy::Legacy;
pub use link::{
    Admission, Approval, Ask, Backend, Clip, Facts, Interest, Link, LinkError, Session, View,
    Viewed,
};
#[cfg(feature = "helper")]
pub use platform::Current;
#[cfg(all(any(feature = "platform", test), target_os = "linux"))]
pub use platform::linux;
#[cfg(all(feature = "helper", target_os = "macos"))]
pub use platform::run_mac_helper;
#[cfg(any(feature = "platform", test))]
pub use platform::{
    Capture, Clipboard, Consent, Decision, Desktop, HelperContext, Image, Input, Observer, Parts,
    Pointer, Shape, Sight, Source, Video,
};

#[cfg(test)]
#[path = "../tests/shared.rs"]
mod tests;
