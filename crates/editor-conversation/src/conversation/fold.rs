use super::activity;
use super::phase::{self, Phase};
use super::thread::ThreadView;
use artisan_api::{
    Item, ItemId, ItemKind, LiveTarget, NoticeKind, Phase as TextPhase, Run, RunId, Seq, Status,
    Timestamp,
};
use editor_ui::text::slice::slice;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher as _};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Row {
    Projected {
        row: Box<Self>,
        visual: usize,
    },
    Work {
        run: Option<RunId>,
        segment: usize,
        members: WorkMembers,
    },
    WorkHeader(RunId),
    WorkEntry {
        id: ItemId,
        run: Option<RunId>,
    },
    Chain {
        ids: ActivityChain,
        run: Option<RunId>,
    },
    Text {
        id: ItemId,
        slot: Slot,
        block: usize,
        run: Option<RunId>,
    },
    Prompt(ItemId),
    Failure(ItemId, Recovery),
    Notice(ItemId, SystemNotice),
    Compaction(ItemId),
    Image(ItemId),
    Unread,
    Status(RunId),
    AgentResult(ItemId),
    AgentStatus(ItemId, Option<String>),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ActivityChain {
    items: Vec<ItemId>,
    pub(crate) categories: Vec<activity::ActivityCategory>,
    key: usize,
}

impl ActivityChain {
    fn new(view: &ThreadView, entries: &[ItemId]) -> Self {
        let key = entries
            .iter()
            .rposition(|id| view.ui.get(id).is_some_and(|ui| ui.chain_open.is_some()))
            .unwrap_or(0);
        let mut categories = Vec::with_capacity(entries.len());
        for id in entries {
            if let Some((_, prefix, _)) = view.summary_before(id) {
                categories.extend_from_slice(prefix);
            }
            categories.extend(view.item(id).and_then(activity::category));
        }
        Self {
            items: entries.to_vec(),
            categories,
            key,
        }
    }

    pub(crate) fn key(&self) -> &ItemId {
        &self.items[self.key]
    }

    fn first(&self) -> &ItemId {
        &self.items[0]
    }

    fn last(&self) -> &ItemId {
        &self.items[self.items.len() - 1]
    }

    pub(crate) fn as_slice(&self) -> &[ItemId] {
        &self.items
    }

    pub(crate) fn iter(&self) -> std::slice::Iter<'_, ItemId> {
        self.items.iter()
    }
}

impl<'a> IntoIterator for &'a ActivityChain {
    type Item = &'a ItemId;
    type IntoIter = std::slice::Iter<'a, ItemId>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum WorkMembers {
    Section {
        entries: Vec<ItemId>,
        spans: Vec<Seq>,
        live: bool,
    },
    LaterSegments,
}

impl WorkMembers {
    #[must_use]
    fn from_item(first: ItemId, live: bool) -> Self {
        Self::Section {
            entries: vec![first],
            spans: Vec::new(),
            live,
        }
    }

    #[must_use]
    fn from_span(first: Seq, live: bool) -> Self {
        Self::Section {
            entries: Vec::new(),
            spans: vec![first],
            live,
        }
    }

    fn push_item(&mut self, id: ItemId, live: bool) {
        match self {
            Self::Section {
                entries,
                live: section_live,
                ..
            } => {
                entries.push(id);
                *section_live |= live;
            }
            Self::LaterSegments => {
                unreachable!("invariant: only work sections collect items")
            }
        }
    }

    fn push_span(&mut self, first: Seq, live: bool) {
        match self {
            Self::Section {
                spans,
                live: section_live,
                ..
            } => {
                spans.push(first);
                *section_live |= live;
            }
            Self::LaterSegments => {
                unreachable!("invariant: only work sections collect spans")
            }
        }
    }

    #[must_use]
    pub(crate) fn entries(&self) -> &[ItemId] {
        match self {
            Self::Section { entries, .. } => entries,
            Self::LaterSegments => &[],
        }
    }

    #[must_use]
    fn spans(&self) -> &[Seq] {
        match self {
            Self::Section { spans, .. } => spans,
            Self::LaterSegments => &[],
        }
    }

    #[must_use]
    pub(crate) fn has_work(&self) -> bool {
        match self {
            Self::Section { entries, spans, .. } => !entries.is_empty() || !spans.is_empty(),
            Self::LaterSegments => true,
        }
    }

    #[must_use]
    const fn is_live(&self) -> bool {
        match self {
            Self::Section { live, .. } => *live,
            Self::LaterSegments => false,
        }
    }

    fn loose_key(&self) -> RowKey {
        match self {
            Self::Section { entries, spans, .. } => match (entries.first(), spans.first()) {
                (Some(entry), _) => RowKey::Loose(entry.clone()),
                (None, Some(first)) => RowKey::LooseSpan(*first),
                (None, None) => {
                    unreachable!("invariant: work members start with an item or a span")
                }
            },
            Self::LaterSegments => {
                unreachable!("invariant: a later-segments header always carries a run")
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Slot {
    Prose,
    Plain(PlainSection),
    Text(TextSection),
    Output,
    Answer,
    Preview,
}
impl Slot {
    pub(crate) const fn is_card(self) -> bool {
        matches!(
            self,
            Self::Text(TextSection::ToolImage | TextSection::Report)
        )
    }
    pub(crate) const fn literal(self) -> bool {
        matches!(self, Self::Plain(_))
    }
    pub(crate) const fn is_bubble(self) -> bool {
        matches!(
            self,
            Self::Text(TextSection::User | TextSection::AgentTask | TextSection::AgentMessage)
        )
    }
    pub(crate) fn inline_text(self, item: &Item) -> Option<&str> {
        match self {
            Self::Plain(section) => section.inline_text(item),
            Self::Text(section) => section.inline_text(item),
            Self::Prose | Self::Output | Self::Answer | Self::Preview => self.text(item)?.inline(),
        }
    }
    pub(crate) fn text(self, item: &Item) -> Option<&artisan_api::TextContent> {
        match self {
            Self::Prose => match &item.kind {
                ItemKind::AssistantMessage { text, .. } => Some(text),
                ItemKind::UserMessage { .. }
                | ItemKind::Tool { .. }
                | ItemKind::Agent { .. }
                | ItemKind::Question { .. }
                | ItemKind::Plan { .. }
                | ItemKind::Image { .. }
                | ItemKind::Compaction { .. }
                | ItemKind::Notice { .. }
                | ItemKind::Error { .. } => None,
            },
            Self::Plain(section) => section.text(item),
            Self::Text(section) => section.text(item),
            Self::Output | Self::Answer | Self::Preview => None,
        }
    }
}
impl std::fmt::Display for Slot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Prose => "prose",
            Self::Plain(PlainSection::Error) => "error",
            Self::Text(TextSection::Proposal) => "plan-proposal",
            Self::Text(TextSection::AgentResult) => "result-view",
            Self::Text(TextSection::Report) => "report",
            Self::Text(TextSection::ToolImage) => "tool-image",
            Self::Text(TextSection::Note) => "note",
            Self::Text(TextSection::User) => "user",
            Self::Text(TextSection::AgentTask) => "agent-task",
            Self::Text(TextSection::AgentMessage) => "agent-message",
            Self::Output => "output",
            Self::Answer => "answer",
            Self::Preview => "preview",
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PlainSection {
    Error,
}
impl PlainSection {
    pub(crate) fn inline_text(self, item: &Item) -> Option<&str> {
        self.text(item)?.inline()
    }

    pub(crate) const fn order(self) -> u64 {
        match self {
            Self::Error => 3,
        }
    }
    pub(crate) const fn text(self, item: &Item) -> Option<&artisan_api::TextContent> {
        match (self, &item.kind) {
            (
                Self::Error,
                ItemKind::Error { message, .. } | ItemKind::Notice { text: message, .. },
            ) => Some(message),
            _ => None,
        }
    }
}
pub(crate) fn selection_order(agent_scope: bool, position: u64, slot: Slot) -> Vec<u64> {
    if agent_scope {
        vec![
            match slot {
                Slot::Text(TextSection::AgentTask) => 0,
                Slot::Text(TextSection::AgentResult) => 2,
                Slot::Prose
                | Slot::Plain(_)
                | Slot::Text(_)
                | Slot::Output
                | Slot::Answer
                | Slot::Preview => 1,
            },
            position,
        ]
    } else {
        vec![position]
    }
}

const ROW_BYTES: usize = 1024;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum SystemNotice {
    DiskLow(String),
    ImageUnavailable,
    UnsupportedInput,
    ProviderWarning,
    Flagged { reason: Option<String> },
    Goal(GoalEvent),
    McpServers(Vec<artisan_api::McpServerIssue>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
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

impl SystemNotice {
    fn from_notice(kind: &NoticeKind, text: &artisan_api::TextContent) -> Option<Self> {
        match kind {
            NoticeKind::DiskLow { free_bytes } => {
                let tenths = (u128::from(*free_bytes) * 10 + (1 << 29)) >> 30;
                let amount = if tenths == 0 {
                    "Less than 0.1 GiB".to_owned()
                } else if tenths.is_multiple_of(10) {
                    format!("{} GiB", tenths / 10)
                } else {
                    format!("{}.{} GiB", tenths / 10, tenths % 10)
                };
                Some(Self::DiskLow(amount))
            }
            NoticeKind::ImageUnavailable => Some(Self::ImageUnavailable),
            NoticeKind::UnsupportedInput => Some(Self::UnsupportedInput),
            NoticeKind::ProviderWarning => Some(Self::ProviderWarning),
            NoticeKind::Info => Self::legacy(text.inline()?),
            NoticeKind::Reroute { reason, .. } => Some(Self::Flagged {
                reason: reason
                    .as_deref()
                    .or_else(|| unlabelled_flag(text.inline()?))
                    .map(str::trim)
                    .filter(|reason| !reason.is_empty())
                    .map(str::to_owned),
            }),
            NoticeKind::Goal { state } => Some(Self::Goal(match state.as_str() {
                "active" => GoalEvent::Set,
                "complete" | "completed" => GoalEvent::Complete,
                "paused" => GoalEvent::Paused,
                "blocked" => GoalEvent::Blocked,
                "usageLimited" | "usage_limited" => GoalEvent::UsageLimited,
                "budgetLimited" | "budget_limited" => GoalEvent::BudgetLimited,
                "cleared" => GoalEvent::Cleared,
                _ => GoalEvent::Updated,
            })),
            NoticeKind::McpServers { servers } => {
                let in_settings: Vec<_> = servers
                    .iter()
                    .filter(|server| server.origin == artisan_api::McpServerOrigin::Artisan)
                    .cloned()
                    .collect();
                (!in_settings.is_empty()).then_some(Self::McpServers(in_settings))
            }
            NoticeKind::Safety | NoticeKind::YouShouldKnow { .. } => None,
        }
    }

    fn legacy(text: &str) -> Option<Self> {
        if text.starts_with("The engine made an image that can't be shown: ") {
            return Some(Self::ImageUnavailable);
        }
        if text.contains(" asked for input Artisan can't show yet: ") {
            return Some(Self::UnsupportedInput);
        }
        let (amount, rest) = text
            .strip_prefix("Disk low: ")?
            .split_once(" GiB free on ")?;
        let (whole, fraction) = amount.split_once('.').unwrap_or((amount, ""));
        let valid = !amount.ends_with('.')
            && !whole.is_empty()
            && whole.len() <= 10
            && fraction.len() <= 1
            && whole
                .bytes()
                .chain(fraction.bytes())
                .all(|byte| byte.is_ascii_digit());
        (valid && rest.contains(". Asked the agent to free space; runs stop below "))
            .then(|| Self::DiskLow(format!("{amount} GiB")))
    }
}

fn unlabelled_flag(text: &str) -> Option<&str> {
    let (_, rest) = text.split_once(" handed this turn off (")?;
    Some(rest.split_once(").")?.0)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Diagnostic<'a> {
    Empty,
    Redacted,
    Inline(&'a str),
    Paged,
}

pub(crate) fn diagnostic(message: &artisan_api::TextContent) -> Diagnostic<'_> {
    let Some(text) = message.inline() else {
        return Diagnostic::Paged;
    };
    if text.trim().is_empty() {
        return Diagnostic::Empty;
    }
    let lower = text.to_ascii_lowercase();
    if [
        "authorization:",
        "bearer ",
        "api_key=",
        "api-key:",
        "access_token",
        "refresh_token",
        "password=",
        "cookie:",
        "sk-",
        "ghp_",
        "gho_",
        "github_pat_",
        "private key-----",
        r#""api_key""#,
        r#""password""#,
        r#""token""#,
    ]
    .iter()
    .any(|key| lower.contains(key))
    {
        return Diagnostic::Redacted;
    }
    if text.len() > ROW_BYTES {
        Diagnostic::Paged
    } else {
        Diagnostic::Inline(text)
    }
}

pub(crate) fn plain_ranges(text: &str) -> Vec<std::ops::Range<usize>> {
    let mut ranges = Vec::new();
    let mut start = 0;
    while start < text.len() {
        let mut end = text.floor_char_boundary((start + ROW_BYTES).min(text.len()));
        if end < text.len() {
            let prefix = slice(text, start..end);
            if let Some((index, space)) = prefix
                .char_indices()
                .rev()
                .find(|(_, char)| char.is_whitespace())
                .filter(|(index, _)| *index >= ROW_BYTES / 2)
            {
                end = start + index + space.len_utf8();
            }
        }
        ranges.push(start..end);
        start = end;
    }
    if ranges.is_empty() {
        ranges.push(0..0);
    }
    ranges
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum TextSection {
    Proposal,
    AgentResult,
    Report,
    ToolImage,
    Note,
    User,
    AgentTask,
    AgentMessage,
}
impl TextSection {
    fn inline_text(self, item: &Item) -> Option<&str> {
        if self == Self::ToolImage {
            return activity::image_path(item);
        }
        if self == Self::AgentTask
            && let ItemKind::Agent {
                prompt: None,
                description,
                name,
                ..
            } = &item.kind
            && let Some(description) = description.inline()
        {
            if name.as_deref().is_some_and(|name| {
                (name == "/root" || name.starts_with("/root/")) && name == description
            }) {
                return Some("[This message is encrypted.]");
            }
            if description.is_empty() {
                return Some("Task message not provided by the engine.");
            }
        }
        if self == Self::AgentMessage
            && let ItemKind::Tool {
                tool:
                    artisan_api::ToolKind::AgentMessage {
                        text: artisan_api::TextContent::Inline(text),
                        summary: Some(summary),
                        ..
                    },
                ..
            } = &item.kind
            && text.is_empty()
        {
            return Some(summary);
        }
        self.text(item)?.inline()
    }

    #[expect(
        clippy::match_same_arms,
        reason = "one arm per section and item kind reads as a table"
    )]
    pub(crate) const fn text(self, item: &Item) -> Option<&artisan_api::TextContent> {
        match (self, &item.kind) {
            (Self::Proposal, ItemKind::Plan { proposal, .. }) => proposal.as_ref(),
            (Self::AgentResult | Self::Report, ItemKind::Agent { result, .. }) => result.as_ref(),
            (
                Self::AgentMessage,
                ItemKind::Tool {
                    tool: artisan_api::ToolKind::AgentMessage { text, .. },
                    ..
                },
            ) => Some(text),
            (
                Self::AgentTask,
                ItemKind::Agent {
                    description,
                    prompt,
                    ..
                },
            ) => match prompt {
                Some(prompt) => Some(prompt),
                None => Some(description),
            },
            (Self::User, ItemKind::UserMessage { text, .. }) => Some(text),
            (
                Self::Note,
                ItemKind::Notice {
                    kind: NoticeKind::YouShouldKnow { .. },
                    text,
                },
            ) => Some(text),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum RowKey {
    Projected(Box<Self>, usize),
    Item(ItemId),
    Text(ItemId, Slot, usize),
    Chain(ItemId),
    Work(RunId, usize),
    Loose(ItemId),
    LooseSpan(Seq),
    Unread,
    Status(RunId),
    AgentTask(ItemId),
    AgentResult(ItemId),
    AgentStatus(ItemId),
}

impl Row {
    const fn text(id: ItemId, slot: Slot) -> Self {
        Self::Text {
            id,
            slot,
            block: 0,
            run: None,
        }
    }
    pub fn semantic(&self) -> &Self {
        match self {
            Self::Projected { row, .. } => row,
            Self::Work { .. }
            | Self::WorkHeader(_)
            | Self::WorkEntry { .. }
            | Self::Chain { .. }
            | Self::Text { .. }
            | Self::Prompt(_)
            | Self::Compaction(_)
            | Self::Failure(..)
            | Self::Notice(..)
            | Self::Image(_)
            | Self::Unread
            | Self::Status(_)
            | Self::AgentResult(_)
            | Self::AgentStatus(..) => self,
        }
    }
    pub(crate) const fn visual(&self) -> Option<usize> {
        match self {
            Self::Projected { visual, .. } => Some(*visual),
            Self::Work { .. }
            | Self::WorkHeader(_)
            | Self::WorkEntry { .. }
            | Self::Chain { .. }
            | Self::Text { .. }
            | Self::Prompt(_)
            | Self::Compaction(_)
            | Self::Failure(..)
            | Self::Notice(..)
            | Self::Image(_)
            | Self::Unread
            | Self::Status(_)
            | Self::AgentResult(_)
            | Self::AgentStatus(..) => None,
        }
    }
    pub fn anchor(&self) -> Option<&ItemId> {
        match self {
            Self::Projected { row, .. } => row.anchor(),
            Self::Text { id, .. }
            | Self::WorkEntry { id, .. }
            | Self::Prompt(id)
            | Self::Compaction(id)
            | Self::Failure(id, _)
            | Self::Notice(id, _)
            | Self::Image(id)
            | Self::AgentResult(id) => Some(id),
            Self::Work { members, .. } => members.entries().first(),
            Self::Chain { ids, .. } => Some(ids.first()),
            Self::WorkHeader(_) | Self::Unread | Self::Status(_) | Self::AgentStatus(..) => None,
        }
    }

    pub(crate) fn last_anchor(&self) -> Option<&ItemId> {
        match self {
            Self::Projected { row, .. } => row.last_anchor(),
            Self::Work { members, .. } => members.entries().last(),
            Self::Chain { ids, .. } => Some(ids.last()),
            row @ (Self::WorkHeader(_)
            | Self::WorkEntry { .. }
            | Self::Text { .. }
            | Self::Prompt(_)
            | Self::Compaction(_)
            | Self::Failure(..)
            | Self::Notice(..)
            | Self::Image(_)
            | Self::Unread
            | Self::Status(_)
            | Self::AgentResult(_)
            | Self::AgentStatus(..)) => row.anchor(),
        }
    }

    pub(crate) fn member(&self) -> Option<&ItemId> {
        match self.semantic() {
            Self::Work { .. } | Self::WorkHeader(_) => None,
            row @ (Self::Projected { .. }
            | Self::WorkEntry { .. }
            | Self::Chain { .. }
            | Self::Text { .. }
            | Self::Prompt(_)
            | Self::Compaction(_)
            | Self::Failure(..)
            | Self::Notice(..)
            | Self::Image(_)
            | Self::Unread
            | Self::Status(_)
            | Self::AgentResult(_)
            | Self::AgentStatus(..)) => row.anchor(),
        }
    }

    pub fn key(&self) -> RowKey {
        match self {
            Self::Projected { row, visual } => RowKey::Projected(Box::new(row.key()), *visual),
            Self::Text {
                id,
                slot: Slot::Text(TextSection::AgentTask),
                block: 0,
                ..
            } => RowKey::AgentTask(id.clone()),
            Self::Text {
                id,
                slot: Slot::Text(TextSection::AgentResult),
                block: 0,
                ..
            }
            | Self::AgentResult(id) => RowKey::AgentResult(id.clone()),
            Self::Text {
                id,
                slot: Slot::Prose | Slot::Text(TextSection::User | TextSection::AgentMessage),
                block: 0,
                ..
            }
            | Self::WorkEntry { id, .. }
            | Self::Prompt(id)
            | Self::Compaction(id)
            | Self::Failure(id, _)
            | Self::Notice(id, _)
            | Self::Image(id) => RowKey::Item(id.clone()),
            Self::Text {
                id, slot, block, ..
            } => RowKey::Text(id.clone(), *slot, *block),
            Self::Chain { ids, .. } => RowKey::Chain(ids.key().clone()),
            Self::Work {
                run: Some(run),
                segment,
                ..
            } => RowKey::Work(run.clone(), *segment),
            Self::WorkHeader(run) => RowKey::Work(run.clone(), 0),
            Self::Work {
                run: None, members, ..
            } => members.loose_key(),
            Self::Unread => RowKey::Unread,
            Self::Status(run) => RowKey::Status(run.clone()),
            Self::AgentStatus(id, _) => RowKey::AgentStatus(id.clone()),
        }
    }

    fn is_bubble(&self) -> bool {
        matches!(self.semantic(), Self::Text { slot, .. } if slot.is_bubble())
    }

    pub(crate) fn run(&self) -> Option<&RunId> {
        match self {
            Self::Projected { row, .. } => row.run(),
            Self::Work { run, .. }
            | Self::WorkEntry { run, .. }
            | Self::Chain { run, .. }
            | Self::Text { run, .. } => run.as_ref(),
            Self::Status(run) | Self::WorkHeader(run) => Some(run),
            Self::Prompt(_)
            | Self::Compaction(_)
            | Self::Failure(..)
            | Self::Notice(..)
            | Self::Image(_)
            | Self::Unread
            | Self::AgentResult(_)
            | Self::AgentStatus(..) => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunSummary {
    pub phase: Phase,
    pub started_at: Option<Timestamp>,
    pub ended_at: Option<Timestamp>,
    pub open: bool,
    pub worked: bool,
    pub doing: Option<String>,
}

impl Hash for RunSummary {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        (
            self.phase,
            self.started_at,
            self.ended_at,
            self.open,
            self.worked,
        )
            .hash(state);
    }
}

impl RunSummary {
    pub(crate) const fn live(&self) -> bool {
        !matches!(self.phase, Phase::Unknown | Phase::Settled(_))
    }

    pub(crate) const fn animating(&self) -> bool {
        self.live() && self.ended_at.is_none()
    }
}

#[must_use]
pub(crate) fn frozen(
    mut runs: BTreeMap<RunId, RunSummary>,
    at: Timestamp,
) -> BTreeMap<RunId, RunSummary> {
    for summary in runs.values_mut() {
        if summary.animating() {
            summary.ended_at = Some(at);
        }
    }
    runs
}

#[derive(Debug)]
pub struct Folded {
    pub rows: Vec<Row>,
    pub runs: BTreeMap<RunId, RunSummary>,
    pub turns: Turns,
}

pub(crate) fn composer_only(item: &Item) -> bool {
    match &item.kind {
        ItemKind::Notice {
            kind: NoticeKind::Info | NoticeKind::ProviderWarning,
            text,
        } => text
            .inline()
            .is_some_and(|message| message.trim().is_empty()),
        ItemKind::Notice {
            kind: NoticeKind::Safety | NoticeKind::YouShouldKnow { .. },
            ..
        } => true,
        ItemKind::Notice {
            kind: NoticeKind::McpServers { servers },
            ..
        } => servers
            .iter()
            .all(|server| server.origin != artisan_api::McpServerOrigin::Artisan),
        ItemKind::Question { .. } => super::answered::answered(item).is_none(),
        ItemKind::UserMessage { .. } => {
            matches!(item.status, Status::Cancelled)
                || item.id.as_str().starts_with("coordination-receipt:")
        }
        ItemKind::Plan { proposal, .. } => {
            proposal.is_none() && item.status != Status::AwaitingUser
        }
        ItemKind::AssistantMessage { .. }
        | ItemKind::Tool { .. }
        | ItemKind::Agent { .. }
        | ItemKind::Image { .. }
        | ItemKind::Compaction { .. }
        | ItemKind::Notice { .. }
        | ItemKind::Error { .. } => false,
    }
}

fn run_order(run: &Run) -> (Timestamp, &RunId) {
    (run.started_at, &run.id)
}

fn is_synthetic_user_message(item: &Item) -> bool {
    let id = item.id.as_str();
    id.starts_with("answer-")
        || id.starts_with("coordination-watch:")
        || id.starts_with("coordination-receipt:")
}

fn opens_turn(item: &Item) -> bool {
    item.parent_id.is_none()
        && item.status != Status::Cancelled
        && matches!(
            item.kind,
            ItemKind::UserMessage {
                steer: false,
                from_agent: None,
                sender: None,
                ..
            }
        )
        && !is_synthetic_user_message(item)
}

fn opens_bubble(item: &Item) -> bool {
    item.parent_id.is_none()
        && item.status != Status::Cancelled
        && matches!(
            item.kind,
            ItemKind::UserMessage {
                steer: false,
                from_agent: None,
                ..
            }
        )
        && !is_synthetic_user_message(item)
}

struct UnassignedOpener {
    position: Seq,
    local: bool,
}

fn run_bounds(shown: &[&Item], unloaded: &[&artisan_api::WorkSpan]) -> HashMap<RunId, (Seq, Seq)> {
    let mut bounds: HashMap<RunId, (Seq, Seq)> = HashMap::new();
    let mut record = |run: &RunId, first: Seq, last: Seq| {
        bounds
            .entry(run.clone())
            .and_modify(|(min, max)| {
                *min = (*min).min(first);
                *max = (*max).max(last);
            })
            .or_insert((first, last));
    };
    for item in shown {
        if let Some(run) = &item.run_id {
            record(run, item.position, item.position);
        }
    }
    for span in unloaded {
        if let Some(run) = &span.run_id {
            record(run, span.first, span.last);
        }
    }
    bounds
}

fn opener_claimed_by(
    opener: &UnassignedOpener,
    run: &Run,
    bounds: Option<(Seq, Seq)>,
    turn_end: Option<Seq>,
    has_later_run: bool,
) -> bool {
    if turn_end.is_some_and(|end| opener.position <= end) {
        return false;
    }
    if let Some((start, _)) = bounds {
        return !opener.local && opener.position < start;
    }
    if opener.local {
        return run.is_live() && !has_later_run;
    }
    if run.input_cutoff > 0 {
        return opener.position <= run.input_cutoff;
    }
    run.is_live() && !has_later_run
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Recovery {
    Failed,
    Retrying,
    Recovered,
    Retried,
}

#[derive(Clone, Debug, Default)]
pub struct Turns {
    retries: HashMap<RunId, Recovery>,
    roots: HashMap<RunId, RunId>,
}

impl Turns {
    fn new(
        view: &ThreadView,
        shown: &[&Item],
        unloaded: &[&artisan_api::WorkSpan],
        latest: Option<&Run>,
    ) -> Self {
        let mut runs: Vec<&Run> = view
            .runs
            .values()
            .filter(|run| latest.is_none_or(|latest| latest.id != run.id))
            .chain(latest)
            .collect();
        runs.sort_by(|a, b| run_order(a).cmp(&run_order(b)));
        let opened_by_user: HashSet<&RunId> = shown
            .iter()
            .filter(|item| opens_turn(item))
            .filter_map(|item| item.run_id.as_ref())
            .collect();
        let unassigned_openers: Vec<UnassignedOpener> = shown
            .iter()
            .filter(|item| opens_turn(item) && item.run_id.is_none())
            .map(|item| UnassignedOpener {
                position: item.position,
                local: item.seq == 0,
            })
            .collect();
        let bounds = run_bounds(shown, unloaded);
        let mut roots: HashMap<RunId, RunId> = HashMap::with_capacity(runs.len());
        let mut previous: Option<&Run> = None;
        let mut turn_end: Option<Seq> = None;
        let mut next_opener = 0;
        for (index, run) in runs.iter().enumerate() {
            let has_later_run = index + 1 < runs.len();
            let run_span = bounds.get(&run.id).copied();
            while unassigned_openers
                .get(next_opener)
                .is_some_and(|opener| turn_end.is_some_and(|end| opener.position <= end))
            {
                next_opener += 1;
            }
            let mut claimed_opener = None;
            if run.continuation.is_none() {
                while let Some(opener) = unassigned_openers.get(next_opener).filter(|opener| {
                    opener_claimed_by(opener, run, run_span, turn_end, has_later_run)
                }) {
                    claimed_opener = Some(opener.position);
                    next_opener += 1;
                }
            }
            let starts_new_turn =
                previous.is_none() || opened_by_user.contains(&run.id) || claimed_opener.is_some();
            let root = if starts_new_turn {
                run.id.clone()
            } else {
                previous
                    .and_then(|previous| roots.get(&previous.id).cloned())
                    .unwrap_or_else(|| run.id.clone())
            };
            roots.insert(run.id.clone(), root);
            let run_end = run_span
                .map(|(_, max)| max)
                .into_iter()
                .chain(claimed_opener)
                .max();
            turn_end = if starts_new_turn {
                run_end
            } else {
                turn_end.into_iter().chain(run_end).max()
            };
            previous = Some(run);
        }
        let mut retries = HashMap::new();
        for (failed, next) in runs.iter().zip(runs.iter().skip(1)).rev() {
            if matches!(
                next.continuation,
                Some(artisan_api::Continuation::Overloaded | artisan_api::Continuation::UsageLimit)
            ) && roots.get(&failed.id) == roots.get(&next.id)
            {
                let recovery = match next.status() {
                    artisan_api::RunStatus::Running => Recovery::Retrying,
                    artisan_api::RunStatus::Done => Recovery::Recovered,
                    artisan_api::RunStatus::Failed
                    | artisan_api::RunStatus::Cancelled
                    | artisan_api::RunStatus::Interrupted
                    | artisan_api::RunStatus::Refused => {
                        retries.get(&next.id).copied().unwrap_or(Recovery::Retried)
                    }
                };
                retries.insert(failed.id.clone(), recovery);
            }
        }
        Self { retries, roots }
    }

    fn of(&self, run: &RunId) -> RunId {
        self.roots.get(run).unwrap_or(run).clone()
    }
}

fn ended_empty(item: &Item) -> bool {
    item.status.is_terminal()
        && matches!(&item.kind, ItemKind::AssistantMessage { text, .. }
            if text.inline().is_some_and(|text| text.trim().is_empty()))
}

fn daemon_message(item: &Item) -> bool {
    match &item.kind {
        ItemKind::UserMessage { from_agent, .. } => from_agent.is_none(),
        ItemKind::AssistantMessage { phase, .. } => {
            *phase == TextPhase::Final && item.status == Status::Done
        }
        ItemKind::Question { .. } | ItemKind::Image { .. } | ItemKind::Error { .. } => true,
        ItemKind::Notice { kind, .. } => matches!(
            kind,
            NoticeKind::ProviderWarning | NoticeKind::Safety | NoticeKind::YouShouldKnow { .. }
        ),
        ItemKind::Tool { .. } | ItemKind::Plan { .. } => item.status == Status::AwaitingUser,
        ItemKind::Agent { .. } | ItemKind::Compaction { .. } => false,
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "one pass over the items, in transcript order, deciding each one's row"
)]
pub fn fold(view: &ThreadView, latest: Option<&Run>, scope: Option<&ItemId>) -> Folded {
    let daemon = view.thread.is_daemon() && scope.is_none();
    let to_scope = |item: &Item| {
        scope.is_some_and(|agent| {
            activity::agent_message(item).is_some_and(|message| {
                message.direction == artisan_api::MessageDirection::Sent
                    && message.to.as_ref() == Some(agent)
            })
        })
    };
    let shown: Vec<&Item> = view
        .shown()
        .filter(|item| (!daemon || daemon_message(item)) && !ended_empty(item))
        .filter(|item| scope.is_none_or(|agent| descends_from(view, item, agent) || to_scope(item)))
        .collect();
    let loaded: HashSet<&ItemId> = shown.iter().map(|item| &item.id).collect();
    let unloaded: Vec<&artisan_api::WorkSpan> = if !daemon && scope.is_none() {
        view.shown_work().collect()
    } else {
        Vec::new()
    };
    let turns = Turns::new(view, &shown, &unloaded, latest);
    let runs = summaries(view, &shown, &unloaded, latest, &turns);
    let turn = |run: &Option<RunId>| run.as_ref().map(|run| turns.of(run));
    let is_live_run = |run: &Option<RunId>| {
        run.as_ref().is_some_and(|id| {
            latest
                .filter(|latest| &latest.id == id)
                .or_else(|| view.runs.get(id))
                .is_some_and(Run::is_live)
        })
    };
    let mut rows: Vec<Row> = Vec::new();
    let mut work: Option<(Option<RunId>, WorkMembers)> = None;
    let mut segments: HashMap<Option<RunId>, usize> = HashMap::new();
    let mut run_starts: BTreeMap<RunId, Seq> = BTreeMap::new();
    for item in &shown {
        if let Some(raw_run) = &item.run_id {
            let root = turns.of(raw_run);
            if *raw_run == root && opens_bubble(item) {
                run_starts.entry(root).or_insert(item.position);
            }
        }
    }
    let mut flush = |work: &mut Option<(Option<RunId>, WorkMembers)>, rows: &mut Vec<Row>| {
        if let Some((run, members)) = work.take() {
            let next = segments.entry(run.clone()).or_default();
            rows.push(Row::Work {
                run,
                segment: *next,
                members,
            });
            *next += 1;
        }
    };
    let mut context: Option<RunId> = None;
    let mut spans = unloaded.iter().peekable();
    for item in &shown {
        while let Some(span) = spans.next_if(|span| span.first < item.position) {
            fold_span(
                span,
                &turn,
                &is_live_run,
                &run_starts,
                &mut context,
                &mut work,
                &mut rows,
                &mut flush,
            );
        }
        if item.parent_id.as_ref().is_some_and(|parent| {
            scope.is_none() || (loaded.contains(parent) && Some(parent) != scope)
        }) {
            continue;
        }
        if composer_only(item)
            || matches!(item.kind, ItemKind::UserMessage { .. })
                && item.id.as_str().starts_with("answer-")
        {
            continue;
        }
        if scope.is_some() && to_scope(item) {
            flush(&mut work, &mut rows);
            rows.push(Row::text(
                item.id.clone(),
                Slot::Text(TextSection::AgentMessage),
            ));
            continue;
        }
        let mid_run = match &work {
            Some((current, ..)) => {
                scope.is_some() || current.is_some() && *current == turn(&item.run_id)
            }
            None => false,
        };
        let own_row = match &item.kind {
            ItemKind::UserMessage { steer: true, .. } if !daemon && item.run_id.is_some() => None,
            ItemKind::UserMessage {
                from_agent: Some(_),
                ..
            } => None,
            ItemKind::UserMessage { .. } => {
                Some(Row::text(item.id.clone(), Slot::Text(TextSection::User)))
            }
            ItemKind::AssistantMessage {
                phase: TextPhase::Final,
                ..
            } if scope.is_none() => Some(Row::text(item.id.clone(), Slot::Prose)),
            ItemKind::Question { .. } => Some(Row::Prompt(item.id.clone())),
            ItemKind::Notice { kind, text } => SystemNotice::from_notice(kind, text)
                .map(|notice| Row::Notice(item.id.clone(), notice)),
            ItemKind::Error { .. } => {
                let state = item
                    .run_id
                    .as_ref()
                    .filter(|_| item.parent_id.is_none())
                    .and_then(|run| turns.retries.get(run))
                    .copied()
                    .unwrap_or(Recovery::Failed);
                (state != Recovery::Recovered).then(|| Row::Failure(item.id.clone(), state))
            }
            ItemKind::Tool { .. } | ItemKind::Plan { .. }
                if item.status == Status::AwaitingUser =>
            {
                Some(Row::Prompt(item.id.clone()))
            }
            ItemKind::Compaction { .. } if !mid_run || item.status == Status::Failed => {
                Some(Row::Compaction(item.id.clone()))
            }
            ItemKind::Image { .. } => Some(Row::Image(item.id.clone())),
            ItemKind::AssistantMessage { .. }
            | ItemKind::Tool { .. }
            | ItemKind::Agent { .. }
            | ItemKind::Plan { .. }
            | ItemKind::Compaction { .. } => None,
        };
        if let Some(row) = own_row {
            flush(&mut work, &mut rows);
            rows.push(row);
            context = turn(&item.run_id);
            continue;
        }
        let run = if scope.is_some() {
            None
        } else if turn(&item.run_id)
            .and_then(|run| run_starts.get(&run))
            .is_some_and(|start| item.position < *start)
        {
            context.clone()
        } else {
            turn(&item.run_id)
        };
        context.clone_from(&run);
        let item_live = is_live_run(&item.run_id);
        match &mut work {
            Some((current, members)) if *current == run => {
                members.push_item(item.id.clone(), item_live);
            }
            _ => {
                flush(&mut work, &mut rows);
                work = Some((run, WorkMembers::from_item(item.id.clone(), item_live)));
            }
        }
    }
    for span in spans {
        fold_span(
            span,
            &turn,
            &is_live_run,
            &run_starts,
            &mut context,
            &mut work,
            &mut rows,
            &mut flush,
        );
    }
    flush(&mut work, &mut rows);
    if let Some(agent) = scope {
        rows.insert(
            0,
            Row::text(agent.clone(), Slot::Text(TextSection::AgentTask)),
        );
        let running = view
            .item(agent)
            .is_some_and(|item| item.status == Status::Running);
        if running {
            let steps: Vec<&Item> = shown
                .iter()
                .copied()
                .filter(|item| item.parent_id.as_ref() == Some(agent))
                .collect();
            rows.push(Row::AgentStatus(
                agent.clone(),
                activity::doing(&steps, &agent_names(&shown)),
            ));
        } else if view.item(agent).and_then(agent_report).is_some() {
            rows.push(Row::AgentResult(agent.clone()));
        }
    } else if view.window().gap.is_none()
        && let Some(run) = latest.filter(|run| still_running(view, run))
    {
        rows.push(Row::Status(run.id.clone()));
    }
    if scope.is_none() && !daemon {
        rows = head_every_run(rows, view, &shown, &run_starts, latest, &turns);
    }
    Folded { rows, runs, turns }
}

pub(crate) fn row_ids(row: &Row) -> impl Iterator<Item = &ItemId> {
    let (chain, anchor) = match row {
        Row::Work { .. } | Row::WorkHeader(_) => (None, None),
        Row::Chain { ids, .. } => (Some(ids.as_slice()), None),
        other @ (Row::Projected { .. }
        | Row::WorkEntry { .. }
        | Row::Text { .. }
        | Row::Prompt(_)
        | Row::Compaction(_)
        | Row::Failure(..)
        | Row::Notice(..)
        | Row::Image(_)
        | Row::Unread
        | Row::Status(_)
        | Row::AgentResult(_)
        | Row::AgentStatus(..)) => (None, other.anchor()),
    };
    chain.into_iter().flatten().chain(anchor)
}

pub(crate) fn mark_unread(
    mut rows: Vec<(Row, u64)>,
    view: &ThreadView,
    turns: &Turns,
    after: Seq,
) -> Vec<(Row, u64)> {
    let first = {
        let own: HashSet<&ItemId> = rows.iter().flat_map(|(row, _)| row_ids(row)).collect();
        let unseen = |id: &ItemId| view.item(id).is_some_and(|item| item.seq > after);
        let Some(first) = rows.iter().position(|(row, _)| row_ids(row).any(unseen)) else {
            return rows;
        };
        let new_work = |members: &WorkMembers| {
            let mut hidden = members
                .entries()
                .iter()
                .filter(|id| !own.contains(id))
                .peekable();
            hidden.peek().is_none() || hidden.any(unseen)
        };
        let turn = row_turn(&rows[first].0, view, turns);
        let heads_first = |previous: &Row| {
            turn.is_some()
                && row_turn(previous, view, turns) == turn
                && (matches!(previous, Row::WorkHeader(_))
                    || matches!(previous, Row::Work { members, .. } if new_work(members)))
        };
        match first.checked_sub(1) {
            Some(header) if heads_first(&rows[header].0) => header,
            _ => first,
        }
    };
    if first > 0 {
        rows.insert(first, (Row::Unread, 0));
    }
    rows
}

#[expect(
    clippy::too_many_lines,
    reason = "one pass placing every turn's single header right after its opening message"
)]
fn head_every_run(
    mut rows: Vec<Row>,
    view: &ThreadView,
    shown: &[&Item],
    run_starts: &BTreeMap<RunId, Seq>,
    latest: Option<&Run>,
    turns: &Turns,
) -> Vec<Row> {
    let mut first_work: HashMap<RunId, usize> = HashMap::new();
    for (index, row) in rows.iter().enumerate() {
        match row {
            Row::Work {
                run: Some(run),
                segment: 0,
                ..
            }
            | Row::WorkHeader(run) => {
                first_work.entry(run.clone()).or_insert(index);
            }
            Row::Projected { .. }
            | Row::Work { .. }
            | Row::WorkEntry { .. }
            | Row::Chain { .. }
            | Row::Text { .. }
            | Row::Prompt(_)
            | Row::Compaction(_)
            | Row::Failure(..)
            | Row::Notice(..)
            | Row::Image(_)
            | Row::Unread
            | Row::Status(_)
            | Row::AgentResult(_)
            | Row::AgentStatus(..) => {}
        }
    }
    let mut opening: HashMap<Seq, &ItemId> = HashMap::new();
    for item in shown {
        if opens_bubble(item) {
            opening.entry(item.position).or_insert(&item.id);
        }
    }
    let mut heads: HashMap<&ItemId, Vec<(&RunId, bool)>> = HashMap::new();
    let mut message_index: BTreeMap<&ItemId, usize> = BTreeMap::new();
    for (run, start) in run_starts {
        if let Some(message) = opening.get(start) {
            heads
                .entry(message)
                .or_default()
                .push((run, first_work.contains_key(run)));
        }
    }
    for (index, row) in rows.iter().enumerate() {
        if let Some(anchor) = row.anchor()
            && heads.contains_key(anchor)
        {
            message_index.insert(anchor, index);
        }
    }
    let mut shifted: HashSet<RunId> = HashSet::new();
    let mut inserted: HashSet<RunId> = HashSet::new();
    let mut after: BTreeMap<usize, Vec<(RunId, bool)>> = BTreeMap::new();
    for (message, index) in message_index {
        for &(run, has_work) in &heads[message] {
            if first_work.get(run) == Some(&(index + 1)) {
                continue;
            }
            if has_work {
                shifted.insert(run.clone());
            }
            inserted.insert(run.clone());
            after
                .entry(index)
                .or_default()
                .push((run.clone(), has_work));
        }
    }
    for entries in after.values_mut() {
        entries.sort_by(|(a, _), (b, _)| a.cmp(b));
    }
    let leading_header = rows.first().and_then(|first| {
        if first.is_bubble() {
            return None;
        }
        let run = row_turn(first, view, turns)?;
        if run_starts.contains_key(&run) {
            return None;
        }
        first_work
            .get(&run)
            .is_some_and(|&index| index > 0)
            .then_some(run)
    });
    if let Some(run) = &leading_header {
        shifted.insert(run.clone());
        inserted.insert(run.clone());
    }
    if !shifted.is_empty() {
        for row in &mut rows {
            if let Row::Work {
                run: Some(run),
                segment,
                ..
            } = row
                && shifted.contains(run)
            {
                *segment += 1;
            }
        }
    }
    let mut headed_rows = Vec::with_capacity(rows.len() + inserted.len() + 1);
    if let Some(run) = leading_header {
        headed_rows.push(Row::Work {
            run: Some(run),
            segment: 0,
            members: WorkMembers::LaterSegments,
        });
    }
    for (index, row) in rows.into_iter().enumerate() {
        headed_rows.push(row);
        if let Some(runs) = after.remove(&index) {
            headed_rows.extend(runs.into_iter().map(|(run, has_work)| {
                if has_work {
                    Row::Work {
                        run: Some(run),
                        segment: 0,
                        members: WorkMembers::LaterSegments,
                    }
                } else {
                    Row::WorkHeader(run)
                }
            }));
        }
    }
    if view.viewport.gap.is_none()
        && let Some(run) = latest.filter(|run| still_running(view, run))
    {
        let id = turns.of(&run.id);
        if !first_work.contains_key(&id) && !inserted.contains(&id) {
            let status = headed_rows
                .iter()
                .rposition(|row| matches!(row, Row::Status(_)))
                .unwrap_or(headed_rows.len());
            headed_rows.insert(status, Row::WorkHeader(id));
        }
    }
    headed_rows
}

#[expect(
    clippy::too_many_arguments,
    reason = "folding an unloaded span shares the fold pass's context, work buffer and flush"
)]
fn fold_span(
    span: &artisan_api::WorkSpan,
    turn: &impl Fn(&Option<RunId>) -> Option<RunId>,
    is_live_run: &impl Fn(&Option<RunId>) -> bool,
    run_starts: &BTreeMap<RunId, Seq>,
    context: &mut Option<RunId>,
    work: &mut Option<(Option<RunId>, WorkMembers)>,
    rows: &mut Vec<Row>,
    flush: &mut impl FnMut(&mut Option<(Option<RunId>, WorkMembers)>, &mut Vec<Row>),
) {
    let run = if turn(&span.run_id)
        .and_then(|run| run_starts.get(&run))
        .is_some_and(|start| span.first < *start)
    {
        context.clone()
    } else {
        turn(&span.run_id)
    };
    let span_live = is_live_run(&span.run_id);
    context.clone_from(&run);
    match work {
        Some((current, members)) if *current == run => members.push_span(span.first, span_live),
        _ => {
            flush(work, rows);
            *work = Some((run, WorkMembers::from_span(span.first, span_live)));
        }
    }
}

pub fn expanded(
    view: &ThreadView,
    rows: Vec<Row>,
    runs: &BTreeMap<RunId, RunSummary>,
) -> Vec<(Row, u64)> {
    expand(view, rows, runs).rows
}

pub(crate) struct Expansion {
    pub rows: Vec<(Row, u64)>,
    pub work: Vec<WorkBoundary>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WorkDemand {
    Visible,
    Scroll,
}

pub(crate) struct WorkBoundary {
    pub demand: WorkDemand,
    pub first: Seq,
    pub before: Option<RowKey>,
}

impl Expansion {
    fn with_boundaries(
        view: &ThreadView,
        rows: Vec<(Row, u64)>,
        mut boundaries: Vec<(Seq, usize, WorkDemand)>,
    ) -> Self {
        if view.has_summaries() {
            for (index, (row, _)) in rows.iter().enumerate() {
                if let Row::WorkEntry { id, .. } = row
                    && let Some((first, _, demand)) = view.summary_before(id)
                {
                    boundaries.push((first, index, demand));
                }
            }
            boundaries.sort_unstable_by_key(|(_, index, _)| *index);
        }
        let work = boundaries
            .into_iter()
            .map(|(first, index, demand)| WorkBoundary {
                demand,
                first,
                before: rows.get(index).map(|(row, _)| row.key()),
            })
            .collect();
        Self { rows, work }
    }
}

fn clips_oldest_work(view: &ThreadView, run: Option<&RunId>, members: &WorkMembers) -> bool {
    !view.viewport.exhausted
        && view.viewport.oldest.is_some()
        && run.is_some_and(|id| {
            !view.work_open.contains_key(id)
                && view.runs.get(id).is_some_and(Run::expands_transcript_work)
        })
        && !members.entries().is_empty()
}

pub(crate) fn expand(
    view: &ThreadView,
    rows: Vec<Row>,
    runs: &BTreeMap<RunId, RunSummary>,
) -> Expansion {
    let children = children(&view.shown().collect::<Vec<_>>());
    let mut expanded = Vec::new();
    let mut boundaries = Vec::new();
    let versioned = |row: Row| {
        let revision = version(view, &row, &children, runs);
        (row, revision)
    };
    let newest = rows.iter().rposition(|row| matches!(row, Row::Work { .. }));
    for (index, row) in rows.into_iter().enumerate() {
        let mut emit = |row| expanded.push(versioned(row));
        match row {
            Row::Work {
                run,
                segment,
                members,
            } => {
                let open = members.is_live()
                    || run
                        .as_ref()
                        .and_then(|id| runs.get(id))
                        .is_none_or(|summary| summary.open);
                let clipped = index == 0 && open && clips_oldest_work(view, run.as_ref(), &members);
                if segment == 0 && !clipped {
                    emit(Row::Work {
                        run: run.clone(),
                        segment,
                        members: members.clone(),
                    });
                }
                if !open {
                    continue;
                }
                let first_page = newest == Some(index)
                    || run
                        .as_ref()
                        .is_some_and(|id| view.work_open.get(id) == Some(&true));
                expand_section(
                    view,
                    run.as_ref(),
                    &members,
                    first_page,
                    &mut expanded,
                    &mut boundaries,
                    &versioned,
                );
            }
            Row::AgentResult(id) => emit(Row::Text {
                id,
                slot: Slot::Text(TextSection::AgentResult),
                block: 0,
                run: None,
            }),
            Row::Prompt(id)
                if view.item(&id).is_some_and(|item| {
                    matches!(
                        item.kind,
                        ItemKind::Plan {
                            proposal: Some(_),
                            ..
                        }
                    )
                }) =>
            {
                emit(Row::Text {
                    id: id.clone(),
                    slot: Slot::Text(TextSection::Proposal),
                    block: 0,
                    run: None,
                });
                emit(Row::Prompt(id));
            }
            ref alert @ (Row::Failure(ref id, _) | Row::Notice(ref id, _))
                if view.ui.get(id).and_then(|ui| ui.expanded) == Some(true)
                    && view
                        .item(id)
                        .and_then(|item| PlainSection::Error.text(item))
                        .is_some_and(|text| diagnostic(text) == Diagnostic::Paged) =>
            {
                emit(alert.clone());
                emit(Row::text(id.clone(), Slot::Plain(PlainSection::Error)));
            }
            other @ (Row::Failure(..)
            | Row::Notice(..)
            | Row::Image(_)
            | Row::Projected { .. }
            | Row::WorkHeader(_)
            | Row::WorkEntry { .. }
            | Row::Chain { .. }
            | Row::Text { .. }
            | Row::Prompt(_)
            | Row::Compaction(_)
            | Row::Unread
            | Row::Status(_)
            | Row::AgentStatus(..)) => emit(other),
        }
    }
    Expansion::with_boundaries(view, expanded, boundaries)
}

fn expand_section(
    view: &ThreadView,
    run: Option<&RunId>,
    members: &WorkMembers,
    first_page: bool,
    rows: &mut Vec<(Row, u64)>,
    boundaries: &mut Vec<(Seq, usize, WorkDemand)>,
    versioned: &impl Fn(Row) -> (Row, u64),
) {
    let mut rest = members.entries();
    for first in members.spans() {
        let count = rest
            .iter()
            .take_while(|id| view.position_of(id).is_some_and(|at| at < *first))
            .count();
        let (before, after) = rest.split_at(count);
        expand_entries(view, run, before, &mut |row| rows.push(versioned(row)));
        let demand = if first_page && after.is_empty() && members.spans().last() == Some(first) {
            WorkDemand::Visible
        } else {
            WorkDemand::Scroll
        };
        boundaries.push((*first, rows.len(), demand));
        rest = after;
    }
    expand_entries(view, run, rest, &mut |row| rows.push(versioned(row)));
}

fn expand_entries(
    view: &ThreadView,
    run: Option<&RunId>,
    entries: &[ItemId],
    emit: &mut impl FnMut(Row),
) {
    let mut index = 0;
    while index < entries.len() {
        let count = entries[index..]
            .iter()
            .take_while(|id| {
                view.item(id)
                    .is_some_and(|item| activity::category(item).is_some())
            })
            .count();
        if count > 0 {
            let entries_in_chain = &entries[index..index + count];
            let ids = ActivityChain::new(view, entries_in_chain);
            let chain_open = view
                .ui
                .get(ids.key())
                .and_then(|ui| ui.chain_open)
                .unwrap_or(false);
            emit(Row::Chain {
                ids,
                run: run.cloned(),
            });
            if chain_open {
                for id in entries_in_chain.iter().cloned() {
                    emit(Row::WorkEntry {
                        id: id.clone(),
                        run: run.cloned(),
                    });
                    let expanded = view.ui.get(&id).and_then(|ui| ui.expanded).unwrap_or(false);
                    if expanded && view.item(&id).and_then(activity::image_path).is_some() {
                        emit(Row::Text {
                            id,
                            slot: Slot::Text(TextSection::ToolImage),
                            block: 0,
                            run: run.cloned(),
                        });
                    }
                }
            }
            index += count;
        } else {
            let id = entries[index].clone();
            index += 1;
            match view.item(&id).map(|item| &item.kind) {
                Some(ItemKind::AssistantMessage { .. }) => {
                    emit(Row::text(id, Slot::Prose));
                }
                Some(ItemKind::Plan {
                    proposal: Some(_), ..
                }) => emit(Row::Text {
                    id,
                    slot: Slot::Text(TextSection::Proposal),
                    block: 0,
                    run: run.cloned(),
                }),
                Some(ItemKind::Plan { proposal: None, .. }) => {}
                Some(ItemKind::Error { message, .. }) => {
                    emit(Row::Failure(id.clone(), Recovery::Recovered));
                    if view.ui.get(&id).and_then(|ui| ui.expanded) == Some(true)
                        && diagnostic(message) == Diagnostic::Paged
                    {
                        emit(Row::text(id, Slot::Plain(PlainSection::Error)));
                    }
                }
                Some(ItemKind::Compaction { .. }) => emit(Row::Compaction(id)),
                Some(ItemKind::UserMessage { .. }) => {
                    emit(Row::text(id, Slot::Text(TextSection::User)));
                }
                _ => emit(Row::WorkEntry {
                    id,
                    run: run.cloned(),
                }),
            }
        }
    }
}

const fn agent_report(item: &Item) -> Option<&artisan_api::TextContent> {
    match &item.kind {
        ItemKind::Agent { result, .. } => result.as_ref(),
        ItemKind::UserMessage { .. }
        | ItemKind::AssistantMessage { .. }
        | ItemKind::Tool { .. }
        | ItemKind::Question { .. }
        | ItemKind::Plan { .. }
        | ItemKind::Image { .. }
        | ItemKind::Compaction { .. }
        | ItemKind::Notice { .. }
        | ItemKind::Error { .. } => None,
    }
}

fn descends_from(view: &ThreadView, item: &Item, agent: &ItemId) -> bool {
    let mut parent = item.parent_id.as_ref();
    for _ in 0..16 {
        match parent {
            Some(id) if id == agent => return true,
            Some(id) => parent = view.item(id).and_then(|item| item.parent_id.as_ref()),
            None => return false,
        }
    }
    false
}

fn agent_names(items: &[&Item]) -> HashMap<ItemId, String> {
    items
        .iter()
        .filter_map(|item| Some((item.id.clone(), item.agent_label()?)))
        .collect()
}

fn children<'a>(items: &[&'a Item]) -> HashMap<ItemId, Vec<&'a Item>> {
    let mut children: HashMap<ItemId, Vec<&Item>> = HashMap::new();
    for item in items {
        if let Some(parent) = &item.parent_id {
            children.entry(parent.clone()).or_default().push(item);
        }
    }
    children
}

#[expect(
    clippy::too_many_lines,
    reason = "one pass grouping shown items, unloaded spans and the latest run into each run's summary"
)]
fn summaries(
    view: &ThreadView,
    shown: &[&Item],
    unloaded: &[&artisan_api::WorkSpan],
    latest: Option<&Run>,
    roots: &Turns,
) -> BTreeMap<RunId, RunSummary> {
    let mut by_run: HashMap<&RunId, Vec<&Item>> = HashMap::new();
    for item in shown {
        if let Some(run) = &item.run_id {
            by_run.entry(run).or_default().push(item);
        }
    }
    let mut unloaded_work: HashSet<&RunId> = HashSet::new();
    for span in unloaded {
        if let Some(run) = &span.run_id {
            by_run.entry(run).or_default();
            if span.worked {
                unloaded_work.insert(run);
            }
        }
    }
    if let Some(run) = latest {
        by_run.entry(&run.id).or_default();
    }
    let mut summaries: BTreeMap<RunId, RunSummary> = by_run
        .into_iter()
        .map(|(run_id, items)| {
            let latest = latest
                .filter(|run| &run.id == run_id)
                .or_else(|| view.runs.get(run_id));
            let (phase, started_at, ended_at) =
                latest.map_or((Phase::Unknown, None, None), |run| {
                    (
                        phase::turn_phase(run, &items, &view.live),
                        Some(run.started_at),
                        run.ended_at(),
                    )
                });
            let phase =
                if matches!(phase, Phase::Settled(_)) && parked_with_work(view, run_id, latest) {
                    Phase::Background
                } else {
                    phase
                };
            let live = !matches!(phase, Phase::Unknown | Phase::Settled(_));
            let open = if live && !phase.answered() {
                true
            } else {
                view.work_open
                    .get(run_id)
                    .copied()
                    .unwrap_or_else(|| !phase.answered())
            };
            (
                run_id.clone(),
                RunSummary {
                    phase,
                    started_at,
                    ended_at: if live { None } else { ended_at },
                    open,
                    worked: unloaded_work.contains(run_id)
                        || items.iter().any(|item| {
                            matches!(
                                item.kind,
                                ItemKind::Tool { .. }
                                    | ItemKind::Agent { .. }
                                    | ItemKind::Plan { .. }
                            )
                        }),
                    doing: live
                        .then(|| {
                            let steps: Vec<&Item> = items
                                .iter()
                                .copied()
                                .filter(|item| item.parent_id.is_none())
                                .collect();
                            activity::doing(&steps, &agent_names(shown))
                        })
                        .flatten(),
                },
            )
        })
        .collect();
    let mut turns: BTreeMap<RunId, Vec<RunId>> = BTreeMap::new();
    for run in summaries.keys() {
        turns.entry(roots.of(run)).or_default().push(run.clone());
    }
    for (root, mut members) in turns {
        if members.len() < 2 && members.first() == Some(&root) {
            continue;
        }
        members.sort_by(|a, b| (summaries[a].started_at, a).cmp(&(summaries[b].started_at, b)));
        let (first, last) = (
            &summaries[&members[0]],
            &summaries[&members[members.len() - 1]],
        );
        let live = last.live();
        let any_done = members.iter().any(|run| summaries[run].phase.answered());
        let open = if live && !any_done {
            true
        } else {
            view.work_open
                .get(&root)
                .copied()
                .unwrap_or_else(|| !any_done && !last.phase.answered())
        };
        let started_at = latest
            .filter(|run| run.id == root)
            .or_else(|| view.runs.get(&root))
            .map(|run| run.started_at)
            .into_iter()
            .chain(first.started_at)
            .min();
        let merged = RunSummary {
            phase: last.phase,
            started_at,
            ended_at: last.ended_at,
            open,
            worked: members.iter().any(|run| summaries[run].worked),
            doing: last.doing.clone(),
        };
        summaries.insert(root, merged.clone());
        for run in members {
            summaries.insert(run, merged.clone());
        }
    }
    summaries
}

fn parked_with_work(view: &ThreadView, run: &RunId, latest: Option<&Run>) -> bool {
    view.background_work && latest.is_some_and(|latest| latest.id == *run)
}

fn still_running(view: &ThreadView, run: &Run) -> bool {
    run.status().is_live() || view.background_work
}

const PAD_TOP: f32 = 40.0;
const TURN_GAP: f32 = 32.0;
const BLOCK_GAP: f32 = 24.0;
const REPLY_SEAM: f32 = 8.0;
const STATUS_AFTER_WORK: f32 = 12.0;
const STATUS_GAP: f32 = 32.0;

fn row_turn(row: &Row, view: &ThreadView, turns: &Turns) -> Option<RunId> {
    match row {
        Row::Work { run, .. } | Row::WorkEntry { run, .. } | Row::Chain { run, .. } => run.clone(),
        Row::WorkHeader(run) => Some(run.clone()),
        Row::Text {
            slot: slot @ Slot::Text(_),
            run,
            ..
        } if !slot.is_bubble() => run.clone(),
        Row::Status(run) => Some(turns.of(run)),
        other @ (Row::Projected { .. }
        | Row::Text { .. }
        | Row::Prompt(_)
        | Row::Compaction(_)
        | Row::Failure(..)
        | Row::Notice(..)
        | Row::Image(_)
        | Row::Unread
        | Row::AgentResult(_)
        | Row::AgentStatus(..)) => other
            .anchor()
            .and_then(|id| view.item(id))
            .and_then(|item| item.run_id.as_ref())
            .map(|run| turns.of(run)),
    }
}

fn bubble_row(row: &Row) -> bool {
    matches!(
        row,
        Row::Text {
            slot: Slot::Prose | Slot::Text(TextSection::User),
            ..
        }
    )
}

pub fn gap(view: &ThreadView, turns: &Turns, rows: &[(Row, u64)], index: usize) -> f32 {
    let row = &rows[index].0;
    {
        let Some((previous, _)) = index.checked_sub(1).and_then(|index| rows.get(index)) else {
            return if view.viewport.exhausted || view.viewport.oldest.is_none() {
                PAD_TOP
            } else {
                BLOCK_GAP
            };
        };
        if row.visual().is_some_and(|visual| visual > 0) {
            return 0.0;
        }
        let (row, previous) = (row.semantic(), previous.semantic());
        let (run, previous_run) = (row_turn(row, view, turns), row_turn(previous, view, turns));
        match (previous, row) {
            (Row::Chain { .. }, Row::WorkEntry { id, .. })
                if view
                    .item(id)
                    .is_some_and(|item| activity::category(item).is_some()) =>
            {
                0.0
            }
            (Row::WorkEntry { id: previous, .. }, Row::WorkEntry { id, .. })
                if run == previous_run
                    && view
                        .item(previous)
                        .is_some_and(|item| activity::category(item).is_some())
                    && view
                        .item(id)
                        .is_some_and(|item| activity::category(item).is_some()) =>
            {
                4.0
            }
            (
                Row::WorkEntry { id: previous, .. },
                Row::Text {
                    id,
                    slot: Slot::Text(TextSection::ToolImage),
                    block: 0,
                    ..
                },
            ) if id == previous => 4.0,
            (_, Row::Text { block: 1.., .. }) => 0.0,
            (previous, current)
                if view.thread.is_daemon() && bubble_row(previous) && bubble_row(current) =>
            {
                12.0
            }
            (
                Row::Work { .. }
                | Row::WorkHeader(_)
                | Row::WorkEntry { .. }
                | Row::Chain { .. }
                | Row::Text {
                    slot: Slot::Text(_),
                    ..
                },
                Row::WorkEntry { .. }
                | Row::Chain { .. }
                | Row::Text {
                    slot: Slot::Text(_),
                    ..
                },
            ) if run == previous_run && !row.is_bubble() && !previous.is_bubble() => 8.0,
            (
                Row::Work { .. } | Row::WorkHeader(_),
                Row::Text {
                    slot: Slot::Prose, ..
                },
            ) => REPLY_SEAM,
            (Row::Work { .. } | Row::WorkHeader(_), Row::Status(_)) => STATUS_AFTER_WORK,
            (_, Row::Status(_)) => STATUS_GAP,
            (
                _,
                Row::Text {
                    slot: Slot::Text(TextSection::User),
                    ..
                },
            ) if run.is_some() && run == previous_run => BLOCK_GAP,
            (
                _,
                Row::Text {
                    slot: Slot::Text(TextSection::User),
                    ..
                },
            ) => TURN_GAP,
            (
                Row::Text {
                    slot: Slot::Text(TextSection::User),
                    ..
                },
                _,
            ) => BLOCK_GAP,
            _ if run.is_some() && previous_run.is_some() && run != previous_run => TURN_GAP,
            _ => BLOCK_GAP,
        }
    }
}

fn version(
    view: &ThreadView,
    row: &Row,
    children: &HashMap<ItemId, Vec<&Item>>,
    runs: &BTreeMap<RunId, RunSummary>,
) -> u64 {
    let mut hasher = DefaultHasher::new();
    row.hash(&mut hasher);
    row.run().and_then(|run| runs.get(run)).hash(&mut hasher);
    let mut stack: Vec<&ItemId> = match row {
        Row::Work { .. } | Row::WorkHeader(_) => Vec::new(),
        Row::Chain { ids, .. } => ids.iter().collect(),
        Row::Status(run) => {
            runs.get(run)
                .and_then(|summary| summary.doing.as_ref())
                .hash(&mut hasher);
            view.live
                .get(&LiveTarget::Reasoning {
                    run_id: run.clone(),
                })
                .map(|live| std::sync::Arc::as_ptr(&live.text))
                .hash(&mut hasher);
            view.live
                .get(&LiveTarget::Status {
                    run_id: run.clone(),
                })
                .map(|live| std::sync::Arc::as_ptr(&live.text))
                .hash(&mut hasher);
            Vec::new()
        }
        Row::AgentResult(id) | Row::AgentStatus(id, _) => {
            view.item(id).map(|item| item.seq).hash(&mut hasher);
            Vec::new()
        }
        Row::Projected { .. }
        | Row::WorkEntry { .. }
        | Row::Text { .. }
        | Row::Prompt(_)
        | Row::Compaction(_)
        | Row::Failure(..)
        | Row::Notice(..)
        | Row::Image(_)
        | Row::Unread => row.anchor().into_iter().collect(),
    };
    while let Some(id) = stack.pop() {
        if let Some(item) = view.item(id) {
            item.seq.hash(&mut hasher);
        }
        view.ui.get(id).hash(&mut hasher);
        view.answer_state(id).hash(&mut hasher);
        for target in [
            LiveTarget::Text {
                item_id: id.clone(),
            },
            LiveTarget::Shell {
                item_id: id.clone(),
            },
            LiveTarget::Progress {
                item_id: id.clone(),
            },
        ] {
            view.live
                .get(&target)
                .map(|live| std::sync::Arc::as_ptr(&live.text))
                .hash(&mut hasher);
        }
        if !matches!(
            row,
            Row::Chain { .. }
                | Row::WorkEntry { .. }
                | Row::Text {
                    slot: Slot::Text(_),
                    ..
                }
        ) && let Some(nested) = children.get(id)
        {
            stack.extend(nested.iter().map(|item| &item.id));
        }
    }
    hasher.finish()
}

#[cfg(test)]
#[path = "../../tests/conversation/fold.rs"]
mod tests;
