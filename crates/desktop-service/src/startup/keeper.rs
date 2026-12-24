use std::time::Duration;

pub(super) const RESTART_DELAY: Duration = Duration::from_secs(15);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Owner {
    SignedOut,
    SignedIn,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Process {
    Absent,
    Starting,
    Running(u32),
    Crashed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Step {
    Wait,
    Start,
    Stop(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Keeper {
    Watching,
    Fresh,
    Started,
    Serving { process: u32 },
    Failing { since: Duration },
    StoppedOnPurpose,
}

impl Keeper {
    pub(super) const fn next(self, now: Duration, owner: Owner, process: Process) -> (Self, Step) {
        match owner {
            Owner::SignedIn => match (self, process) {
                (Self::Serving { process: kept }, Process::Running(running)) if kept == running => {
                    (Self::Watching, Step::Stop(running))
                }
                (Self::Started, Process::Starting) => (Self::Started, Step::Wait),
                (Self::Started, Process::Running(running)) => (Self::Watching, Step::Stop(running)),
                (
                    Self::Watching
                    | Self::Fresh
                    | Self::Started
                    | Self::Serving { .. }
                    | Self::Failing { .. }
                    | Self::StoppedOnPurpose,
                    _,
                ) => (Self::Watching, Step::Wait),
            },
            Owner::SignedOut => self.while_signed_out(now, process),
        }
    }

    const fn while_signed_out(self, now: Duration, process: Process) -> (Self, Step) {
        match (self, process) {
            (_, Process::Running(process)) => (Self::Serving { process }, Step::Wait),
            (Self::Watching | Self::Fresh, Process::Absent | Process::Crashed) => {
                (Self::Started, Step::Start)
            }
            (Self::Failing { since }, Process::Absent | Process::Crashed) => {
                if now.saturating_sub(since).as_millis() >= RESTART_DELAY.as_millis() {
                    (Self::Started, Step::Start)
                } else {
                    (self, Step::Wait)
                }
            }
            (Self::Started, Process::Absent)
            | (Self::Started | Self::Serving { .. }, Process::Crashed) => {
                (Self::Failing { since: now }, Step::Wait)
            }
            (Self::Serving { .. } | Self::StoppedOnPurpose, Process::Absent) => {
                (Self::StoppedOnPurpose, Step::Wait)
            }
            (_, Process::Starting) | (Self::StoppedOnPurpose, Process::Crashed) => {
                (self, Step::Wait)
            }
        }
    }
}
