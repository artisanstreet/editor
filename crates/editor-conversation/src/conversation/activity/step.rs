use super::{ActivityCategory, category, count_label};
use artisan_api::activity::{App, Target, first_line};
use artisan_api::{AgentAction, Item, ItemId, ItemKind, MessageDirection, Status, ToolKind};
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Deed {
    Spawned,
    Messaged,
    HeardFrom,
    WaitedFor,
    Stopped,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Peer {
    Agent(Option<String>),
    Thread(Option<String>),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Step {
    Counted(ActivityCategory),
    With { deed: Deed, peers: Vec<Peer> },
    SpawnCall,
}

impl Deed {
    const fn verb(self) -> &'static str {
        match self {
            Self::Spawned => "spawned",
            Self::Messaged => "messaged",
            Self::HeardFrom => "heard from",
            Self::WaitedFor => "waited for",
            Self::Stopped => "stopped",
        }
    }

    const fn category(self) -> ActivityCategory {
        match self {
            Self::Spawned | Self::WaitedFor | Self::Stopped => ActivityCategory::Subagent,
            Self::Messaged | Self::HeardFrom => ActivityCategory::Message,
        }
    }

    fn clause(self, peers: &[Peer]) -> String {
        let named: Vec<&Peer> = peers.iter().filter(|peer| peer.name().is_some()).collect();
        let distinct = match self {
            Self::Spawned => named.len(),
            Self::Messaged | Self::HeardFrom | Self::WaitedFor | Self::Stopped => named
                .iter()
                .filter_map(|peer| peer.name())
                .collect::<BTreeSet<_>>()
                .len(),
        };
        let count = distinct + peers.len() - named.len();
        let threads = peers.iter().any(|peer| matches!(peer, Peer::Thread(_)));
        let whom = match (count, peers.first()) {
            (1, Some(Peer::Agent(Some(name)))) => name.clone(),
            (1, Some(Peer::Thread(Some(title)))) => format!("\u{201c}{title}\u{201d}"),
            (1, Some(Peer::Agent(None))) => "an agent".to_owned(),
            (1, Some(Peer::Thread(None))) => "another thread".to_owned(),
            (count, _) if threads => editor_ui::locale::count(count, "thread", "threads"),
            (count, _) => editor_ui::locale::count(count, "agent", "agents"),
        };
        format!("{} {whom}", self.verb())
    }
}

impl Peer {
    fn name(&self) -> Option<&str> {
        match self {
            Self::Agent(name) | Self::Thread(name) => name.as_deref(),
        }
    }
}

impl Step {
    pub(crate) fn of(item: &Item, agent: impl Fn(&ItemId) -> Option<String>) -> Option<Self> {
        let counted = Self::Counted(category(item)?);
        let with = |deed, peers| Self::With { deed, peers };
        Some(match &item.kind {
            ItemKind::Agent { .. } => with(Deed::Spawned, vec![Peer::Agent(item.agent_label())]),
            ItemKind::UserMessage {
                from_agent: Some(from),
                ..
            } => with(Deed::HeardFrom, vec![Peer::Agent(agent(from))]),
            ItemKind::Tool { tool, title, .. } => match tool {
                ToolKind::AgentMessage {
                    target, direction, ..
                } => {
                    let peers = vec![Peer::Agent(target.as_ref().and_then(agent))];
                    match direction {
                        MessageDirection::Sent => with(Deed::Messaged, peers),
                        MessageDirection::Received => with(Deed::HeardFrom, peers),
                        MessageDirection::Report => counted,
                    }
                }
                ToolKind::Agents {
                    action,
                    addresses,
                    targets,
                } => {
                    let mut peers: Vec<Peer> =
                        targets.iter().map(|id| Peer::Agent(agent(id))).collect();
                    match action {
                        AgentAction::Wait => {
                            let known = addresses.len().max(1);
                            peers.resize(known.max(peers.len()), Peer::Agent(None));
                            with(Deed::WaitedFor, peers)
                        }
                        AgentAction::Stop if !peers.is_empty() => with(Deed::Stopped, peers),
                        AgentAction::Stop | AgentAction::List => counted,
                    }
                }
                ToolKind::Mcp {
                    server,
                    tool,
                    input,
                } => Self::own_call(
                    &Target::mcp(server, tool, input.as_ref()),
                    title.as_deref(),
                    item.status,
                )
                .unwrap_or(counted),
                ToolKind::Other { name, input } => {
                    Target::other(name, title.as_deref(), input.as_ref())
                        .and_then(|target| Self::own_call(&target, None, item.status))
                        .unwrap_or(counted)
                }
                ToolKind::Shell { .. }
                | ToolKind::Read { .. }
                | ToolKind::Edit { .. }
                | ToolKind::Search { .. }
                | ToolKind::WebSearch { .. }
                | ToolKind::WebFetch { .. }
                | ToolKind::ViewImage { .. }
                | ToolKind::Workflow { .. } => counted,
            },
            ItemKind::UserMessage { .. }
            | ItemKind::AssistantMessage { .. }
            | ItemKind::Question { .. }
            | ItemKind::Plan { .. }
            | ItemKind::Image { .. }
            | ItemKind::Compaction { .. }
            | ItemKind::Notice { .. }
            | ItemKind::Error { .. } => counted,
        })
    }

    fn own_call(target: &Target<'_>, title: Option<&str>, status: Status) -> Option<Self> {
        let Some((App::Editor, tool)) = target.own() else {
            return None;
        };
        if matches!(
            status,
            Status::Failed | Status::Declined | Status::Cancelled
        ) {
            return None;
        }
        let title = title
            .map(first_line)
            .filter(|title| !title.is_empty())
            .map(str::to_owned);
        let (deed, peers) = match tool {
            "spawn_agent" => return Some(Self::SpawnCall),
            "message_agent" => (Deed::Messaged, vec![Peer::Agent(title)]),
            "message_thread" => (Deed::Messaged, vec![Peer::Thread(title)]),
            "cancel_agent" => (Deed::Stopped, vec![Peer::Agent(title)]),
            "cancel_thread" => (Deed::Stopped, vec![Peer::Thread(title)]),
            "wait_for_agents" => (
                Deed::WaitedFor,
                title.map_or_else(
                    || vec![Peer::Agent(None)],
                    |names| {
                        names
                            .split(", ")
                            .map(|name| Peer::Agent(Some(name.to_owned())))
                            .collect()
                    },
                ),
            ),
            _ => return None,
        };
        Some(Self::With { deed, peers })
    }

    const fn category(&self) -> ActivityCategory {
        match self {
            Self::Counted(category) => *category,
            Self::With { deed, .. } => deed.category(),
            Self::SpawnCall => ActivityCategory::Subagent,
        }
    }
}

enum Clause {
    Counted(ActivityCategory, usize),
    With(Deed, Vec<Peer>),
}

impl Clause {
    fn count(clauses: &mut Vec<Self>, category: ActivityCategory) {
        let kind = std::mem::discriminant(&category);
        let known = clauses.iter_mut().find_map(|clause| match clause {
            Self::Counted(known, count) if std::mem::discriminant(known) == kind => Some(count),
            Self::Counted(..) | Self::With(..) => None,
        });
        match known {
            Some(count) => *count += category.units(),
            None => clauses.push(Self::Counted(category, category.units())),
        }
    }

    fn join(clauses: &mut Vec<Self>, deed: Deed, peers: &[Peer]) {
        let known = clauses.iter_mut().find_map(|clause| match clause {
            Self::With(known, all) if *known == deed => Some(all),
            Self::Counted(..) | Self::With(..) => None,
        });
        match known {
            Some(all) => all.extend_from_slice(peers),
            None => clauses.push(Self::With(deed, peers.to_vec())),
        }
    }

    fn text(&self) -> String {
        match self {
            Self::Counted(category, count) => count_label(*category, *count),
            Self::With(deed, peers) => deed.clause(peers),
        }
    }
}

pub(crate) fn chain_clause(steps: &[Step]) -> String {
    let spawned = steps.iter().any(|step| {
        matches!(
            step,
            Step::With {
                deed: Deed::Spawned,
                ..
            }
        )
    });
    let mut clauses = Vec::new();
    for step in steps {
        match step {
            Step::Counted(category) => Clause::count(&mut clauses, *category),
            Step::With { deed, peers } => Clause::join(&mut clauses, *deed, peers),
            Step::SpawnCall if spawned => {}
            Step::SpawnCall => Clause::count(&mut clauses, ActivityCategory::Tool),
        }
    }
    let text = clauses
        .iter()
        .map(Clause::text)
        .collect::<Vec<_>>()
        .join(", ");
    let mut characters = text.chars();
    characters.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(characters).collect()
    })
}

pub(crate) fn chain_icon(steps: &[Step]) -> editor_assets::AssetId {
    use editor_assets::AssetId;
    let mut categories = steps.iter().map(Step::category);
    let Some(first) = categories.next() else {
        return AssetId::TABLER_LIST_DETAILS;
    };
    if categories.any(|category| category != first && !(category.is_memory() && first.is_memory()))
    {
        return AssetId::TABLER_LIST_DETAILS;
    }
    match first {
        ActivityCategory::Command => AssetId::TABLER_TERMINAL_2,
        ActivityCategory::FileRead | ActivityCategory::ImageView => AssetId::TABLER_FILE_TEXT,
        ActivityCategory::FileEdit | ActivityCategory::FileMove => AssetId::TABLER_FILE_PENCIL,
        ActivityCategory::FileCreate => AssetId::TABLER_FILE_SPARK,
        ActivityCategory::FileDelete => AssetId::TABLER_FILE_X,
        ActivityCategory::FileSearch => AssetId::TABLER_FILE_SEARCH,
        ActivityCategory::FolderList => AssetId::TABLER_FOLDER,
        ActivityCategory::WebSearch => AssetId::TABLER_WORLD_SEARCH,
        ActivityCategory::WebPage => AssetId::TABLER_WORLD,
        ActivityCategory::MemoryCheck
        | ActivityCategory::MemoryForget
        | ActivityCategory::MemoryMake
        | ActivityCategory::MemoryRead { .. } => AssetId::TABLER_BRAIN,
        ActivityCategory::Subagent => AssetId::TABLER_BOT_ID,
        ActivityCategory::Message => AssetId::TABLER_MESSAGES,
        ActivityCategory::Workflow | ActivityCategory::Tool => AssetId::TABLER_TOOL,
        ActivityCategory::Goal(_) => AssetId::TABLER_TARGET_ARROW,
    }
}
