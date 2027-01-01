use serde::{Deserialize, Serialize};

pub const EXTENSION: &str = "Remote Desktops for Artisan Editor";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    OnWindows,
    NotInstalled,
    Stopped,
    Running,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Admission {
    Ask,
    Unattended,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Allowed {
    #[default]
    Fully,
    OnlyToShow,
    NotToShow,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    pub state: State,
    pub version: Option<String>,
    pub forge_version: Option<String>,
    pub needs_update: bool,
    pub can_install: bool,
    pub access: Option<Admission>,
    pub starts_before_sign_in: Option<bool>,
    #[serde(default)]
    pub allowed: Allowed,
}

impl Report {
    #[must_use]
    pub fn awaits_permission(&self) -> bool {
        self.state == State::Running && self.allowed != Allowed::Fully
    }

    #[must_use]
    pub fn awaits_setup(&self) -> bool {
        self.awaits_permission() || (self.state == State::NotInstalled && self.can_install)
    }
}
