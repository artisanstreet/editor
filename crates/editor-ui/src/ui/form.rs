use editor_core::Display;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Form {
    #[default]
    Desktop,
    Narrow,
    Short,
}

const NARROW_BELOW: f32 = 600.0;
const SHORT_BELOW: f32 = 480.0;

impl Form {
    #[must_use]
    pub fn on(display: Display, width: f32, height: f32) -> Self {
        match (display, Self::of(width, height)) {
            (Display::PhoneBrowser, Self::Desktop) if width < height => Self::Narrow,
            (Display::PhoneBrowser, Self::Desktop) => Self::Short,
            (Display::PhoneBrowser | Display::Standard, form) => form,
        }
    }

    #[must_use]
    pub fn of(width: f32, height: f32) -> Self {
        if width < NARROW_BELOW {
            Self::Narrow
        } else if height < SHORT_BELOW {
            Self::Short
        } else {
            Self::Desktop
        }
    }

    #[must_use]
    pub const fn phone(self) -> bool {
        match self {
            Self::Narrow | Self::Short => true,
            Self::Desktop => false,
        }
    }
}
