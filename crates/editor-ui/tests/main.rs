#![expect(
    clippy::module_inception,
    reason = "each former test binary keeps its own module inside the merged one"
)]

#[path = "ui/text/editor/dictation.rs"]
mod dictation;
mod kit;
mod theme;
