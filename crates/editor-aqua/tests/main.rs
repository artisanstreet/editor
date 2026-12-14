#![expect(
    clippy::module_inception,
    reason = "each former test binary keeps its own module inside the merged one"
)]

#[path = "capture.rs"]
mod capture;
#[path = "chart.rs"]
mod chart;
#[path = "composer.rs"]
mod composer;
#[path = "conversation.rs"]
mod conversation;
#[path = "core.rs"]
mod core;
#[path = "frame.rs"]
mod frame;
#[path = "gallery.rs"]
mod gallery;
#[path = "heatmap.rs"]
mod heatmap;
#[path = "hierarchy.rs"]
mod hierarchy;
#[path = "inspector.rs"]
mod inspector;
#[path = "logging.rs"]
mod logging;
#[path = "markdown.rs"]
mod markdown;
#[path = "marketplace.rs"]
mod marketplace;
#[path = "media.rs"]
mod media;
#[path = "qualification.rs"]
mod qualification;
#[path = "sankey.rs"]
mod sankey;
#[path = "scenario.rs"]
mod scenario;
#[path = "screens.rs"]
mod screens;
#[path = "settings.rs"]
mod settings;
#[path = "setup.rs"]
mod setup;
#[path = "shell.rs"]
mod shell;
#[path = "sidebar.rs"]
mod sidebar;
#[path = "sources.rs"]
mod sources;
#[path = "text.rs"]
mod text;
#[path = "ui.rs"]
mod ui;
