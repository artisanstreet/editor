use super::{
    display::DisplayId,
    screen::{Obstacle, Permission},
    version::Versions,
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
pub enum EntryFailure {
    #[error("Remote desktop over ADR needs a plan that includes it.")]
    PlanRequired,
    #[error("Finish setting up remote desktop on the computer.")]
    ServiceMissing,
    #[error("Update Artisan on the computer to finish setting up remote desktop.")]
    ServiceOutdated,
    #[error("Allow Artisan to share the screen in the computer's system settings.")]
    PermissionMissing(Permission),
    #[error("The person at the computer declined the request.")]
    Declined,
    #[error("Nobody answered the request at the computer in time.")]
    ApprovalExpired,
    #[error("Another account is using the computer.")]
    AnotherAccount,
    #[error("The computer could not start screen sharing.")]
    HelperFailed,
    #[error(
        "This Forge runs inside WSL, which has no desktop of its own. Connect to {computer} on Windows, where Artisan must be installed."
    )]
    OnWindows { computer: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
pub enum CaptureFailure {
    #[error("Display {display} was disconnected.")]
    DisplayGone { display: DisplayId },
    #[error("The computer does not allow its screen to be shown right now.")]
    Blocked(Obstacle),
    #[error("The computer could not capture its screen.")]
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
pub enum InputFailure {
    #[error("Someone else is controlling the computer.")]
    NotHolding,
    #[error("The computer does not accept input right now.")]
    Blocked(Obstacle),
    #[error("The keyboard layout on the computer cannot type this text.")]
    Untypable,
    #[error("The computer does not support this kind of input.")]
    Unsupported,
    #[error("The computer could not send the input.")]
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
pub enum ControlFailure {
    #[error("An agent cannot take control from a person.")]
    AgentCannotTake,
    #[error("Someone is using the computer.")]
    PersonActive,
    #[error("This screen can only be controlled by a person.")]
    PeopleOnly,
    #[error("The computer does not accept input right now.")]
    NotControllable,
    #[error("That viewer has left.")]
    Gone,
    #[error("Only the viewer in control can do this.")]
    NotHolding,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
pub enum ClipboardFailure {
    #[error("Take control before using the computer's clipboard.")]
    NotHolding,
    #[error("The computer did not allow clipboard access.")]
    Denied,
    #[error("The computer cannot share its clipboard on this screen.")]
    Unavailable,
    #[error("The clipboard has no text or image.")]
    Empty,
    #[error("The clipboard content is too large to transfer.")]
    TooLarge,
    #[error("The clipboard could not be accessed.")]
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
pub enum Refusal {
    #[error("This Editor and the computer need compatible versions. The computer supports {host}.")]
    Version { host: Versions },
    #[error("The remote desktop request could not be read.")]
    Malformed,
    #[error("{0}")]
    Entry(EntryFailure),
    #[error("The desktop session expired.")]
    Expired,
    #[error("The person who approved this session signed out.")]
    ApproverLeft,
    #[error("Screen sharing was stopped at the computer.")]
    Stopped,
}
