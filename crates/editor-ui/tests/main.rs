#![expect(
    clippy::module_inception,
    reason = "each former test binary keeps its own module inside the merged one"
)]

#[path = "kit.rs"]
mod kit;
#[path = "theme.rs"]
mod theme;
