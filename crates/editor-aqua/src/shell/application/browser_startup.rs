use crate::core::ConnectionStatus;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Presentation {
    Wait,
    Workspace,
    Fallback,
}

impl Presentation {
    pub(crate) fn for_computer(status: &ConnectionStatus, restored: bool, painted: bool) -> Self {
        match status {
            ConnectionStatus::Connecting if restored && painted => Self::Workspace,
            ConnectionStatus::Live if painted => Self::Workspace,
            ConnectionStatus::Connecting
            | ConnectionStatus::Reconnecting { .. }
            | ConnectionStatus::Live => Self::Wait,
            ConnectionStatus::Offline { .. } => Self::Fallback,
        }
    }
}

#[derive(Default)]
pub(super) enum Startup<Canvas> {
    FirstFrame(Canvas),
    Waiting(Canvas),
    #[default]
    Finished,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Event {
    Drained,
    Presented,
}

impl<Canvas> Startup<Canvas> {
    pub(super) fn update(&mut self, event: Event, finish: impl FnOnce(&Canvas) -> bool) {
        *self = match std::mem::take(self) {
            Self::Finished => Self::Finished,
            Self::FirstFrame(canvas) if event == Event::Drained => Self::FirstFrame(canvas),
            Self::FirstFrame(canvas) | Self::Waiting(canvas) => {
                if finish(&canvas) {
                    Self::Finished
                } else {
                    Self::Waiting(canvas)
                }
            }
        };
    }
}
