mod call;

pub use call::{App, MemoryCall, TOOL_SEARCH, Target, tool_search_query};

pub(crate) use call::drawn_other_input;

use crate::{Collection, FileChange, FileOp, Item, ItemKind, NoticeKind, SearchMode, ToolKind};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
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
    Goal(GoalEvent),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GoalEvent {
    Set,
    Updated,
    Paused,
    Blocked,
    Complete,
    Cleared,
    UsageLimited,
    BudgetLimited,
}

impl GoalEvent {
    fn of(state: &str) -> Self {
        match state {
            "active" => Self::Set,
            "complete" | "completed" => Self::Complete,
            "paused" => Self::Paused,
            "blocked" => Self::Blocked,
            "usageLimited" | "usage_limited" => Self::UsageLimited,
            "budgetLimited" | "budget_limited" => Self::BudgetLimited,
            "cleared" => Self::Cleared,
            _ => Self::Updated,
        }
    }
}

impl ActivityCategory {
    #[must_use]
    pub const fn units(self) -> usize {
        match self {
            Self::MemoryRead { memories } => memories as usize,
            Self::Goal(_)
            | Self::Command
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

    #[must_use]
    pub fn counts_with(self, other: Self) -> bool {
        self == other
            || matches!(
                (self, other),
                (Self::MemoryRead { .. }, Self::MemoryRead { .. })
            )
    }

    #[must_use]
    pub const fn is_memory(self) -> bool {
        matches!(
            self,
            Self::MemoryCheck | Self::MemoryForget | Self::MemoryMake | Self::MemoryRead { .. }
        )
    }
}

#[must_use]
pub fn category(item: &Item) -> Option<ActivityCategory> {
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
        ItemKind::Notice {
            kind: NoticeKind::Goal { state },
            ..
        } => Some(C::Goal(GoalEvent::of(state))),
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

#[must_use]
pub fn chain_member(item: &Item) -> Option<ActivityCategory> {
    match item.kind {
        ItemKind::Agent { .. } => None,
        ItemKind::UserMessage { .. }
        | ItemKind::AssistantMessage { .. }
        | ItemKind::Tool { .. }
        | ItemKind::Question { .. }
        | ItemKind::Plan { .. }
        | ItemKind::Image { .. }
        | ItemKind::Compaction { .. }
        | ItemKind::Notice { .. }
        | ItemKind::Error { .. } => category(item),
    }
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

#[must_use]
pub fn edit_op(changes: &Collection<FileChange>) -> Option<&FileOp> {
    let changes = changes.inline()?;
    let first = &changes.first()?.op;
    changes
        .iter()
        .all(|change| std::mem::discriminant(&change.op) == std::mem::discriminant(first))
        .then_some(first)
}

#[must_use]
pub fn is_image_path(path: &str) -> bool {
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

#[must_use]
pub fn first_line(text: &str) -> &str {
    line_words(drawn_line(text))
}

pub(crate) fn drawn_line(text: &str) -> &str {
    text.lines()
        .find(|line| !line_words(line).is_empty())
        .unwrap_or_default()
}

fn line_words(line: &str) -> &str {
    line.trim().trim_start_matches('#').trim()
}
