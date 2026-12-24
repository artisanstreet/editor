mod broker;
mod ipc;
#[cfg(all(feature = "service", target_os = "macos"))]
#[path = "platform/macos.rs"]
mod macos;
