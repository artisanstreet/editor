use crate::core::Problem;
use artisan_api::desktop::{
    Failure,
    shared::{
        CaptureFailure, ClipboardFailure, Control, EntryFailure, Holder, HostPlatform,
        InputFailure, Notice, Obstacle, Participant, ParticipantId, Permission, Prompt, Refusal,
        Role, Roster, Scene, Stage, Upkeep,
    },
};
use editor_core::desktop::Ended;

pub(super) fn participant(roster: &Roster, id: ParticipantId) -> Option<&Participant> {
    roster
        .participants
        .iter()
        .find(|participant| participant.id == id)
}

pub(super) fn name(roster: &Roster, participant: &Participant) -> String {
    match participant.role {
        Role::Person if participant.id == roster.you => format!("{} (you)", participant.name),
        Role::Person => participant.name.clone(),
        Role::Agent { .. } => format!("{} (agent)", participant.name),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Hold {
    You,
    Free,
    AtTheComputer,
    Agent(ParticipantId),
    Person(ParticipantId),
}

impl Hold {
    pub(super) fn of(roster: &Roster) -> Self {
        match roster.holder {
            Holder::Nobody => Self::Free,
            Holder::SomeoneAtTheComputer => Self::AtTheComputer,
            Holder::Participant(id) if id == roster.you => Self::You,
            Holder::Participant(id) => match participant(roster, id).map(|holder| &holder.role) {
                Some(Role::Agent { .. }) => Self::Agent(id),
                Some(Role::Person) | None => Self::Person(id),
            },
        }
    }

    pub(super) const fn yields(self) -> bool {
        !matches!(self, Self::Person(_))
    }
}

pub(super) fn holding(roster: &Roster, stage: Stage) -> String {
    if !stage.controllable() {
        return "View only".into();
    }
    let named = |id| {
        participant(roster, id).map_or_else(
            || "Someone has control".to_owned(),
            |holder| match holder.role {
                Role::Person => format!("{} has control", holder.name),
                Role::Agent { .. } => format!("{} (agent) has control", holder.name),
            },
        )
    };
    match Hold::of(roster) {
        Hold::You => "You have control".into(),
        Hold::Free => "Nobody has control".into(),
        Hold::AtTheComputer => "Someone is using it".into(),
        Hold::Agent(id) | Hold::Person(id) => named(id),
    }
}

const fn obstacle(obstacle: Obstacle) -> &'static str {
    match obstacle {
        Obstacle::Permission(permission) => missing(permission),
        Obstacle::SystemForbids => "The system doesn’t allow this screen to be shared.",
        Obstacle::AnotherAccount => "Another account is using the computer.",
        Obstacle::DisplayAsleep => "The display is asleep.",
    }
}

pub(super) const fn missing(permission: Permission) -> &'static str {
    match permission {
        Permission::ScreenRecording => {
            "Allow Screen Recording for Artisan in the computer’s Privacy & Security settings. If macOS then asks to bypass the system private window picker, choose Allow."
        }
        Permission::InputControl => {
            "macOS on that computer doesn’t let Artisan use its keyboard and pointer. In Artisan Editor on the Mac, open Settings, then Remote Desktops, and choose Allow."
        }
        Permission::RemoteDesktop => {
            "Allow Remote Desktop for Artisan in the computer’s Privacy & Security settings."
        }
        Permission::DesktopPortal => {
            "Approve screen sharing in the window on the computer’s own screen."
        }
    }
}

const fn place(scene: Scene) -> &'static str {
    match scene {
        Scene::Desktop => "The desktop",
        Scene::Locked => "The lock screen",
        Scene::SignIn => "The sign-in screen",
        Scene::Protected(Prompt::Administrator) => "A prompt for administrator approval",
        Scene::Protected(Prompt::Privacy) => "A system privacy prompt",
        Scene::Protected(Prompt::Credentials) => "A prompt for a password",
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Message {
    pub(super) title: String,
    pub(super) detail: Option<String>,
}

pub(super) fn stage(stage: Stage) -> Option<Message> {
    let message = |title: String, detail: Option<&str>| {
        Some(Message {
            title,
            detail: detail.map(str::to_owned),
        })
    };
    match stage {
        Stage::Starting => message("Starting the screen…".into(), None),
        Stage::NoDisplay => message(
            "This computer has no display".into(),
            Some("Connect or turn on a display to see its screen."),
        ),
        Stage::Hidden {
            scene,
            obstacle: by,
        } => message(
            format!("{} can’t be shown", place(scene)),
            Some(obstacle(by)),
        ),
        Stage::Showing {
            control: Control::Blocked(by),
            scene,
        } => message(
            format!("{} can be seen but not controlled", place(scene)),
            Some(obstacle(by)),
        ),
        Stage::Showing {
            control: Control::Possible,
            scene: Scene::Desktop,
        } => None,
        Stage::Showing {
            control: Control::Possible,
            scene,
        } => message(
            match scene {
                Scene::Locked => "The computer is locked",
                Scene::SignIn => "Nobody is signed in",
                Scene::Protected(_) => "The system is asking for approval",
                Scene::Desktop => unreachable!("invariant: the open desktop has no message"),
            }
            .into(),
            None,
        ),
    }
}

pub(super) const fn upkeep(upkeep: Upkeep) -> Option<&'static str> {
    match upkeep {
        Upkeep::Current => None,
        Upkeep::UpdateLater => {
            Some("An administrator can update remote desktop on this computer later.")
        }
    }
}

pub(super) const fn hidden(stage: Stage) -> bool {
    !matches!(stage, Stage::Showing { .. })
}

pub(super) fn notice(notice: Notice, roster: &Roster) -> String {
    match notice {
        Notice::Input(InputFailure::NotHolding) => match Hold::of(roster) {
            Hold::Person(id) | Hold::Agent(id) => participant(roster, id).map_or_else(
                || InputFailure::NotHolding.to_string(),
                |holder| format!("{} is controlling this computer.", holder.name),
            ),
            Hold::You | Hold::Free | Hold::AtTheComputer => InputFailure::NotHolding.to_string(),
        },
        Notice::Input(InputFailure::Blocked(by)) | Notice::Capture(CaptureFailure::Blocked(by)) => {
            obstacle(by).into()
        }
        Notice::Input(
            failure @ (InputFailure::Untypable | InputFailure::Unsupported | InputFailure::Failed),
        ) => failure.to_string(),
        Notice::Control(failure) => failure.to_string(),
        Notice::ControlDeclined => "Your request for control was declined.".into(),
        Notice::Clipboard(ClipboardFailure::TooLarge) => {
            "That is too large for the clipboard to carry between computers.".into()
        }
        Notice::Clipboard(failure) => failure.to_string(),
        Notice::Capture(CaptureFailure::DisplayGone { .. }) => {
            "That display was disconnected, so another one is shown.".into()
        }
        Notice::Capture(failure @ CaptureFailure::Failed) => failure.to_string(),
    }
}

pub(super) const fn setup(platform: HostPlatform) -> &'static str {
    match platform {
        HostPlatform::Windows => {
            "Run this command in a terminal on the computer. Windows asks for administrator approval once. It installs the service that shows the lock screen, sign-in screen and administrator prompts."
        }
        HostPlatform::Macos => {
            "Run this command in Terminal on the Mac, then follow the steps that open there while you are still at the Mac. macOS asks for every permission right away."
        }
        HostPlatform::Linux => {
            "Run this command in a terminal on the computer. It asks for administrator rights once and installs the service that shows the lock screen and sign-in screen."
        }
    }
}

pub(super) fn problem(ended: &Ended) -> Problem {
    match ended {
        Ended::Refused(refusal) => refused(refusal),
        Ended::Legacy(failure) => legacy(failure),
        Ended::Connection(source) => {
            Problem::calling_forge("Couldn’t open the remote desktop.", source)
        }
        Ended::Silent => Problem::caused_by(
            "The computer stopped responding. Check the connection and try again.",
            ended,
        ),
        Ended::Protocol(_) => Problem::caused_by("Couldn’t follow the remote screen.", ended),
    }
}

fn refused(refusal: &Refusal) -> Problem {
    match refusal {
        Refusal::Entry(EntryFailure::PlanRequired) => extension(),
        Refusal::Entry(EntryFailure::PermissionMissing(needed)) => Problem::new(missing(*needed)),
        Refusal::Entry(EntryFailure::OnWindows { computer }) => Problem::new(on_windows(computer)),
        Refusal::Version { .. } => Problem::new(
            "This Editor and the computer run versions of Artisan that don’t work together. Update both, then try again.",
        ),
        Refusal::Entry(
            EntryFailure::ServiceMissing
            | EntryFailure::ServiceOutdated
            | EntryFailure::Declined
            | EntryFailure::ApprovalExpired
            | EntryFailure::AnotherAccount
            | EntryFailure::HelperFailed,
        )
        | Refusal::Malformed
        | Refusal::Expired
        | Refusal::ApproverLeft
        | Refusal::Stopped => Problem::new(refusal.to_string()),
    }
}

pub(super) fn on_windows(computer: &str) -> String {
    format!(
        "This Forge runs inside WSL, which has no desktop of its own. Open {computer} instead, with Artisan installed on Windows."
    )
}

fn extension() -> Problem {
    Problem::new(
        "Remote desktop over ADR requires the ADR extension. Connect directly to use remote desktop without it.",
    )
}

fn legacy(failure: &Failure) -> Problem {
    match failure {
        Failure::Unsupported => Problem::new(
            "Desktop sharing needs an active Windows or Wayland desktop, or Artisan Screen on an Apple silicon Mac.",
        ),
        Failure::Disabled => {
            Problem::new("Artisan Screen couldn’t start. Finish setup on the Mac, then try again.")
        }
        Failure::Permissions => Problem::new(
            "On the Mac, open System Settings and allow Screen Recording and Accessibility for Artisan Screen under Privacy & Security.",
        ),
        Failure::PlusRequired => extension(),
        Failure::Busy
        | Failure::Expired
        | Failure::Declined
        | Failure::ApprovalExpired
        | Failure::DesktopUnavailable
        | Failure::PortalUnavailable
        | Failure::Input
        | Failure::Capture => Problem::new(failure.to_string()),
    }
}

pub(super) const fn recovers(ended: &Ended) -> bool {
    matches!(
        ended,
        Ended::Connection(_) | Ended::Silent | Ended::Refused(Refusal::Expired)
    )
}

#[cfg(test)]
#[path = "../../../../tests/shell/root/desktop/words.rs"]
mod tests;
