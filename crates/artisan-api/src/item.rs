use crate::{
    BlobHash, Collection, EngineId, ItemId, RunId, Seq, TextContent, ThreadId, Timestamp, ToolBody,
};
use serde::{Deserialize, Serialize};

mod transcript;

pub use transcript::ElidedItem;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sender {
    pub thread: ThreadId,
    pub engine: EngineId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<SenderMachine>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SenderMachine {
    pub id: String,
    pub label: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelSwitch {
    pub from: NamedModel,
    pub to: NamedModel,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NamedModel {
    pub engine: EngineId,
    pub name: String,
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde's skip_serializing_if hands the field by reference"
)]
const fn is_zero(value: &u64) -> bool {
    *value == 0
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    pub id: ItemId,
    pub thread_id: ThreadId,
    pub position: Seq,
    pub seq: Seq,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<RunId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<ItemId>,
    pub status: Status,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
    pub kind: ItemKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Running,
    AwaitingUser,
    Done,
    Failed,
    Declined,
    Cancelled,
}

impl Status {
    #[must_use]
    pub const fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Done | Self::Failed | Self::Declined | Self::Cancelled
        )
    }

    #[must_use]
    pub const fn advance(self, next: Self) -> Self {
        if self.is_terminal() { self } else { next }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImageSource {
    #[default]
    Reply,
    Screen,
}

impl ImageSource {
    #[must_use]
    #[expect(
        clippy::trivially_copy_pass_by_ref,
        reason = "serde skips a field through a function that takes a reference"
    )]
    pub const fn is_reply(&self) -> bool {
        matches!(self, Self::Reply)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ItemKind {
    UserMessage {
        text: TextContent,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        images: Vec<BlobHash>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        steer: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from_agent: Option<ItemId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sender: Option<Sender>,
    },
    AssistantMessage {
        text: TextContent,
        phase: Phase,
    },
    Tool {
        tool: ToolKind,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output: Option<Output>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        exit_code: Option<i32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        approval: Option<Approval>,
    },
    Agent {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        description: TextContent,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        prompt: Option<TextContent>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        context_used: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        background: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        result: Option<TextContent>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        engine: Option<EngineId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thread: Option<ThreadId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        machine: Option<SenderMachine>,
    },
    Question {
        blocking: bool,
        questions: Collection<Question>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        answers: Option<Collection<Option<QuestionAnswer>>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        answer_text: Option<TextContent>,
    },
    Plan {
        steps: Collection<PlanStep>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        proposal: Option<TextContent>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        approval: Option<Approval>,
    },
    Image {
        blob: BlobHash,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        caption: Option<TextContent>,
        #[serde(default, skip_serializing_if = "ImageSource::is_reply")]
        source: ImageSource,
    },
    Compaction {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        summary: Option<TextContent>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tokens_before: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tokens_after: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        switch: Option<ModelSwitch>,
    },
    Notice {
        kind: NoticeKind,
        text: TextContent,
    },
    Error {
        kind: ErrorKind,
        message: TextContent,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        retryable: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Commentary,
    Final,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ToolKind {
    AgentMessage {
        recipient: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target: Option<ItemId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        summary: Option<String>,
        text: TextContent,
        #[serde(default, skip_serializing_if = "MessageDirection::is_sent")]
        direction: MessageDirection,
    },
    Agents {
        action: AgentAction,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        addresses: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        targets: Vec<ItemId>,
    },
    Shell {
        command: ToolBody,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cwd: Option<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        background: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        watch: bool,
    },
    Read {
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        range: Option<(u64, u64)>,
    },
    Edit {
        changes: Collection<FileChange>,
    },
    Search {
        pattern: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
        mode: SearchMode,
    },
    WebFetch {
        url: String,
    },
    WebSearch {
        query: String,
    },
    Mcp {
        server: String,
        tool: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        input: Option<ToolBody>,
    },
    ViewImage {
        path: String,
    },
    Workflow {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        input: Option<ToolBody>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        progress: Option<crate::WorkflowProgress>,
    },
    Other {
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        input: Option<ToolBody>,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageDirection {
    #[default]
    Sent,
    Received,
    Report,
}

impl MessageDirection {
    #[must_use]
    #[expect(
        clippy::trivially_copy_pass_by_ref,
        reason = "serde's skip_serializing_if hands the field by reference"
    )]
    fn is_sent(&self) -> bool {
        *self == Self::Sent
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentAction {
    List,
    Wait,
    Stop,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SearchMode {
    Grep,
    Glob,
    List,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileChange {
    pub path: String,
    pub op: FileOp,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff: Option<ToolBody>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum FileOp {
    Add,
    Modify,
    Delete,
    Move { from: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Output {
    pub text: ToolBody,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub omitted_bytes: u64,
}
impl Output {
    #[must_use]
    pub fn from_text(text: &str) -> Self {
        Self {
            text: text.into(),
            omitted_bytes: 0,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Approval {
    pub request: ApprovalRequest,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<ToolBody>,
    pub options: Vec<Decision>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision: Option<Decision>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ApprovalRequest {
    Command {
        command: ToolBody,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cwd: Option<String>,
    },
    FileChange,
    Action {
        description: ToolBody,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    AllowOnce,
    AllowAlways,
    DenyOnce,
    DenyAlways,
    Cancelled,
}

impl Decision {
    #[must_use]
    pub const fn allows(self) -> bool {
        matches!(self, Self::AllowOnce | Self::AllowAlways)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Question {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub header: Option<String>,
    pub text: TextContent,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub multi_select: bool,
    pub options: Collection<QuestionOption>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuestionOption {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<TextContent>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum QuestionAnswer {
    Choices { ids: Collection<String> },
    Text { text: String },
}
impl Question {
    pub fn validate_answer_structure(
        &self,
        answer: Option<&QuestionAnswer>,
    ) -> Result<(), &'static str> {
        match answer {
            Some(QuestionAnswer::Text { text }) if text.trim().is_empty() => {
                Err("answer text is empty")
            }
            Some(QuestionAnswer::Text { text }) if text.len() > crate::INLINE_TEXT_BYTES => {
                Err("answer text exceeds 16 KiB")
            }
            None | Some(QuestionAnswer::Text { .. }) => Ok(()),
            Some(QuestionAnswer::Choices { ids }) => {
                let ids = ids.inline().ok_or("submitted choices must be inline")?;
                if ids.is_empty() {
                    return Err("no choice was selected");
                }
                if ids.len() == 1 {
                    return Ok(());
                }
                if !self.multi_select {
                    return Err("question does not allow multiple choices");
                }
                let mut seen = std::collections::HashSet::new();
                for id in ids {
                    if !seen.insert(id) {
                        return Err("choice was selected twice");
                    }
                }
                Ok(())
            }
        }
    }
    pub fn validate_answer(&self, answer: Option<&QuestionAnswer>) -> Result<(), &'static str> {
        self.validate_answer_structure(answer)?;
        if let Some(QuestionAnswer::Choices { ids }) = answer {
            let choices = self
                .options
                .inline()
                .ok_or("question choices must be loaded before validation")?;
            let ids = ids.inline().ok_or("submitted choices must be inline")?;
            if let [id] = ids {
                return choices
                    .iter()
                    .any(|choice| choice.id == *id)
                    .then_some(())
                    .ok_or("unknown question choice");
            }
            let known = choices
                .iter()
                .map(|option| option.id.as_str())
                .collect::<std::collections::HashSet<_>>();
            for id in ids {
                if !known.contains(id.as_str()) {
                    return Err("unknown question choice");
                }
            }
        }
        Ok(())
    }
    pub fn answer_text(&self, answer: &QuestionAnswer) -> Result<String, &'static str> {
        match answer {
            QuestionAnswer::Text { text } => Ok(text.clone()),
            QuestionAnswer::Choices { ids } => {
                let ids = ids
                    .inline()
                    .ok_or("saved choice identities must be loaded before formatting")?;
                let choices = self
                    .options
                    .inline()
                    .ok_or("question choices must be loaded before formatting")?;
                let render = |index: usize, option: &QuestionOption, duplicate: bool| {
                    if duplicate {
                        format!(
                            "{} (option {} of {})",
                            option.label,
                            index + 1,
                            choices.len()
                        )
                    } else {
                        option.label.clone()
                    }
                };
                if let [id] = ids {
                    let (index, selected) = choices
                        .iter()
                        .enumerate()
                        .rfind(|(_, option)| option.id == *id)
                        .ok_or("unknown question choice")?;
                    let duplicate = choices
                        .iter()
                        .enumerate()
                        .any(|(other, option)| other != index && option.label == selected.label);
                    return Ok(render(index, selected, duplicate));
                }
                let mut labels = std::collections::HashMap::new();
                let options = choices
                    .iter()
                    .enumerate()
                    .map(|(index, option)| {
                        *labels.entry(option.label.as_str()).or_insert(0usize) += 1;
                        (option.id.as_str(), (index, option))
                    })
                    .collect::<std::collections::HashMap<_, _>>();
                ids.iter()
                    .map(|id| {
                        let (index, option) =
                            options.get(id.as_str()).ok_or("unknown question choice")?;
                        Ok(render(*index, option, labels[option.label.as_str()] > 1))
                    })
                    .collect::<Result<Vec<_>, &'static str>>()
                    .map(|labels| labels.join(", "))
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanStep {
    pub text: TextContent,
    pub status: StepStatus,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepStatus {
    Pending,
    InProgress,
    Done,
    Cancelled,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum NoticeKind {
    Goal {
        state: String,
    },
    Safety,
    Reroute {
        model: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    Info,
    DiskLow {
        free_bytes: u64,
    },
    ImageUnavailable,
    UnsupportedInput,
    ProviderWarning,
    YouShouldKnow {
        heads_up: bool,
    },
    McpServers {
        servers: Vec<McpServerIssue>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct McpServerIssue {
    pub name: String,
    pub origin: McpServerOrigin,
    pub problem: McpServerProblem,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpServerOrigin {
    Artisan,
    Engine,
    Connector,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpServerProblem {
    NeedsSignIn,
    NeedsToken,
    Failed,
    NoAnswer,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorKind {
    Api,
    Refusal,
    MaxTurns,
    UsageLimit { resets_at: Option<Timestamp> },
    DiskFull,
    Execution,
    SignedOut,
}

impl Item {
    #[must_use]
    pub const fn holds_the_turn(&self) -> bool {
        if self.parent_id.is_some() || !matches!(self.status, Status::Running) {
            return false;
        }
        match &self.kind {
            ItemKind::Tool {
                tool: ToolKind::Shell { background, .. },
                ..
            }
            | ItemKind::Agent { background, .. } => !*background,
            ItemKind::Tool {
                tool:
                    ToolKind::Read { .. }
                    | ToolKind::Edit { .. }
                    | ToolKind::Search { .. }
                    | ToolKind::WebFetch { .. }
                    | ToolKind::WebSearch { .. }
                    | ToolKind::Mcp { .. }
                    | ToolKind::ViewImage { .. }
                    | ToolKind::AgentMessage { .. }
                    | ToolKind::Agents { .. }
                    | ToolKind::Other { .. },
                ..
            } => true,
            ItemKind::Tool {
                tool: ToolKind::Workflow { .. },
                ..
            }
            | ItemKind::UserMessage { .. }
            | ItemKind::AssistantMessage { .. }
            | ItemKind::Question { .. }
            | ItemKind::Plan { .. }
            | ItemKind::Image { .. }
            | ItemKind::Compaction { .. }
            | ItemKind::Notice { .. }
            | ItemKind::Error { .. } => false,
        }
    }

    #[must_use]
    pub const fn next_status(&self, next: Status) -> Status {
        if matches!(
            self.kind,
            ItemKind::Plan { .. } | ItemKind::Agent { .. } | ItemKind::Question { .. }
        ) {
            next
        } else {
            self.status.advance(next)
        }
    }

    #[must_use]
    pub fn folds_into_work(&self) -> bool {
        match &self.kind {
            ItemKind::UserMessage {
                steer, from_agent, ..
            } => (*steer && self.run_id.is_some()) || from_agent.is_some(),
            ItemKind::AssistantMessage { phase, .. } => *phase != Phase::Final,
            ItemKind::Tool { .. } | ItemKind::Plan { .. } => self.status != Status::AwaitingUser,
            ItemKind::Notice { kind, .. } => !matches!(
                kind,
                NoticeKind::Goal { .. }
                    | NoticeKind::YouShouldKnow { .. }
                    | NoticeKind::Reroute { .. }
                    | NoticeKind::Safety
                    | NoticeKind::DiskLow { .. }
                    | NoticeKind::ImageUnavailable
                    | NoticeKind::UnsupportedInput
                    | NoticeKind::ProviderWarning
                    | NoticeKind::McpServers { .. }
            ),
            ItemKind::Agent { .. }
            | ItemKind::Image {
                source: ImageSource::Screen,
                ..
            } => true,
            ItemKind::Question { .. }
            | ItemKind::Compaction { .. }
            | ItemKind::Error { .. }
            | ItemKind::Image {
                source: ImageSource::Reply,
                ..
            } => false,
        }
    }

    #[must_use]
    pub fn preview(&self) -> Option<&str> {
        match &self.kind {
            ItemKind::UserMessage { text, .. } | ItemKind::AssistantMessage { text, .. } => {
                text.inline()
            }
            ItemKind::Tool { .. }
            | ItemKind::Agent { .. }
            | ItemKind::Question { .. }
            | ItemKind::Plan { .. }
            | ItemKind::Image { .. }
            | ItemKind::Compaction { .. }
            | ItemKind::Notice { .. }
            | ItemKind::Error { .. } => None,
        }
    }

    #[must_use]
    pub fn agent_label(&self) -> Option<String> {
        let ItemKind::Agent { label, .. } = &self.kind else {
            return None;
        };
        Some(
            label
                .clone()
                .unwrap_or_else(|| crate::fallback_agent_name(self.id.as_str()).to_owned()),
        )
    }
}

#[cfg(test)]
#[path = "../tests/item/question_identity.rs"]
mod question_identity_tests;

#[cfg(test)]
#[path = "../tests/item/notice.rs"]
mod notice_tests;
