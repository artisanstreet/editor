#![cfg(test)]

#[path = "shell/action_failure.rs"]
mod action_failure;
#[path = "shell/application.rs"]
mod application;
#[path = "shell/browser.rs"]
mod browser;
#[path = "shell/browser_history.rs"]
mod browser_history;
#[path = "shell/browser_paste.rs"]
mod browser_paste;
#[path = "shell/cache_banner.rs"]
mod cache_banner;
#[path = "shell/departures.rs"]
mod departures;
#[path = "shell/dialogs.rs"]
mod dialogs;
#[path = "shell/duo.rs"]
mod duo;
#[path = "shell/entry.rs"]
mod entry;
#[path = "shell/gating.rs"]
mod gating;
#[path = "shell/host.rs"]
mod host;
#[path = "shell/live_throttle.rs"]
mod live_throttle;
#[path = "shell/lost.rs"]
mod lost;
#[path = "shell/menu_keys.rs"]
mod menu_keys;
#[path = "shell/navigation_viewport.rs"]
mod navigation_viewport;
#[path = "shell/navigator_panel.rs"]
mod navigator_panel;
#[path = "shell/notifications.rs"]
mod notifications;
#[path = "shell/read.rs"]
mod read;
#[path = "shell/refresh.rs"]
mod refresh;
#[path = "shell/reveal.rs"]
mod reveal;
#[path = "shell/root.rs"]
mod root;
#[path = "shell/scale.rs"]
mod scale;
#[path = "shell/scroll_edge.rs"]
mod scroll_edge;
#[path = "shell/settings_frame.rs"]
mod settings_frame;
#[path = "shell/settings_scroll.rs"]
mod settings_scroll;
#[path = "shell/shortcuts.rs"]
mod shortcuts;
#[path = "shell/application/spoken.rs"]
mod spoken;
#[path = "shell/stopwatch.rs"]
mod stopwatch;
#[path = "shell/wheel.rs"]
mod wheel;
#[path = "shell/workspace.rs"]
mod workspace;
#[path = "shell/zoom.rs"]
mod zoom;

fn wait_for_draft(
    session: &editor_aqua::composer::persistence::DraftHandle,
    until: impl Fn(&editor_aqua::composer::draft_session::DraftSession) -> bool,
) {
    let mut changed = session.subscribe();
    editor_aqua::core::runtime::runtime().block_on(async {
        while !session.read(&until) {
            changed.changed().await.unwrap();
        }
    });
}

fn recovered(session: &editor_aqua::composer::persistence::DraftHandle) {
    wait_for_draft(session, |state| !state.recovering());
}
