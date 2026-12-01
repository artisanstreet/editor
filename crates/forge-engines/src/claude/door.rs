#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Door {
    Open,
    HeldForReply,
    Parked,
    Closed,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Awaiting {
    #[default]
    Nothing,
    Title,
    Steer,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Session {
    pub in_turn: bool,
    pub background: bool,
    pub awaiting: Awaiting,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Ending {
    Replied,
    Cancelled,
}

impl Door {
    #[must_use]
    pub(super) const fn takes_input(self) -> bool {
        matches!(self, Self::Open | Self::HeldForReply)
    }

    #[must_use]
    pub(super) const fn after_result(self, session: Session, ending: Ending) -> Self {
        match (self, ending) {
            (Self::Closed, _) | (_, Ending::Cancelled) => Self::Closed,
            (_, Ending::Replied) => Self::settled(session),
        }
    }

    #[must_use]
    pub(super) const fn after_frame(self, session: Session) -> Self {
        match self {
            Self::Open | Self::Parked | Self::Closed => self,
            Self::HeldForReply if session.in_turn => Self::Open,
            Self::HeldForReply => Self::settled(session),
        }
    }

    const fn settled(session: Session) -> Self {
        match session {
            Session {
                awaiting: Awaiting::Steer,
                ..
            } => Self::HeldForReply,
            Session {
                background: true, ..
            } => Self::Parked,
            Session {
                awaiting: Awaiting::Title,
                ..
            } => Self::HeldForReply,
            Session {
                awaiting: Awaiting::Nothing,
                background: false,
                ..
            } => Self::Closed,
        }
    }
}
