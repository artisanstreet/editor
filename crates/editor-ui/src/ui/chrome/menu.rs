#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum Spot {
    Trigger,
    Identity,
    Theme,
    Commands,
    Settings,
    SignOut,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Event {
    Dismissed,
    Pick(Spot),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Effect {
    FlipTheme,
    OpenPalette,
    OpenSettings,
    OpenAccount,
    SignOut,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Menu {
    #[default]
    Closed,
    Open,
}

impl Menu {
    #[must_use]
    pub const fn open(self) -> bool {
        matches!(self, Self::Open)
    }

    pub fn apply(&mut self, event: Event) -> Option<Effect> {
        let (next, effect) = match event {
            Event::Pick(Spot::Trigger) => (
                if self.open() {
                    Self::Closed
                } else {
                    Self::Open
                },
                None,
            ),
            Event::Pick(Spot::Theme) => (*self, Some(Effect::FlipTheme)),
            Event::Pick(Spot::Identity) => (Self::Closed, Some(Effect::OpenAccount)),
            Event::Pick(Spot::Commands) => (Self::Closed, Some(Effect::OpenPalette)),
            Event::Pick(Spot::Settings) => (Self::Closed, Some(Effect::OpenSettings)),
            Event::Pick(Spot::SignOut) => (Self::Closed, Some(Effect::SignOut)),
            Event::Dismissed => (Self::Closed, None),
        };
        *self = next;
        effect
    }
}
