use editor_core::{EditorFiles, config_file};
use serde::{Deserialize, Serialize};
use std::{cell::Cell, num::NonZeroU8, path::PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Volume {
    Audible(NonZeroU8),
    Muted(NonZeroU8),
}

impl Default for Volume {
    fn default() -> Self {
        Self::Audible(NonZeroU8::new(100).expect("invariant: full volume is nonzero"))
    }
}

thread_local! {
    static LEVEL: Cell<Volume> = Cell::new(Volume::load());
}

fn location() -> Result<PathBuf, editor_core::DataDirError> {
    Ok(EditorFiles::default_location()?
        .paths()?
        .state()
        .join("video-volume.json"))
}

impl Volume {
    fn load() -> Self {
        let path = match location() {
            Ok(path) => path,
            Err(error) => {
                tracing::warn!(error=%diagnostics::chain(&error), "locate video volume");
                return Self::default();
            }
        };
        match config_file::read(&path) {
            Ok(value) => value,
            Err(error) => {
                tracing::warn!(error=%diagnostics::chain(&error), "read video volume");
                Self::default()
            }
        }
    }

    pub(super) fn save(self) {
        match location() {
            Ok(path) => {
                if let Err(error) = config_file::write(&path, &self) {
                    tracing::warn!(error=%diagnostics::chain(&error), "save video volume");
                }
            }
            Err(error) => tracing::warn!(error=%diagnostics::chain(&error), "locate video volume"),
        }
    }

    pub(super) fn current() -> Self {
        LEVEL.get()
    }

    pub(super) fn apply(self) {
        LEVEL.set(self);
    }

    pub(super) const fn percent(self) -> u8 {
        match self {
            Self::Audible(level) => {
                if level.get() > 100 {
                    100
                } else {
                    level.get()
                }
            }
            Self::Muted(_) => 0,
        }
    }

    pub(super) const fn toggle(self) -> Self {
        match self {
            Self::Audible(level) => Self::Muted(level),
            Self::Muted(level) => Self::Audible(level),
        }
    }

    pub(super) fn at_height(self, offset: f32, height: f32) -> Self {
        let share = (1.0 - offset / height.max(1.0)).clamp(0.0, 1.0);
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "rounded percentage is in 0..=100"
        )]
        let percent = (share * 100.0).round() as u8;
        self.at(percent)
    }

    pub(super) fn at(self, percent: u8) -> Self {
        match (NonZeroU8::new(percent.min(100)), self) {
            (Some(level), _) => Self::Audible(level),
            (None, Self::Audible(level) | Self::Muted(level)) => Self::Muted(level),
        }
    }
}

#[cfg(test)]
#[path = "../../../../tests/ui/media/video/volume.rs"]
mod tests;
