use std::path::{Path, PathBuf};

pub const BUNDLE_ID: &str = "st.artisan.desktop";
pub const APP_NAME: &str = "Remote Desktops for Artisan Editor.app";
const EARLIER_APP_NAME: &str = "Artisan Remote Desktop.app";
pub(super) const DAEMON: &str = "st.artisan.desktop.service";
pub(super) const AGENT: &str = "st.artisan.desktop.session";
pub(super) const SERVICE_PROGRAM: &str = "Contents/MacOS/artisan-desktop-service";
pub(super) const HELPER_PROGRAM: &str = "Contents/MacOS/artisan-desktop-helper";
const APPS: &str = "/Library/PrivilegedHelperTools";
const STATE: &str = "/Library/Application Support/Artisan Remote Desktop";
const RUNTIME: &str = "/var/run/artisan-desktop";

#[must_use]
pub fn app() -> PathBuf {
    Path::new(APPS).join(APP_NAME)
}

pub(super) fn earlier_app() -> PathBuf {
    Path::new(APPS).join(EARLIER_APP_NAME)
}

#[must_use]
pub fn helper_program() -> PathBuf {
    app().join(HELPER_PROGRAM)
}

pub(super) fn state() -> PathBuf {
    PathBuf::from(STATE)
}

pub(super) fn settings() -> PathBuf {
    state().join("settings.json")
}

pub(super) fn programs() -> PathBuf {
    state().join("programs.json")
}

pub(super) fn version() -> PathBuf {
    state().join("version")
}

pub(super) fn runtime() -> PathBuf {
    PathBuf::from(RUNTIME)
}

pub(super) fn service_socket() -> PathBuf {
    runtime().join("service.sock")
}

pub(super) fn session_socket() -> PathBuf {
    runtime().join("session.sock")
}

pub(super) fn daemon_plist() -> PathBuf {
    PathBuf::from(format!("/Library/LaunchDaemons/{DAEMON}.plist"))
}

pub(super) fn agent_plist() -> PathBuf {
    PathBuf::from(format!("/Library/LaunchAgents/{AGENT}.plist"))
}
