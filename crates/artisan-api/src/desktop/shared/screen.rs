use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Access {
    Unattended,
    AskSomeone,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Prompt {
    Administrator,
    Privacy,
    Credentials,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Scene {
    Desktop,
    Locked,
    SignIn,
    Protected(Prompt),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Permission {
    ScreenRecording,
    InputControl,
    RemoteDesktop,
    DesktopPortal,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Obstacle {
    Permission(Permission),
    SystemForbids,
    AnotherAccount,
    DisplayAsleep,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Control {
    Possible,
    Blocked(Obstacle),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Stage {
    Starting,
    NoDisplay,
    Hidden { scene: Scene, obstacle: Obstacle },
    Showing { scene: Scene, control: Control },
}

impl Stage {
    #[must_use]
    pub const fn controllable(self) -> bool {
        matches!(
            self,
            Self::Showing {
                control: Control::Possible,
                ..
            }
        )
    }

    #[must_use]
    pub const fn open_to_agents(self) -> bool {
        matches!(
            self,
            Self::Showing {
                scene: Scene::Desktop,
                control: Control::Possible,
            }
        )
    }
}
