use super::input::Chord;
use artisan_api::desktop::{Keyboard, Quality};
use editor_core::{EditorFiles, ForgePath, HostId, config_file};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Default, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(super) enum LayoutKeys {
    #[default]
    Familiar,
    Native,
    Physical,
    Custom,
}
impl LayoutKeys {
    pub(super) fn mode(self) -> Keyboard {
        match self {
            Self::Familiar => Keyboard::Familiar,
            Self::Native | Self::Custom => Keyboard::Native,
            Self::Physical => Keyboard::Physical,
        }
    }
}
#[derive(Clone, Default, Deserialize, Serialize)]
pub(super) struct Preferences {
    pub quality: Quality,
    pub keyboard: LayoutKeys,
    #[serde(default)]
    pub bindings: Vec<(Chord, Chord)>,
    pub limit: Limit,
    #[serde(default)]
    pub actual: bool,
}

#[derive(Clone, Copy, Default, Deserialize, Serialize, PartialEq, Eq)]
pub(super) enum Limit {
    #[default]
    Unlimited,
    Ten,
    Fifty,
    Hundred,
}

impl Limit {
    pub(super) fn mbps(self) -> Option<u32> {
        match self {
            Self::Unlimited => None,
            Self::Ten => Some(10),
            Self::Fifty => Some(50),
            Self::Hundred => Some(100),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub(super) enum Error {
    #[error(transparent)]
    Load(#[from] config_file::ReadConfigError),
    #[error(transparent)]
    Save(#[from] config_file::WriteConfigError),
}

pub(super) struct Profile {
    pub host: HostId,
    pub path: ForgePath,
    file: std::path::PathBuf,
}

impl Profile {
    pub(super) fn new(host: HostId, path: ForgePath, files: &EditorFiles) -> Self {
        let name = if path == ForgePath::Relay {
            "desktop-adr.json"
        } else {
            "desktop.json"
        };
        Self {
            host,
            path,
            file: files.dir.join(name),
        }
    }
    pub(super) fn load(&self) -> Result<Preferences, Error> {
        let profiles: BTreeMap<HostId, Preferences> = config_file::read(&self.file)?;
        Ok(profiles
            .get(&self.host)
            .cloned()
            .unwrap_or_else(Preferences::default))
    }
    pub(super) fn save(&self, settings: Preferences) -> Result<(), Error> {
        let path = &self.file;
        let mut profiles: BTreeMap<HostId, Preferences> = config_file::read(path)?;
        profiles.insert(self.host.clone(), settings);
        Ok(config_file::write(path, &profiles)?)
    }
}
