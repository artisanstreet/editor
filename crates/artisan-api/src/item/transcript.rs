use super::{Approval, ApprovalRequest, FileChange, Item, ItemKind, Output, Status, ToolKind};
use crate::activity::{Target, drawn_line, drawn_other_input};
use crate::{Collection, ItemId, TextContent, ToolBody};
use std::borrow::Cow;

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("item {item} carries only what its transcript row draws")]
pub struct ElidedItem {
    pub item: ItemId,
}

impl ToolBody {
    pub fn require_full(&self, item: &ItemId) -> Result<&TextContent, ElidedItem> {
        self.full().ok_or_else(|| ElidedItem { item: item.clone() })
    }
}

impl Item {
    #[must_use]
    pub fn for_transcript(&self) -> Self {
        self.transcript_view().into_owned()
    }

    fn shows_approval(&self) -> bool {
        matches!(&self.kind, ItemKind::Tool { approval: Some(approval), .. } if approval.may_be_asked(self.status))
    }

    #[must_use]
    pub fn can_reuse_transcript_kind(&self, previous: &Self) -> bool {
        self.kind == previous.kind && self.shows_approval() == previous.shows_approval()
    }

    pub fn transcript_view(&self) -> Cow<'_, Self> {
        let ItemKind::Tool {
            tool,
            title,
            output,
            exit_code,
            approval,
        } = &self.kind
        else {
            return Cow::Borrowed(self);
        };
        if self.shows_approval() {
            return Cow::Borrowed(self);
        }
        Cow::Owned(Self {
            id: self.id.clone(),
            thread_id: self.thread_id.clone(),
            position: self.position,
            seq: self.seq,
            run_id: self.run_id.clone(),
            parent_id: self.parent_id.clone(),
            status: self.status,
            created_at: self.created_at,
            updated_at: self.updated_at,
            kind: ItemKind::Tool {
                tool: tool.for_transcript(title.as_deref()),
                title: title.clone(),
                output: output.as_ref().map(|output| Output {
                    text: output.text.elide_to(""),
                    omitted_bytes: output.omitted_bytes,
                }),
                exit_code: *exit_code,
                approval: approval.as_ref().map(Approval::settled),
            },
        })
    }

    pub fn require_full(&self) -> Result<(), ElidedItem> {
        let (ItemKind::Tool { approval, .. } | ItemKind::Plan { approval, .. }) = &self.kind else {
            return Ok(());
        };
        if let Some(approval) = approval {
            approval.require_full(&self.id)?;
        }
        let ItemKind::Tool { tool, output, .. } = &self.kind else {
            return Ok(());
        };
        if let Some(output) = output {
            output.text.require_full(&self.id)?;
        }
        match tool {
            ToolKind::Shell { command, .. } => {
                command.require_full(&self.id)?;
            }
            ToolKind::Mcp { input, .. }
            | ToolKind::Workflow { input, .. }
            | ToolKind::Other { input, .. } => {
                if let Some(input) = input {
                    input.require_full(&self.id)?;
                }
            }
            ToolKind::Edit {
                changes: Collection::Inline(changes),
            } => {
                for diff in changes.iter().filter_map(|change| change.diff.as_ref()) {
                    diff.require_full(&self.id)?;
                }
            }
            ToolKind::Edit {
                changes: Collection::Stored(_),
            }
            | ToolKind::AgentMessage { .. }
            | ToolKind::Agents { .. }
            | ToolKind::Read { .. }
            | ToolKind::Search { .. }
            | ToolKind::WebFetch { .. }
            | ToolKind::WebSearch { .. }
            | ToolKind::ViewImage { .. } => {}
        }
        Ok(())
    }
}

impl Approval {
    fn may_be_asked(&self, status: Status) -> bool {
        status == Status::AwaitingUser || (self.decision.is_none() && !status.is_terminal())
    }

    fn settled(&self) -> Self {
        Self {
            request: match &self.request {
                ApprovalRequest::Command { command, cwd } => ApprovalRequest::Command {
                    command: command.elide_to(""),
                    cwd: cwd.clone(),
                },
                ApprovalRequest::FileChange => ApprovalRequest::FileChange,
                ApprovalRequest::Action { description } => ApprovalRequest::Action {
                    description: description.elide_to(""),
                },
            },
            reason: self.reason.as_ref().map(|reason| reason.elide_to("")),
            options: self.options.clone(),
            decision: self.decision,
        }
    }

    fn require_full(&self, item: &ItemId) -> Result<(), ElidedItem> {
        if let Some(reason) = &self.reason {
            reason.require_full(item)?;
        }
        match &self.request {
            ApprovalRequest::Command { command: body, .. }
            | ApprovalRequest::Action { description: body } => {
                body.require_full(item)?;
            }
            ApprovalRequest::FileChange => {}
        }
        Ok(())
    }
}

impl ToolKind {
    fn for_transcript(&self, title: Option<&str>) -> Self {
        match self {
            Self::Shell {
                command,
                cwd,
                background,
                watch,
            } => Self::Shell {
                command: match command {
                    ToolBody::Full(TextContent::Inline(text)) => command.elide_to(drawn_line(text)),
                    ToolBody::Full(TextContent::Stored(_)) | ToolBody::Elided { .. } => {
                        command.clone()
                    }
                },
                cwd: cwd.clone(),
                background: *background,
                watch: *watch,
            },
            Self::Edit {
                changes: Collection::Inline(changes),
            } => Self::Edit {
                changes: Collection::Inline(
                    changes
                        .iter()
                        .map(|change| FileChange {
                            path: change.path.clone(),
                            op: change.op.clone(),
                            diff: change.diff.as_ref().map(|diff| diff.elide_to("")),
                        })
                        .collect(),
                ),
            },
            Self::Mcp {
                server,
                tool,
                input,
            } => Self::Mcp {
                server: server.clone(),
                tool: tool.clone(),
                input: input.as_ref().map(|input| {
                    input.elide_to(&Target::mcp(server, tool, Some(input)).drawn_input())
                }),
            },
            Self::Workflow {
                name,
                input,
                progress,
            } => Self::Workflow {
                name: name.clone(),
                input: input.as_ref().map(|input| input.elide_to("")),
                progress: progress.clone(),
            },
            Self::Other { name, input } => Self::Other {
                name: name.clone(),
                input: input
                    .as_ref()
                    .map(|input| input.elide_to(&drawn_other_input(name, title, input))),
            },
            Self::Edit {
                changes: Collection::Stored(_),
            }
            | Self::AgentMessage { .. }
            | Self::Agents { .. }
            | Self::Read { .. }
            | Self::Search { .. }
            | Self::WebFetch { .. }
            | Self::WebSearch { .. }
            | Self::ViewImage { .. } => self.clone(),
        }
    }
}
