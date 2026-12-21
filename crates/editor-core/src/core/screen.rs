use crate::core::hosts::HostId;
use artisan_api::{EngineId, ProjectId, ThreadId};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DraggedThread {
    pub host: HostId,
    pub thread: ThreadId,
    pub title: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Screen {
    Home,
    Thread {
        host: HostId,
        thread: ThreadId,
    },
    NewThread {
        host: HostId,
        project: Option<ProjectId>,
    },
    Settings(SettingsPage),
    Marketplace,
    Computers,
    RemoteDesktop {
        host: HostId,
    },
    Usage,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SettingsPage {
    General,
    Experiments,
    Daemon,
    DaemonModels,
    DaemonActivity,
    Section(SettingsSection),
    Hosts,
    About,
    Threads,
    GlobalPrompt,
    Memory,
    Extensions,
    Speech,
    RemoteDesktops,
    Account,
    Engine(EngineId),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SettingsSection {
    Appearance,
    Streaming,
    ModelOptions,
    Notifications,
    Performance,
    Automation,
    Assistance,
    Archive,
    Installation(EngineId),
    Behaviour(EngineId),
    Account(EngineId),
    McpServers,
    Skills,
    Browser,
}

impl SettingsSection {
    #[must_use]
    const fn parent(self) -> SettingsPage {
        match self {
            Self::Appearance
            | Self::Streaming
            | Self::ModelOptions
            | Self::Notifications
            | Self::Performance => SettingsPage::General,
            Self::Automation | Self::Assistance | Self::Archive => SettingsPage::Threads,
            Self::Installation(engine) | Self::Behaviour(engine) | Self::Account(engine) => {
                SettingsPage::Engine(engine)
            }
            Self::McpServers | Self::Skills | Self::Browser => SettingsPage::Extensions,
        }
    }

    #[must_use]
    const fn name(self) -> &'static str {
        match self {
            Self::Appearance => "appearance",
            Self::Streaming => "streaming",
            Self::ModelOptions => "model-options",
            Self::Notifications => "notifications",
            Self::Performance => "performance",
            Self::Automation => "automation",
            Self::Assistance => "assistance",
            Self::Archive => "archive",
            Self::Installation(_) => "installation",
            Self::Behaviour(_) => "behaviour",
            Self::Account(_) => "account",
            Self::McpServers => "mcp-servers",
            Self::Skills => "skills",
            Self::Browser => "browser",
        }
    }

    #[must_use]
    const fn label(self) -> &'static str {
        match self {
            Self::Appearance => "Appearance",
            Self::Streaming => "Text Streaming",
            Self::ModelOptions => "Model options",
            Self::Notifications => "Notifications",
            Self::Performance => "Performance",
            Self::Automation => "Recovery & continuation",
            Self::Assistance => "Assistance",
            Self::Archive => "Archive",
            Self::Installation(_) => "Installation",
            Self::Behaviour(_) => "Behaviour",
            Self::Account(_) => "Account",
            Self::McpServers => "MCPs",
            Self::Skills => "Skills",
            Self::Browser => "Browser",
        }
    }
}

impl SettingsPage {
    #[must_use]
    pub const fn available(self, daemon: bool) -> bool {
        match self {
            Self::Daemon | Self::DaemonModels | Self::DaemonActivity => daemon,
            Self::Threads
            | Self::GlobalPrompt
            | Self::Section(
                SettingsSection::Streaming
                | SettingsSection::Automation
                | SettingsSection::Archive
                | SettingsSection::Assistance,
            ) => !daemon,
            Self::General
            | Self::Memory
            | Self::RemoteDesktops
            | Self::Hosts
            | Self::About
            | Self::Experiments
            | Self::Extensions
            | Self::Speech
            | Self::Account
            | Self::Engine(_)
            | Self::Section(
                SettingsSection::Appearance
                | SettingsSection::ModelOptions
                | SettingsSection::Notifications
                | SettingsSection::Performance
                | SettingsSection::Installation(_)
                | SettingsSection::Behaviour(_)
                | SettingsSection::Account(_)
                | SettingsSection::McpServers
                | SettingsSection::Skills
                | SettingsSection::Browser,
            ) => true,
        }
    }

    #[must_use]
    pub const fn parent(self) -> Self {
        match self {
            Self::Section(section) => section.parent(),
            Self::GlobalPrompt => Self::Threads,
            page @ (Self::General
            | Self::Experiments
            | Self::Daemon
            | Self::DaemonModels
            | Self::DaemonActivity
            | Self::Hosts
            | Self::About
            | Self::Threads
            | Self::Memory
            | Self::Extensions
            | Self::Speech
            | Self::RemoteDesktops
            | Self::Account
            | Self::Engine(_)) => page,
        }
    }

    #[must_use]
    pub fn sections(self) -> Vec<SettingsSection> {
        use SettingsSection as S;
        match self.parent() {
            Self::General => vec![
                S::Appearance,
                S::Streaming,
                S::ModelOptions,
                S::Notifications,
                S::Performance,
            ],
            Self::Threads => vec![S::Automation, S::Assistance, S::Archive],
            Self::Engine(engine) => {
                let mut sections = vec![S::Installation(engine)];
                if !engine.behaviours().is_empty() {
                    sections.push(S::Behaviour(engine));
                }
                sections.push(S::Account(engine));
                sections
            }
            Self::Extensions => vec![S::McpServers, S::Skills, S::Browser],
            Self::Section(_)
            | Self::Experiments
            | Self::Daemon
            | Self::DaemonModels
            | Self::DaemonActivity
            | Self::Hosts
            | Self::About
            | Self::GlobalPrompt
            | Self::Memory
            | Self::Speech
            | Self::RemoteDesktops
            | Self::Account => Vec::new(),
        }
    }

    #[must_use]
    pub fn shows(self, section: SettingsSection) -> bool {
        match self {
            Self::Section(selected) => selected == section,
            Self::General
            | Self::Experiments
            | Self::Daemon
            | Self::DaemonModels
            | Self::DaemonActivity
            | Self::Hosts
            | Self::About
            | Self::Threads
            | Self::GlobalPrompt
            | Self::Memory
            | Self::Extensions
            | Self::Speech
            | Self::RemoteDesktops
            | Self::Account
            | Self::Engine(_) => true,
        }
    }

    pub(crate) const ALL: &[(Self, &'static str)] = &[
        (Self::General, "general"),
        (Self::Experiments, "experiments"),
        (Self::Daemon, "daemon"),
        (Self::DaemonModels, "daemon-models"),
        (Self::DaemonActivity, "daemon-activity"),
        (Self::Account, "account"),
        (Self::Hosts, "hosts"),
        (Self::About, "about"),
        (Self::Threads, "threads"),
        (Self::GlobalPrompt, "global-prompt"),
        (Self::Memory, "memory"),
        (Self::Extensions, "extensions"),
        #[cfg(not(target_arch = "wasm32"))]
        (Self::Speech, "speech"),
        (Self::RemoteDesktops, "remote-desktops"),
        (Self::Engine(EngineId::ALL[0]), "engines"),
    ];

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Experiments => "Experiments",
            Self::Daemon => "Assistant",
            Self::DaemonModels => "Models",
            Self::DaemonActivity => "Activity",
            Self::Section(section) => section.label(),
            Self::Hosts => "Computers",
            Self::About => "About",
            Self::Account => "Account",
            Self::Threads => "Threads",
            Self::GlobalPrompt => "Global Prompt",
            Self::Memory => "Memory",
            Self::Extensions => "Extensions",
            Self::Speech => "Speech",
            Self::RemoteDesktops => "Remote Desktops",
            Self::Engine(engine) => engine.display_name(),
        }
    }

    #[must_use]
    pub(crate) fn from_name(name: &str) -> Option<Self> {
        let (parent, section) = if let Some(rest) = name.strip_prefix("engines/") {
            match rest.split_once('/') {
                Some((engine, section)) => (Self::Engine(engine.parse().ok()?), Some(section)),
                None => return rest.parse().ok().map(Self::Engine),
            }
        } else {
            let (parent, section) = name
                .split_once('/')
                .map_or((name, None), |(parent, section)| (parent, Some(section)));
            let page = Self::ALL
                .iter()
                .find_map(|(page, page_name)| (*page_name == parent).then_some(*page))?;
            (page, section)
        };
        if parent == Self::Engine(EngineId::Claude) && section == Some("claude-ai") {
            return Some(parent);
        }
        section.map_or(Some(parent), |name| {
            parent
                .sections()
                .into_iter()
                .find(|section| section.name() == name)
                .map(Self::Section)
        })
    }
}

impl Screen {
    #[must_use]
    pub const fn host(&self) -> Option<&HostId> {
        match self {
            Self::Thread { host, .. }
            | Self::NewThread { host, .. }
            | Self::RemoteDesktop { host } => Some(host),
            Self::Home | Self::Settings(_) | Self::Marketplace | Self::Computers | Self::Usage => {
                None
            }
        }
    }

    #[must_use]
    pub const fn thread(&self) -> Option<&ThreadId> {
        match self {
            Self::Thread { thread, .. } => Some(thread),
            Self::Home
            | Self::NewThread { .. }
            | Self::Settings(_)
            | Self::Marketplace
            | Self::Computers
            | Self::RemoteDesktop { .. }
            | Self::Usage => None,
        }
    }

    pub fn from_link(link: &str) -> Result<Self, DeepLinkError> {
        if !link.starts_with("artisan:") {
            return Err(DeepLinkError::NotALink);
        }
        let url = url::Url::parse(link).map_err(|source| DeepLinkError::Url {
            link: link.to_owned(),
            source,
        })?;
        let refused = |reason| DeepLinkError::Refused {
            link: link.to_owned(),
            reason,
        };
        if url.scheme() != "artisan" {
            return Err(DeepLinkError::NotALink);
        }
        if url.query().is_some() || url.fragment().is_some() {
            return Err(refused("it carries a query or fragment"));
        }
        if !url.username().is_empty() || url.password().is_some() || url.port().is_some() {
            return Err(refused("it names a user or port"));
        }
        let kind = url
            .host_str()
            .ok_or_else(|| refused("it names no screen"))?;
        let path = url.path();
        let path = path.strip_prefix('/').unwrap_or(path);
        let path = path.strip_suffix('/').unwrap_or(path);
        let parts: Vec<&str> = if path.is_empty() {
            Vec::new()
        } else {
            path.split('/').collect()
        };
        let id = |part: &str| {
            let valid = !part.is_empty()
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'));
            if valid {
                Ok(part.to_owned())
            } else {
                Err(refused(
                    "an identifier is empty or holds characters ids never use",
                ))
            }
        };
        let settings = |name: &str| {
            SettingsPage::from_name(name)
                .map(Self::Settings)
                .ok_or_else(|| refused("there is no such settings page"))
        };
        match (kind, parts.as_slice()) {
            ("thread", [host, thread]) => Ok(Self::Thread {
                host: HostId(id(host)?),
                thread: ThreadId(id(thread)?),
            }),
            ("new", [host]) => Ok(Self::NewThread {
                host: HostId(id(host)?),
                project: None,
            }),
            ("new", [host, project]) => Ok(Self::NewThread {
                host: HostId(id(host)?),
                project: Some(ProjectId(id(project)?)),
            }),
            ("settings", []) => Ok(Self::Settings(SettingsPage::General)),
            ("settings", rest) => settings(&rest.join("/")),
            ("marketplace", []) => Ok(Self::Marketplace),
            ("computers", []) => Ok(Self::Computers),
            ("usage", []) => Ok(Self::Usage),
            _ => Err(refused("it names no screen the Editor has")),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum DeepLinkError {
    #[error("not an artisan:// link")]
    NotALink,
    #[error("read the link {link}")]
    Url {
        link: String,
        #[source]
        source: url::ParseError,
    },
    #[error("the link {link} opens nothing because {reason}")]
    Refused { link: String, reason: &'static str },
}
