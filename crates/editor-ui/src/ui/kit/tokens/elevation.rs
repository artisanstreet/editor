use crate::ui::chrome::card::{key_shadows, rest_shadows, soft};
use crate::ui::theme::{ArtisanTheme, Cast};
use aqua::ShadowLayer;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Elevation {
    Flat,
    Key,
    Rest,
    Overlay,
}

impl Elevation {
    #[must_use]
    pub(crate) fn shadows(self, theme: &ArtisanTheme) -> Vec<ShadowLayer> {
        match self {
            Self::Flat => Vec::new(),
            Self::Key => key_shadows(theme),
            Self::Rest => rest_shadows(theme),
            Self::Overlay => soft(theme, Cast::OVERLAY),
        }
    }
}
