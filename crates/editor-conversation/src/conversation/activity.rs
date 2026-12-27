use artisan_api::{
    AgentAction, FileOp, Item, ItemId, ItemKind, MessageDirection, SearchMode, Status, TextContent,
    ToolBody, ToolKind,
};
use std::borrow::Cow;
use std::collections::HashMap;

mod call;

pub use artisan_api::activity::ActivityCategory;
pub(crate) use artisan_api::activity::category;
use artisan_api::activity::{
    GoalEvent, TOOL_SEARCH, Target, edit_op, first_line, is_image_path, tool_search_query,
};

fn count_label(category: ActivityCategory, count: usize) -> String {
    let counted = |one: &str, many: &str| {
        if count == 1 {
            one.to_owned()
        } else {
            many.replace("{n}", &editor_ui::locale::integer(count))
        }
    };
    match category {
        ActivityCategory::Command => counted("ran a command", "ran {n} commands"),
        ActivityCategory::FileCreate => counted("created a file", "created {n} files"),
        ActivityCategory::FileDelete => counted("deleted a file", "deleted {n} files"),
        ActivityCategory::FileEdit => counted("edited a file", "edited {n} files"),
        ActivityCategory::FileMove => counted("moved a file", "moved {n} files"),
        ActivityCategory::FileRead => counted("read a file", "read {n} files"),
        ActivityCategory::ImageView => counted("viewed an image", "viewed {n} images"),
        ActivityCategory::FileSearch => counted("searched files", "ran {n} searches"),
        ActivityCategory::FolderList => counted("listed a folder", "listed {n} folders"),
        ActivityCategory::MemoryCheck => counted("checked memory", "checked memory {n} times"),
        ActivityCategory::MemoryForget => counted("forgot a memory", "forgot {n} memories"),
        ActivityCategory::MemoryMake => counted("made a memory", "made {n} memories"),
        ActivityCategory::MemoryRead { .. } => counted("read a memory", "read {n} memories"),
        ActivityCategory::Workflow => counted("ran a workflow", "ran {n} workflows"),
        ActivityCategory::Message => counted("exchanged a message", "exchanged {n} messages"),
        ActivityCategory::Subagent => counted("delegated a task", "delegated {n} tasks"),
        ActivityCategory::Tool => counted("made a tool call", "made {n} tool calls"),
        ActivityCategory::WebSearch => counted("searched the web", "ran {n} web searches"),
        ActivityCategory::WebPage => counted("read a web page", "read {n} web pages"),
        ActivityCategory::Goal(GoalEvent::Set) => counted("set a goal", "set {n} goals"),
        ActivityCategory::Goal(GoalEvent::Updated) => {
            counted("updated the goal", "updated the goal {n} times")
        }
        ActivityCategory::Goal(GoalEvent::Paused) => {
            counted("paused the goal", "paused the goal {n} times")
        }
        ActivityCategory::Goal(GoalEvent::Blocked) => counted(
            "was blocked on the goal",
            "was blocked on the goal {n} times",
        ),
        ActivityCategory::Goal(GoalEvent::Complete) => {
            counted("completed the goal", "completed {n} goals")
        }
        ActivityCategory::Goal(GoalEvent::Cleared) => {
            counted("cleared the goal", "cleared {n} goals")
        }
        ActivityCategory::Goal(GoalEvent::UsageLimited) => counted(
            "paused the goal at the usage limit",
            "paused the goal at the usage limit {n} times",
        ),
        ActivityCategory::Goal(GoalEvent::BudgetLimited) => counted(
            "paused the goal at the budget limit",
            "paused the goal at the budget limit {n} times",
        ),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub(crate) verb: String,
    pub(crate) object: String,
    pub(crate) code: bool,
}

pub(crate) fn line(tool: &ToolKind, title: Option<&str>, agents: &HashMap<ItemId, String>) -> Line {
    let (verb, object) = words(tool, title, agents);
    Line {
        verb: verb.into_owned(),
        object,
        code: matches!(tool, ToolKind::Shell { .. }),
    }
}

fn words(
    tool: &ToolKind,
    title: Option<&str>,
    agents: &HashMap<ItemId, String>,
) -> (Cow<'static, str>, String) {
    match tool {
        ToolKind::Shell {
            command,
            background,
            ..
        } => (
            if *background { "Starting" } else { "Running" }.into(),
            command.shown().map_or("a command", first_line).to_owned(),
        ),
        ToolKind::Read { path, .. } if is_image_path(path) => {
            ("Viewing".into(), display_path(path))
        }
        ToolKind::Read { path, range } => (
            "Reading".into(),
            match range {
                Some((from, to)) => format!("{}:{from}-{to}", display_path(path)),
                None => display_path(path),
            },
        ),
        ToolKind::ViewImage { path } => ("Viewing".into(), display_path(path)),
        ToolKind::Edit { changes } => edit_words(changes),
        ToolKind::Search {
            pattern,
            path,
            mode: SearchMode::Grep | SearchMode::Glob,
        } => (
            "Searching".into(),
            match (pattern.is_empty(), path) {
                (false, Some(path)) => format!("for {pattern} in {}", display_path(path)),
                (true, Some(path)) => display_path(path),
                (false, None) => format!("for {pattern}"),
                (true, None) => "files".to_owned(),
            },
        ),
        ToolKind::Search {
            pattern,
            path,
            mode: SearchMode::List,
        } => (
            "Listing".into(),
            display_path(path.as_deref().unwrap_or(pattern)),
        ),
        ToolKind::WebSearch { query } => ("Searching".into(), format!("the web for {query}")),
        ToolKind::WebFetch { url } => (
            "Reading".into(),
            url.trim_start_matches("https://")
                .trim_start_matches("http://")
                .to_owned(),
        ),
        ToolKind::Mcp {
            server,
            tool,
            input,
        } => call::words(&Target::mcp(server, tool, input.as_ref())),
        ToolKind::Other { name, input } if name == TOOL_SEARCH => tool_search_words(input.as_ref()),
        ToolKind::Other { name, input } => Target::other(name, title, input.as_ref()).map_or_else(
            || ("Calling".into(), other_label(name, title)),
            |target| call::words(&target),
        ),
        ToolKind::AgentMessage {
            recipient,
            target,
            summary,
            text,
            direction,
        } => {
            let peer = target
                .as_ref()
                .and_then(|id| agents.get(id))
                .cloned()
                .unwrap_or_else(|| peer_label(recipient));
            message_words(*direction, peer, summary.as_deref(), text)
        }
        ToolKind::Agents {
            action,
            addresses,
            targets,
        } => {
            let tasks: Vec<&str> = targets
                .iter()
                .filter_map(|id| agents.get(id).map(String::as_str))
                .collect();
            agents_words(*action, addresses.len(), &tasks)
        }
        ToolKind::Workflow { name, .. } => (
            "Running".into(),
            title
                .or(name.as_deref())
                .map_or("a workflow", first_line)
                .to_owned(),
        ),
    }
}

fn message_words(
    direction: MessageDirection,
    peer: String,
    summary: Option<&str>,
    text: &TextContent,
) -> (Cow<'static, str>, String) {
    match direction {
        MessageDirection::Report => (
            "Reporting".into(),
            summary.map_or_else(
                || text.inline().map_or("a result", first_line).to_owned(),
                str::to_owned,
            ),
        ),
        MessageDirection::Sent => ("Messaging".into(), peer),
        MessageDirection::Received => ("Receiving".into(), format!("message from {peer}")),
    }
}

fn agents_words(
    action: AgentAction,
    addresses: usize,
    tasks: &[&str],
) -> (Cow<'static, str>, String) {
    match (action, tasks.is_empty()) {
        (AgentAction::List, _) => ("Listing".into(), "agents and sessions".to_owned()),
        (AgentAction::Wait, true) => (
            "Waiting".into(),
            format!("for {}", counted_agents(addresses)),
        ),
        (AgentAction::Wait, false) => ("Waiting".into(), format!("for {}", tasks.join(", "))),
        (AgentAction::Stop, true) => ("Stopping".into(), "a background job".to_owned()),
        (AgentAction::Stop, false) => ("Stopping".into(), tasks.join(", ")),
    }
}

fn edit_words(
    changes: &artisan_api::Collection<artisan_api::FileChange>,
) -> (Cow<'static, str>, String) {
    let verb = match edit_op(changes) {
        Some(FileOp::Add) => "Creating",
        Some(FileOp::Delete) => "Deleting",
        Some(FileOp::Move { .. }) => "Moving",
        Some(FileOp::Modify) | None => "Editing",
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
                FileOp::Add | FileOp::Modify | FileOp::Delete => display_path(&one.path),
            },
            [first, rest @ ..] => {
                format!("{} and {} more", display_path(&first.path), rest.len())
            }
        },
    };
    (verb.into(), object)
}

fn tool_search_words(input: Option<&ToolBody>) -> (Cow<'static, str>, String) {
    match tool_search_query(input) {
        Some(query) if query.starts_with("select:") => ("Loading".into(), "tools".to_owned()),
        Some(query) if !query.trim().is_empty() => {
            ("Searching".into(), format!("tools for {query}"))
        }
        Some(_) | None => ("Searching".into(), "tools".to_owned()),
    }
}

fn peer_label(recipient: &str) -> String {
    if recipient == "main" {
        "the main agent".to_owned()
    } else if recipient.starts_with("uds:") {
        "another session".to_owned()
    } else {
        format!("session {recipient}")
    }
}

pub(super) fn in_foreground(item: &Item) -> bool {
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
        ItemKind::Tool {
            tool: ToolKind::Shell { .. },
            title,
            ..
        } => title
            .as_deref()
            .map(first_line)
            .filter(|title| !title.is_empty())
            .unwrap_or("Running a command")
            .to_owned(),
        ItemKind::Tool { tool, title, .. } => {
            let line = line(tool, title.as_deref(), agents);
            format!("{} {}", line.verb, line.object).trim().to_owned()
        }
        ItemKind::Agent { .. }
        | ItemKind::UserMessage { .. }
        | ItemKind::AssistantMessage { .. }
        | ItemKind::Question { .. }
        | ItemKind::Plan { .. }
        | ItemKind::Image { .. }
        | ItemKind::Compaction { .. }
        | ItemKind::Notice { .. }
        | ItemKind::Error { .. } => format!(
            "Waiting on {}",
            item.agent_label().unwrap_or_else(|| "an agent".to_owned())
        ),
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

fn other_label(name: &str, title: Option<&str>) -> String {
    match name.trim() {
        "" | "tool" => title
            .map(first_line)
            .filter(|title| !title.is_empty())
            .unwrap_or("a tool")
            .to_owned(),
        name => name.to_owned(),
    }
}

fn counted_agents(count: usize) -> String {
    match count {
        0 => "agents".to_owned(),
        1 => "an agent".to_owned(),
        count => editor_ui::locale::count(count, "agent", "agents"),
    }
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
        match composition.iter_mut().find(|(known, _)| {
            *known == category
                || matches!(
                    (known, category),
                    (
                        ActivityCategory::MemoryRead { .. },
                        ActivityCategory::MemoryRead { .. }
                    )
                )
        }) {
            Some((_, count)) => *count += category.units(),
            None => composition.push((category, category.units())),
        }
    }
    let mut text = String::new();
    for (index, (category, count)) in composition.iter().enumerate() {
        let clause = count_label(*category, *count);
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
        ActivityCategory::Goal(_) => AssetId::TABLER_TARGET_ARROW,
    }
}

#[cfg(test)]
#[path = "../../tests/conversation/activity.rs"]
mod tests;
