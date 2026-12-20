use artisan_api::{
    AgentAction, FileOp, Item, ItemId, ItemKind, MessageDirection, SearchMode, Status, TextContent,
    ToolKind,
};
use std::collections::HashMap;

mod call;

use call::{MemoryCall, Target};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ActivityCategory {
    Command,
    FileCreate,
    FileDelete,
    FileEdit,
    FileMove,
    FileRead,
    ImageView,
    FileSearch,
    FolderList,
    MemoryCheck,
    MemoryForget,
    MemoryMake,
    MemoryRead { memories: u16 },
    Workflow,
    Message,
    Subagent,
    Tool,
    WebSearch,
    WebPage,
}

impl ActivityCategory {
    const fn units(self) -> usize {
        match self {
            Self::MemoryRead { memories } => memories as usize,
            Self::Command
            | Self::FileCreate
            | Self::FileDelete
            | Self::FileEdit
            | Self::FileMove
            | Self::FileRead
            | Self::ImageView
            | Self::FileSearch
            | Self::FolderList
            | Self::MemoryCheck
            | Self::MemoryForget
            | Self::MemoryMake
            | Self::Workflow
            | Self::Message
            | Self::Subagent
            | Self::Tool
            | Self::WebSearch
            | Self::WebPage => 1,
        }
    }

    const fn is_memory(self) -> bool {
        matches!(
            self,
            Self::MemoryCheck | Self::MemoryForget | Self::MemoryMake | Self::MemoryRead { .. }
        )
    }

    fn count_label(self, count: usize) -> String {
        let counted = |one: &str, many: &str| {
            if count == 1 {
                one.to_owned()
            } else {
                many.replace("{n}", &editor_ui::locale::integer(count))
            }
        };
        match self {
            Self::Command => counted("ran a command", "ran {n} commands"),
            Self::FileCreate => counted("created a file", "created {n} files"),
            Self::FileDelete => counted("deleted a file", "deleted {n} files"),
            Self::FileEdit => counted("edited a file", "edited {n} files"),
            Self::FileMove => counted("moved a file", "moved {n} files"),
            Self::FileRead => counted("read a file", "read {n} files"),
            Self::ImageView => counted("viewed an image", "viewed {n} images"),
            Self::FileSearch => counted("searched files", "ran {n} searches"),
            Self::FolderList => counted("listed a folder", "listed {n} folders"),
            Self::MemoryCheck => counted("checked memory", "checked memory {n} times"),
            Self::MemoryForget => counted("forgot a memory", "forgot {n} memories"),
            Self::MemoryMake => counted("made a memory", "made {n} memories"),
            Self::MemoryRead { .. } => counted("read a memory", "read {n} memories"),
            Self::Workflow => counted("ran a workflow", "ran {n} workflows"),
            Self::Message => counted("exchanged a message", "exchanged {n} messages"),
            Self::Subagent => counted("delegated a task", "delegated {n} tasks"),
            Self::Tool => counted("made a tool call", "made {n} tool calls"),
            Self::WebSearch => counted("searched the web", "ran {n} web searches"),
            Self::WebPage => counted("read a web page", "read {n} web pages"),
        }
    }
}

pub(crate) fn category(item: &Item) -> Option<ActivityCategory> {
    use ActivityCategory as C;
    match &item.kind {
        ItemKind::Agent { .. } => Some(C::Subagent),
        ItemKind::UserMessage {
            from_agent: Some(_),
            ..
        } => Some(C::Message),
        ItemKind::Tool { tool, title, .. } => Some(match tool {
            ToolKind::Shell { .. } => C::Command,
            ToolKind::Read { path, .. } if is_image_path(path) => C::ImageView,
            ToolKind::ViewImage { .. } => C::ImageView,
            ToolKind::Read { .. } => C::FileRead,
            ToolKind::Edit { changes } => match edit_op(changes) {
                Some(FileOp::Add) => C::FileCreate,
                Some(FileOp::Delete) => C::FileDelete,
                Some(FileOp::Move { .. }) => C::FileMove,
                Some(FileOp::Modify) | None => C::FileEdit,
            },
            ToolKind::Search {
                mode: SearchMode::List,
                ..
            } => C::FolderList,
            ToolKind::Search { .. } => C::FileSearch,
            ToolKind::WebSearch { .. } => C::WebSearch,
            ToolKind::WebFetch { .. } => C::WebPage,
            ToolKind::Workflow { .. } => C::Workflow,
            ToolKind::AgentMessage { .. } => C::Message,
            ToolKind::Mcp {
                server,
                tool,
                input,
            } => target_category(&Target::mcp(server, tool, input.as_ref())),
            ToolKind::Other { name, input } => {
                Target::other(name, title.as_deref(), input.as_ref())
                    .map_or(C::Tool, |target| target_category(&target))
            }
            ToolKind::Agents { .. } => C::Tool,
        }),
        ItemKind::UserMessage { .. }
        | ItemKind::AssistantMessage { .. }
        | ItemKind::Question { .. }
        | ItemKind::Plan { .. }
        | ItemKind::Image { .. }
        | ItemKind::Compaction { .. }
        | ItemKind::Notice { .. }
        | ItemKind::Error { .. } => None,
    }
}

fn edit_op(changes: &artisan_api::Collection<artisan_api::FileChange>) -> Option<&FileOp> {
    let changes = changes.inline()?;
    let first = &changes.first()?.op;
    changes
        .iter()
        .all(|change| std::mem::discriminant(&change.op) == std::mem::discriminant(first))
        .then_some(first)
}

pub(crate) fn image_path(item: &Item) -> Option<&str> {
    if let ItemKind::Tool {
        tool: ToolKind::Read { path, .. } | ToolKind::ViewImage { path },
        ..
    } = &item.kind
        && category(item) == Some(ActivityCategory::ImageView)
        && !path.trim().is_empty()
    {
        Some(path)
    } else {
        None
    }
}

fn is_image_path(path: &str) -> bool {
    std::path::Path::new(path)
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            matches!(
                extension.to_ascii_lowercase().as_str(),
                "png"
                    | "jpg"
                    | "jpeg"
                    | "gif"
                    | "apng"
                    | "avis"
                    | "webp"
                    | "bmp"
                    | "svg"
                    | "ico"
                    | "tif"
                    | "tiff"
                    | "avif"
                    | "heic"
                    | "heif"
            )
        })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub(crate) verb: String,
    pub(crate) object: String,
    pub(crate) code: bool,
}

#[expect(
    clippy::too_many_lines,
    reason = "one arm per kind of call, each its own words"
)]
pub(crate) fn line(item: &Item, agents: &HashMap<ItemId, String>) -> Line {
    let live = matches!(item.status, Status::Running | Status::AwaitingUser);
    let tense = |done: &str, running: &str| if live { running } else { done }.to_owned();
    let agent = |id: Option<&ItemId>| id.and_then(|id| agents.get(id)).cloned();
    let code = matches!(
        &item.kind,
        ItemKind::Tool {
            tool: ToolKind::Shell { .. },
            ..
        }
    );
    let (verb, object) = match &item.kind {
        ItemKind::UserMessage {
            from_agent: Some(from),
            ..
        } => (
            "Received".to_owned(),
            format!(
                "report from {}",
                agent(Some(from)).unwrap_or_else(|| "an agent".to_owned())
            ),
        ),
        ItemKind::Agent { description, .. } => (
            tense("Delegated", "Delegating"),
            description
                .inline()
                .map_or_else(|| "a task".to_owned(), first_line),
        ),
        ItemKind::Tool { tool, title, .. } => match tool {
            ToolKind::Shell {
                command,
                background,
                ..
            } => (
                if *background {
                    tense("Started", "Starting")
                } else {
                    tense("Ran", "Running")
                },
                command
                    .inline()
                    .map_or_else(|| "a command".to_owned(), first_line),
            ),
            ToolKind::Read { path, .. } if is_image_path(path) => {
                (tense("Viewed", "Viewing"), display_path(path))
            }
            ToolKind::Read { path, range } => (
                tense("Read", "Reading"),
                match range {
                    Some((from, to)) => format!("{}:{from}-{to}", display_path(path)),
                    None => display_path(path),
                },
            ),
            ToolKind::ViewImage { path } => (tense("Viewed", "Viewing"), display_path(path)),
            ToolKind::Edit { changes } => {
                let verb = match edit_op(changes) {
                    Some(FileOp::Add) => tense("Created", "Creating"),
                    Some(FileOp::Delete) => tense("Deleted", "Deleting"),
                    Some(FileOp::Move { .. }) => tense("Moved", "Moving"),
                    Some(FileOp::Modify) | None => tense("Edited", "Editing"),
                };
                let object = match changes {
                    artisan_api::Collection::Stored(source) => {
                        editor_ui::locale::count(source.count, "file", "files")
                    }
                    artisan_api::Collection::Inline(changes) => match changes.as_slice() {
                        [] => "a file".to_owned(),
                        [one] => match &one.op {
                            FileOp::Move { from } => {
                                format!("{} to {}", display_path(from), display_path(&one.path))
                            }
                            FileOp::Add | FileOp::Modify | FileOp::Delete => {
                                display_path(&one.path)
                            }
                        },
                        [first, rest @ ..] => {
                            format!("{} and {} more", display_path(&first.path), rest.len())
                        }
                    },
                };
                (verb, object)
            }
            ToolKind::Search {
                pattern,
                path,
                mode,
            } => match mode {
                SearchMode::Grep | SearchMode::Glob => {
                    let target = match (pattern.is_empty(), path) {
                        (false, Some(path)) => format!("for {pattern} in {}", display_path(path)),
                        (true, Some(path)) => display_path(path),
                        (false, None) => format!("for {pattern}"),
                        (true, None) => "files".to_owned(),
                    };
                    (tense("Searched", "Searching"), target)
                }
                SearchMode::List => (
                    tense("Listed", "Listing"),
                    display_path(path.as_deref().unwrap_or(pattern)),
                ),
            },
            ToolKind::WebSearch { query } => (
                tense("Searched", "Searching"),
                format!("the web for {query}"),
            ),
            ToolKind::WebFetch { url } => (
                tense("Read", "Reading"),
                url.trim_start_matches("https://")
                    .trim_start_matches("http://")
                    .to_owned(),
            ),
            ToolKind::Other { name, input } if name == "ToolSearch" => {
                match input
                    .as_ref()
                    .and_then(TextContent::inline)
                    .map(serde_json::from_str::<ToolQuery>)
                {
                    Some(Ok(ToolQuery { query })) if !query.trim().is_empty() => {
                        match query.strip_prefix("select:") {
                            Some(names) if !names.trim().is_empty() => {
                                (tense("Loaded", "Loading"), tool_names(names))
                            }
                            Some(_) => (tense("Loaded", "Loading"), "tools".to_owned()),
                            None => (tense("Searched", "Searching"), format!("tools for {query}")),
                        }
                    }
                    Some(Ok(_) | Err(_)) | None => {
                        (tense("Searched", "Searching"), "tools".to_owned())
                    }
                }
            }
            ToolKind::AgentMessage {
                recipient,
                target,
                summary,
                text,
                direction,
            } => {
                let peer = agent(target.as_ref());
                let session = || {
                    if recipient.starts_with("uds:") {
                        "another session".to_owned()
                    } else {
                        format!("session {recipient}")
                    }
                };
                let main = recipient == "main";
                match (direction, peer) {
                    (MessageDirection::Report, _) => (
                        tense("Reported", "Reporting"),
                        summary.clone().unwrap_or_else(|| {
                            text.inline()
                                .map_or_else(|| "a result".to_owned(), first_line)
                        }),
                    ),
                    (MessageDirection::Sent, Some(task)) => (tense("Messaged", "Messaging"), task),
                    (MessageDirection::Sent, None) if main => {
                        (tense("Messaged", "Messaging"), "the main agent".to_owned())
                    }
                    (MessageDirection::Sent, None) => (tense("Messaged", "Messaging"), session()),
                    (MessageDirection::Received, Some(task)) => {
                        ("Received".to_owned(), format!("reply from {task}"))
                    }
                    (MessageDirection::Received, None) if main => (
                        "Received".to_owned(),
                        "message from the main agent".to_owned(),
                    ),
                    (MessageDirection::Received, None) => {
                        ("Received".to_owned(), format!("message from {}", session()))
                    }
                }
            }
            ToolKind::Agents {
                action,
                addresses,
                targets,
            } => {
                let tasks: Vec<String> = targets.iter().filter_map(|id| agent(Some(id))).collect();
                match action {
                    AgentAction::List => {
                        (tense("Listed", "Listing"), "agents and sessions".to_owned())
                    }
                    AgentAction::Wait => (
                        tense("Waited", "Waiting"),
                        format!(
                            "for {}",
                            if tasks.is_empty() {
                                counted_agents(addresses.len())
                            } else {
                                tasks.join(", ")
                            }
                        ),
                    ),
                    AgentAction::Stop => (
                        tense("Stopped", "Stopping"),
                        if tasks.is_empty() {
                            "a background job".to_owned()
                        } else {
                            tasks.join(", ")
                        },
                    ),
                }
            }
            ToolKind::Workflow { name, .. } => (
                tense("Ran", "Running"),
                title
                    .as_ref()
                    .or(name.as_ref())
                    .map_or_else(|| "a workflow".to_owned(), |name| first_line(name)),
            ),
            ToolKind::Mcp {
                server,
                tool,
                input,
            } => target_words(&Target::mcp(server, tool, input.as_ref()), tense),
            ToolKind::Other { name, input } => {
                Target::other(name, title.as_deref(), input.as_ref()).map_or_else(
                    || {
                        (
                            tense("Called", "Calling"),
                            other_label(name, title.as_deref()),
                        )
                    },
                    |target| target_words(&target, tense),
                )
            }
        },
        ItemKind::UserMessage { .. }
        | ItemKind::AssistantMessage { .. }
        | ItemKind::Question { .. }
        | ItemKind::Plan { .. }
        | ItemKind::Image { .. }
        | ItemKind::Compaction { .. }
        | ItemKind::Notice { .. }
        | ItemKind::Error { .. } => (String::new(), String::new()),
    };
    Line { verb, object, code }
}

fn in_foreground(item: &Item) -> bool {
    item.status == Status::Running
        && match &item.kind {
            ItemKind::Tool {
                tool: ToolKind::Shell { background, .. },
                ..
            }
            | ItemKind::Agent { background, .. } => !background,
            ItemKind::Tool { .. } => true,
            ItemKind::UserMessage { .. }
            | ItemKind::AssistantMessage { .. }
            | ItemKind::Question { .. }
            | ItemKind::Plan { .. }
            | ItemKind::Image { .. }
            | ItemKind::Compaction { .. }
            | ItemKind::Notice { .. }
            | ItemKind::Error { .. } => false,
        }
}

fn doing_one(item: &Item, agents: &HashMap<ItemId, String>) -> String {
    match &item.kind {
        ItemKind::Agent { .. } => format!(
            "Waiting on {}",
            item.agent_label().unwrap_or_else(|| "an agent".to_owned())
        ),
        ItemKind::Tool {
            tool: ToolKind::Shell { .. },
            title,
            ..
        } => title
            .as_deref()
            .map(first_line)
            .filter(|title| !title.is_empty())
            .unwrap_or_else(|| "Running a command".to_owned()),
        ItemKind::UserMessage { .. }
        | ItemKind::AssistantMessage { .. }
        | ItemKind::Tool { .. }
        | ItemKind::Question { .. }
        | ItemKind::Plan { .. }
        | ItemKind::Image { .. }
        | ItemKind::Compaction { .. }
        | ItemKind::Notice { .. }
        | ItemKind::Error { .. } => {
            let line = line(item, agents);
            format!("{} {}", line.verb, line.object).trim().to_owned()
        }
    }
}

pub(crate) fn doing(items: &[&Item], agents: &HashMap<ItemId, String>) -> Option<String> {
    let running: Vec<&Item> = items
        .iter()
        .copied()
        .filter(|item| in_foreground(item))
        .collect();
    let all = |wanted: ActivityCategory| running.iter().all(|item| category(item) == Some(wanted));
    match running.as_slice() {
        [] => None,
        [one] => Some(doing_one(one, agents)),
        many if all(ActivityCategory::Command) => Some(format!(
            "Running {}",
            editor_ui::locale::count(many.len(), "command", "commands")
        )),
        many if all(ActivityCategory::Subagent) => Some(format!(
            "Waiting on {}",
            editor_ui::locale::count(many.len(), "agent", "agents")
        )),
        many if all(ActivityCategory::Tool) => Some(format!(
            "Making {}",
            editor_ui::locale::count(many.len(), "tool call", "tool calls")
        )),
        many => Some(format!(
            "Running {}",
            editor_ui::locale::count(many.len(), "action", "actions")
        )),
    }
}

fn display_path(path: &str) -> String {
    if path.chars().count() <= 56 {
        return path.to_owned();
    }
    let path = path.trim_end_matches(['/', '\\']);
    let mut separators = path.rmatch_indices(['/', '\\']);
    let Some((last, _)) = separators.next() else {
        return path.to_owned();
    };
    let start = separators.next().map_or(last, |(parent, _)| {
        if path.split_at(parent).1.chars().count() <= 55 {
            parent
        } else {
            last
        }
    });
    format!("…{}", path.split_at(start).1)
}

fn target_category(target: &Target<'_>) -> ActivityCategory {
    match target.memory() {
        Some(MemoryCall::Check) => ActivityCategory::MemoryCheck,
        Some(MemoryCall::Read(names)) => ActivityCategory::MemoryRead {
            memories: u16::try_from(names.len()).unwrap_or(u16::MAX),
        },
        Some(MemoryCall::Make) => ActivityCategory::MemoryMake,
        Some(MemoryCall::Forget) => ActivityCategory::MemoryForget,
        None => ActivityCategory::Tool,
    }
}

fn target_words(target: &Target<'_>, tense: impl Fn(&str, &str) -> String) -> (String, String) {
    match target.memory() {
        Some(MemoryCall::Check) => (tense("Checked", "Checking"), "memory".to_owned()),
        Some(MemoryCall::Read(names)) => (
            tense("Read", "Reading"),
            match names.as_slice() {
                [name] => format!("memory {name}"),
                names => format!("memories {}", names.join(", ")),
            },
        ),
        Some(MemoryCall::Make) => (tense("Made", "Making"), target.memory_label()),
        Some(MemoryCall::Forget) => (tense("Forgot", "Forgetting"), target.memory_label()),
        None => (tense("Called", "Calling"), target.label()),
    }
}

fn other_label(name: &str, title: Option<&str>) -> String {
    let name = name.trim();
    let title = title.map(str::trim).filter(|title| !title.is_empty());
    match (name, title) {
        ("" | "tool", Some(title)) => first_line(title),
        ("" | "tool", None) => "a tool".to_owned(),
        (_, Some(title)) if !title.eq_ignore_ascii_case(name) => {
            format!("{name} › {}", first_line(title))
        }
        _ => name.to_owned(),
    }
}

fn counted_agents(count: usize) -> String {
    match count {
        0 => "agents".to_owned(),
        1 => "an agent".to_owned(),
        count => editor_ui::locale::count(count, "agent", "agents"),
    }
}

fn first_line(text: &str) -> String {
    text.lines()
        .map(|line| line.trim().trim_start_matches('#').trim())
        .find(|line| !line.is_empty())
        .unwrap_or_default()
        .to_owned()
}

fn tool_names(names: &str) -> String {
    names
        .split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(call::tool_name)
        .collect::<Vec<_>>()
        .join(", ")
}

#[derive(serde::Deserialize)]
struct ToolQuery {
    query: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentMessage {
    pub(crate) to: Option<ItemId>,
    pub(crate) direction: MessageDirection,
    pub(crate) summary: Option<String>,
    pub(crate) text: TextContent,
}

pub(crate) fn agent_message(item: &Item) -> Option<AgentMessage> {
    if let ItemKind::UserMessage {
        text,
        from_agent: Some(from),
        ..
    } = &item.kind
    {
        return Some(AgentMessage {
            to: Some(from.clone()),
            direction: MessageDirection::Report,
            summary: None,
            text: text.clone(),
        });
    }
    let ItemKind::Tool {
        tool:
            ToolKind::AgentMessage {
                target,
                summary,
                text,
                direction,
                ..
            },
        ..
    } = &item.kind
    else {
        return None;
    };
    Some(AgentMessage {
        to: target.clone(),
        direction: *direction,
        summary: summary.clone(),
        text: text.clone(),
    })
}

pub(crate) fn chain_clause(categories: impl Iterator<Item = ActivityCategory>) -> String {
    let mut composition: Vec<(ActivityCategory, usize)> = Vec::new();
    for category in categories {
        let kind = std::mem::discriminant(&category);
        match composition
            .iter_mut()
            .find(|(known, _)| std::mem::discriminant(known) == kind)
        {
            Some((_, count)) => *count += category.units(),
            None => composition.push((category, category.units())),
        }
    }
    let mut text = String::new();
    for (index, (category, count)) in composition.iter().enumerate() {
        let clause = category.count_label(*count);
        if index == 0 {
            let mut characters = clause.chars();
            if let Some(first) = characters.next() {
                text.extend(first.to_uppercase());
                text.push_str(characters.as_str());
            }
        } else {
            text.push_str(", ");
            text.push_str(&clause);
        }
    }
    text
}

pub(crate) fn chain_icon(
    categories: impl Iterator<Item = ActivityCategory>,
) -> editor_assets::AssetId {
    use editor_assets::AssetId;
    let mut categories = categories;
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
    }
}

#[cfg(test)]
#[path = "../../tests/conversation/activity.rs"]
mod tests;
