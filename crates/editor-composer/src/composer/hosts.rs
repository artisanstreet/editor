use editor_core::{ConnectionStatus, Core, HostId};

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
}

pub fn host_choices(core: &Core) -> Vec<HostChoice> {
    let shown = core.active_host().map(|host| &host.id);
    core.hosts()
        .filter(|(_, host)| host.outage().is_none() || shown == Some(&host.id))
        .map(|(_, host)| HostChoice {
            id: host.id.clone(),
            name: host.name.clone(),
            reach: Reach::of(&host.status),
        })
        .collect()
}
