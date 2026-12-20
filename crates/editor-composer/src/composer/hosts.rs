use artisan_api::platform::Platform;
use editor_assets::AssetId;
use editor_core::{ConnectionStatus, Core, HostId, HostKind};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reach {
    Live,
    Connecting,
    Offline,
}

impl Reach {
    fn of(status: &ConnectionStatus) -> Self {
        match status {
            ConnectionStatus::Live => Self::Live,
            ConnectionStatus::Connecting | ConnectionStatus::Reconnecting { .. } => {
                Self::Connecting
            }
            ConnectionStatus::Offline { .. } => Self::Offline,
        }
    }

    pub(crate) const fn detail(self) -> Option<&'static str> {
        match self {
            Self::Live => None,
            Self::Connecting => Some("Connecting"),
            Self::Offline => Some("Offline"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostChoice {
    pub(crate) id: HostId,
    pub(crate) name: String,
    pub(crate) reach: Reach,
    pub(crate) platform: Platform,
}

impl HostChoice {
    pub(crate) const fn glyph(&self) -> AssetId {
        match self.platform {
            Platform::Windows => AssetId::SIMPLE_ICONS_WINDOWS11,
            Platform::Mac => AssetId::SIMPLE_ICONS_APPLE,
            Platform::Linux => AssetId::SIMPLE_ICONS_LINUX,
            Platform::Unreported => AssetId::TABLER_DEVICE_LAPTOP,
        }
    }
}

fn platform_of(reported: Platform, kind: &HostKind) -> Platform {
    match (reported, kind) {
        (Platform::Unreported, HostKind::Wsl { .. }) => Platform::Linux,
        (Platform::Unreported, HostKind::Local) => Platform::current(),
        (reported, _) => reported,
    }
}

pub fn host_choices(core: &Core) -> Vec<HostChoice> {
    let shown = core.active_host().map(|host| &host.id);
    core.hosts()
        .filter(|(_, host)| host.outage().is_none() || shown == Some(&host.id))
        .map(|(config, host)| HostChoice {
            id: host.id.clone(),
            name: host.name.clone(),
            reach: Reach::of(&host.status),
            platform: platform_of(host.platform, &config.kind),
        })
        .collect()
}

#[cfg(test)]
#[path = "../../tests/composer/hosts.rs"]
mod tests;
