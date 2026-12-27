use super::tools::{questions, todo_steps, tool_kind, validate_input};
use crate::{EngineEvent, LiveKind, Outcome, Retry};
use artisan_api::{
    Answer, Approval, ApprovalRequest, Decision, ErrorKind, ItemId, ItemKind, MessageDirection,
    NoticeKind, Output, Phase, Status, Timestamp, ToolKind, Usage,
};
use serde::Deserialize as _;
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet, VecDeque};

#[derive(serde::Deserialize)]
struct IndexedBlock {
    index: u64,
}

const TITLE_REQUEST_ID: &str = "artisan-title";

#[derive(Debug, thiserror::Error)]
pub enum DecodeError {
    #[error("decode Claude protocol JSON")]
    Json(#[source] serde_json::Error),
    #[error("a Claude protocol frame must be an object")]
    NotObject,
    #[error("a Claude protocol frame is missing its type")]
    NoType,
    #[error("a Claude assistant frame is missing its message id")]
    NoMessageId,
    #[error("read Claude's background task snapshot")]
    Background(#[source] serde_json::Error),
    #[error("read Claude's refusal fallback")]
    Fallback(#[source] serde_json::Error),
    #[error("read the MCP servers Claude reports")]
    McpServers(#[source] serde_json::Error),
    #[error("read the progress Claude reports for workflow {tool}")]
    WorkflowProgress {
        tool: String,
        #[source]
        source: serde_json::Error,
    },
}

#[derive(serde::Deserialize)]
struct RefusalFallback {
    original_model: String,
    fallback_model: String,
    api_refusal_category: Option<String>,
    api_refusal_explanation: Option<String>,
}

impl RefusalFallback {
    fn notice(&self) -> ItemKind {
        let (kind, text) = crate::safety::rerouted(
            &self.original_model,
            &self.fallback_model,
            self.api_refusal_category.as_deref().unwrap_or_default(),
            self.api_refusal_explanation.as_deref(),
        );
        ItemKind::Notice {
            kind,
            text: text.into(),
        }
    }
}

#[derive(serde::Deserialize)]
struct BackgroundSnapshot {
    tasks: Vec<BackgroundTask>,
}

#[derive(serde::Deserialize)]
struct BackgroundTask {
    #[serde(default)]
    ambient: bool,
    parent_task_id: Option<String>,
}

#[derive(Debug, Default)]
enum MainTurn {
    #[default]
    Idle,
    Active {
        refusal: Refusal,
    },
}

#[derive(Debug, Default)]
enum Refusal {
    #[default]
    None,
    Declined {
        policy: crate::safety::Policy,
        reason: Option<String>,
    },
    Rerouting {
        key: String,
        fallback: String,
    },
    Rerouted,
}

#[derive(Debug, Default)]
enum Title {
    #[default]
    None,
    Requested,
    Given,
}

#[derive(Debug, Default)]
enum TurnResult {
    #[default]
    Awaited,
    Arrived(Outcome),
    Seen(Outcome),
}

#[derive(Debug, Default)]
pub(crate) struct ClaudeDecoder {
    interrupted_tools: HashSet<String>,
    reasoning_summary: crate::reasoning::Summary,
    session: Option<String>,
    model: Option<String>,
    streamed: HashSet<String>,
    current: Option<String>,
    messages: HashMap<String, Message>,
    tools: HashMap<String, Tool>,
    retired: crate::retained::Retired,
    pending: HashMap<String, Pending>,
    replies: Vec<Value>,
    replays: VecDeque<Replay>,
    title: Title,
    usage: Usage,
    session_cost_usd: f64,
    limit_reached: Option<LimitReached>,
    result: TurnResult,
    signed_out: bool,
    turn: MainTurn,
    background: usize,
    waiting_agents: HashSet<String>,
    agent_tasks: HashMap<String, String>,
    task_tools: HashMap<String, String>,
    compacting: Option<String>,
    counter: u32,
    said_since_work: Vec<Said>,
    worked_this_turn: bool,
}

#[derive(Debug)]
struct Replay {
    steer: Option<ItemId>,
    blocks: usize,
}

fn content_blocks(content: &Value) -> usize {
    content.as_array().map_or(1, Vec::len).max(1)
}

#[derive(Debug, Default)]
struct Message {
    parent: Option<String>,
    blocks: u64,
    texts: Vec<(String, String)>,
    worked: bool,
}

#[derive(Debug)]
struct Said {
    key: String,
    text: String,
    phase: Phase,
    after_idle_turn: bool,
}

impl Said {
    fn is_reply(&self) -> bool {
        self.phase == Phase::Final
    }

    fn is_passing_note(&self) -> bool {
        self.is_reply() && !self.text.trim().contains('\n')
    }

    fn folded(self) -> EngineEvent {
        assistant_text(self.key, None, self.text, Phase::Commentary)
    }
}

#[derive(Debug)]
struct Tool {
    key: String,
    parent: Option<String>,
    kind: ItemKind,
    status: Status,
    background: bool,
}

impl Tool {
    const fn holds_the_turn(&self) -> bool {
        matches!(self.status, Status::Running)
            && !self.background
            && self.parent.is_none()
            && matches!(self.kind, ItemKind::Tool { .. } | ItemKind::Agent { .. })
    }
}

#[derive(Debug)]
struct Pending {
    request_id: String,
    input: Value,
    suggestions: Vec<Value>,
    asks_on: AsksOn,
}

struct Ask {
    request_id: String,
    input: Value,
    suggestions: Vec<Value>,
    reason: Option<String>,
    options: Vec<Decision>,
}

impl Ask {
    fn of(request: &Value, request_id: &str, input: Value) -> Self {
        let suggestions = request["permission_suggestions"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let mut options = vec![Decision::AllowOnce];
        if suggestions
            .iter()
            .any(|rule| str_at(rule, "type") == Some("addRules"))
        {
            options.push(Decision::AllowAlways);
        }
        options.push(Decision::DenyOnce);
        Self {
            request_id: request_id.to_owned(),
            input,
            suggestions,
            reason: str_at(request, "decision_reason")
                .or_else(|| str_at(request, "title"))
                .or_else(|| str_at(request, "description"))
                .map(str::to_owned),
            options,
        }
    }

    fn pending(self, asks_on: AsksOn) -> Pending {
        Pending {
            request_id: self.request_id,
            input: self.input,
            suggestions: self.suggestions,
            asks_on,
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum AsksOn {
    Operation,
    Gate,
}

fn goal_notice(message: &Value, parent: Option<String>) -> Option<EngineEvent> {
    let text = message["content"]
        .as_array()
        .into_iter()
        .flatten()
        .find_map(|block| str_at(block, "text"))
        .or_else(|| str_at(message, "content"))
        .unwrap_or_default()
        .trim();
    let (state, objective) = [("Goal set:", "active"), ("Goal cleared:", "cleared")]
        .into_iter()
        .find_map(|(prefix, state)| Some((state, text.strip_prefix(prefix)?.trim())))?;
    let key = parent
        .as_ref()
        .map_or_else(|| "goal".to_owned(), |parent| format!("goal:{parent}"));
    Some(EngineEvent::Item {
        key,
        parent,
        status: Status::Done,
        kind: ItemKind::Notice {
            kind: NoticeKind::Goal {
                state: state.to_owned(),
            },
            text: objective.into(),
        },
    })
}

impl ClaudeDecoder {
    pub(super) async fn resume(path: &std::path::Path, session: &str) -> Self {
        let session_cost_usd = match super::cost::previous(path, session).await {
            Ok(Some(amount)) => amount,
            Ok(None) => 0.0,
            Err(error) => {
                tracing::warn!(session, error = %diagnostics::chain(&error), "using Claude's full reported cost after resume");
                0.0
            }
        };
        Self {
            session_cost_usd,
            ..Self::default()
        }
    }

    pub(crate) fn feed(&mut self, line: &str) -> Result<Vec<EngineEvent>, DecodeError> {
        let frame: Value = serde_json::from_str(line).map_err(DecodeError::Json)?;
        if !frame.is_object() {
            return Err(DecodeError::NotObject);
        }
        if !frame["type"].is_string() {
            return Err(DecodeError::NoType);
        }
        if str_at(&frame, "type") == Some("assistant")
            && str_at(&frame["message"], "id")
                .or_else(|| str_at(&frame, "uuid"))
                .is_none_or(str::is_empty)
        {
            return Err(DecodeError::NoMessageId);
        }
        let events = self.feed_raw(&frame)?;
        let events = self.reasoning_summary.normalize(events, true);
        let events = crate::retained::settle(self, events);
        self.retire_settled();
        Ok(events)
    }

    fn feed_raw(&mut self, frame: &Value) -> Result<Vec<EngineEvent>, DecodeError> {
        let mut out = Vec::new();
        let parent = str_at(frame, "parent_tool_use_id").map(str::to_owned);
        if parent.is_none()
            && matches!(
                str_at(frame, "type"),
                Some("assistant" | "user" | "stream_event")
            )
            && matches!(self.turn, MainTurn::Idle)
        {
            self.turn = MainTurn::Active {
                refusal: Refusal::None,
            };
        }
        match str_at(frame, "type").unwrap_or_default() {
            "system" => self.system(frame, &mut out)?,
            "stream_event" if parent.is_none() => self.stream_event(&frame["event"], &mut out),
            "assistant" => self.assistant(frame, parent, &mut out),
            "user" => self.user(frame, parent, &mut out),
            "result" => self.result(frame, &mut out),
            "control_request" => self.control_request(frame, &mut out),
            "control_response" => self.control_response(frame, &mut out),
            "rate_limit_event" => self.rate_limit(&frame["rate_limit_info"]),
            _ => tracing::debug!(
                kind = frame["type"].as_str(),
                "ignored unsupported Claude frame"
            ),
        }
        Ok(out)
    }

    pub(crate) fn answer(&mut self, key: &str, answer: &Answer) -> Vec<EngineEvent> {
        let events = self.answer_raw(key, answer);
        let events = crate::retained::settle(self, events);
        self.retire_settled();
        events
    }

    fn retire_settled(&mut self) {
        let settled: Vec<String> = self
            .tools
            .iter()
            .filter(|(id, tool)| {
                tool.status.is_terminal()
                    && !tool.background
                    && !matches!(tool.kind, ItemKind::Agent { .. })
                    && !self.pending.contains_key(*id)
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in settled {
            self.tools.remove(&id);
            self.retired.insert(id);
        }
    }

    fn known_tool(&self, id: &str) -> bool {
        self.tools.contains_key(id) || self.retired.contains(id)
    }

    fn answer_raw(&mut self, key: &str, answer: &Answer) -> Vec<EngineEvent> {
        let native = if let Answer::Question { answers } = answer {
            let Some(tool) = self.tools.get(key) else {
                return Vec::new();
            };
            let ItemKind::Question { questions, .. } = &tool.kind else {
                return Vec::new();
            };
            match crate::question::native_collection_answers(questions, answers) {
                Ok(native) => native,
                Err(message) => return vec![crate::question::invalid_answer(key, message)],
            }
        } else {
            Vec::new()
        };
        let (Some(pending), Some(tool)) = (self.pending.remove(key), self.tools.get_mut(key))
        else {
            tracing::debug!(key, "answer for an item Claude is not waiting on");
            return Vec::new();
        };
        let deny = |message: &str, interrupt: bool| json!({ "behavior": "deny", "message": message, "interrupt": interrupt });
        let (response, status) = match (answer, &mut tool.kind) {
            (
                Answer::Question { answers },
                ItemKind::Question {
                    questions,
                    answers: given,
                    ..
                },
            ) => {
                let map = answer_map(questions, &native);
                *given = Some(answers.clone().into());
                if map.is_empty() {
                    (
                        deny("The user skipped the question.", false),
                        Status::Declined,
                    )
                } else {
                    let mut input = pending.input;
                    if let Value::Object(fields) = &mut input {
                        fields.insert("answers".to_owned(), Value::Object(map));
                    }
                    (
                        json!({ "behavior": "allow", "updatedInput": input }),
                        Status::Running,
                    )
                }
            }
            (Answer::Approval { decision }, kind) => {
                if let ItemKind::Tool {
                    approval: Some(approval),
                    ..
                }
                | ItemKind::Plan {
                    approval: Some(approval),
                    ..
                } = kind
                {
                    approval.decision = Some(*decision);
                }
                match decision {
                    Decision::AllowOnce | Decision::AllowAlways => {
                        let allowed = match pending.asks_on {
                            AsksOn::Operation => Status::Running,
                            AsksOn::Gate => Status::Done,
                        };
                        let mut allow =
                            json!({ "behavior": "allow", "updatedInput": pending.input });
                        if *decision == Decision::AllowAlways {
                            let rules: Vec<Value> = pending
                                .suggestions
                                .iter()
                                .filter(|rule| str_at(rule, "type") == Some("addRules"))
                                .map(|rule| {
                                    let mut rule = rule.clone();
                                    rule["destination"] = json!("session");
                                    rule
                                })
                                .collect();
                            allow["updatedPermissions"] = Value::Array(rules);
                        }
                        (allow, allowed)
                    }
                    Decision::DenyOnce | Decision::DenyAlways => (
                        deny("The user denied this request.", false),
                        Status::Declined,
                    ),
                    Decision::Cancelled => (deny("The user cancelled.", true), Status::Cancelled),
                }
            }
            (Answer::Question { .. }, _) => (
                deny("The user denied this request.", false),
                Status::Declined,
            ),
        };
        self.replies.push(json!({
            "type": "control_response",
            "response": { "subtype": "success", "request_id": pending.request_id, "response": response },
        }));
        tool.status = status;
        vec![tool.event()]
    }

    pub(crate) fn take_replies(&mut self) -> Vec<Value> {
        std::mem::take(&mut self.replies)
    }

    pub(crate) fn expect_replay(&mut self, steer: Option<ItemId>, line: &Value) {
        self.replays.push_back(Replay {
            steer,
            blocks: content_blocks(&line["message"]["content"]),
        });
    }

    fn replayed(&mut self, frame: &Value, out: &mut Vec<EngineEvent>) {
        let mut uncovered = content_blocks(&frame["message"]["content"]);
        while let Some(replay) = self.replays.pop_front() {
            uncovered = uncovered.saturating_sub(replay.blocks);
            if let Some(id) = replay.steer {
                out.push(EngineEvent::InputAccepted { id });
            }
            if self
                .replays
                .front()
                .is_none_or(|next| next.blocks > uncovered)
            {
                break;
            }
        }
    }

    pub(crate) fn title_request(&mut self, text: &str) -> Value {
        self.title = Title::Requested;
        json!({
            "type": "control_request",
            "request_id": TITLE_REQUEST_ID,
            "request": { "subtype": "generate_session_title", "description": text, "persist": true },
        })
    }

    #[must_use]
    pub(crate) fn steering(&self) -> bool {
        !self.replays.is_empty()
    }

    #[must_use]
    pub(crate) const fn titling(&self) -> bool {
        matches!(self.title, Title::Requested)
    }

    #[must_use]
    pub(crate) const fn result_arrived(&self) -> bool {
        matches!(self.result, TurnResult::Arrived(_))
    }

    #[must_use]
    pub(crate) fn live_keys(&self) -> Vec<String> {
        let mut keys: Vec<String> = self
            .tools
            .values()
            .filter(|tool| !tool.status.is_terminal())
            .map(|tool| tool.key.clone())
            .collect();
        keys.sort();
        keys
    }

    #[must_use]
    pub(crate) const fn background_running(&self) -> bool {
        self.background > 0
    }

    #[must_use]
    pub(crate) fn background_summary(&self) -> String {
        format!(
            "{} background task(s); agents waiting on their own work: {:?}",
            self.background, self.waiting_agents
        )
    }

    #[must_use]
    pub(crate) const fn in_turn(&self) -> bool {
        matches!(self.turn, MainTurn::Active { .. })
    }

    fn uninterrupted_holders(&self) -> impl Iterator<Item = &String> {
        self.tools
            .iter()
            .filter(|(id, tool)| tool.holds_the_turn() && !self.interrupted_tools.contains(*id))
            .map(|(id, _)| id)
    }

    pub(crate) fn tool_interrupt(&self) -> Option<Value> {
        self.uninterrupted_holders().next().map(|_| {
            json!({
                "type": "control_request",
                "request_id": "artisan-tool-interrupt",
                "request": { "subtype": "interrupt" },
            })
        })
    }

    pub(crate) fn interrupt_sent(&mut self) {
        let holders: Vec<String> = self.uninterrupted_holders().cloned().collect();
        self.interrupted_tools.extend(holders);
    }

    pub(crate) fn take_result_seen(&mut self) -> bool {
        match std::mem::take(&mut self.result) {
            TurnResult::Arrived(outcome) => {
                self.result = TurnResult::Seen(outcome);
                true
            }
            kept @ (TurnResult::Awaited | TurnResult::Seen(_)) => {
                self.result = kept;
                false
            }
        }
    }

    #[must_use]
    pub(crate) fn session(&self) -> Option<&str> {
        self.session.as_deref()
    }

    pub(crate) const fn finish_title(&mut self) {
        if matches!(self.title, Title::Requested) {
            self.title = Title::None;
        }
    }

    #[must_use]
    pub(crate) const fn titled(&self) -> bool {
        matches!(self.title, Title::Given)
    }

    pub(crate) fn take_outcome(&mut self) -> Option<Outcome> {
        match std::mem::take(&mut self.result) {
            TurnResult::Arrived(outcome) | TurnResult::Seen(outcome) => Some(outcome),
            TurnResult::Awaited => None,
        }
    }

    #[must_use]
    pub(crate) fn succeeded(&self) -> Self {
        Self {
            session_cost_usd: self.session_cost_usd,
            counter: self.counter,
            ..Self::default()
        }
    }

    pub(crate) fn start_next_run(&mut self) {
        self.said_since_work.clear();
        self.usage = Usage {
            context_used: self.usage.context_used,
            context_window: self.usage.context_window,
            ..Usage::default()
        };
    }

    pub(crate) fn start_compaction(&mut self) -> Option<EngineEvent> {
        if self.compacting.is_some() {
            return None;
        }
        let key = self.next_key("compaction");
        self.compacting = Some(key.clone());
        Some(compaction(
            &key,
            Status::Running,
            self.usage.context_used,
            None,
        ))
    }

    pub(crate) fn finish(&mut self) -> Vec<EngineEvent> {
        let mut out = Vec::new();
        self.settle_open_texts(Status::Cancelled, &mut out);
        let mut open: Vec<&mut Tool> = self
            .tools
            .values_mut()
            .filter(|tool| !tool.status.is_terminal())
            .collect();
        open.sort_by(|left, right| left.key.cmp(&right.key));
        for tool in open {
            tool.status = Status::Cancelled;
            out.push(EngineEvent::Status {
                key: tool.key.clone(),
                status: Status::Cancelled,
            });
        }
        if let Some(key) = self.compacting.take() {
            out.push(EngineEvent::Status {
                key,
                status: Status::Cancelled,
            });
        }
        self.pending.clear();
        self.replays.clear();
        self.finish_title();
        self.current = None;
        out
    }

    fn system(&mut self, frame: &Value, out: &mut Vec<EngineEvent>) -> Result<(), DecodeError> {
        match str_at(frame, "subtype").unwrap_or_default() {
            "init" => {
                if let Some(id) = str_at(frame, "session_id")
                    && self.session.as_deref() != Some(id)
                {
                    self.session = Some(id.to_owned());
                    out.push(EngineEvent::Session { id: id.to_owned() });
                }
                if let Some(model) = str_at(frame, "model")
                    && self.model.as_deref() != Some(model)
                {
                    self.model = Some(model.to_owned());
                    out.push(EngineEvent::Model {
                        id: model.to_owned(),
                    });
                }
                out.push(EngineEvent::McpServers(super::mcp::issues(frame)?));
            }
            "background_tasks_changed" => {
                let snapshot =
                    BackgroundSnapshot::deserialize(frame).map_err(DecodeError::Background)?;
                self.background = snapshot.tasks.iter().filter(|task| !task.ambient).count();
                self.waiting_agents = snapshot
                    .tasks
                    .into_iter()
                    .filter_map(|task| task.parent_task_id)
                    .collect();
            }
            "status" if str_at(frame, "status") == Some("compacting") => {
                if self.compacting.is_none() {
                    let key = self.next_key("compaction");
                    out.push(compaction(&key, Status::Running, None, None));
                    self.compacting = Some(key);
                }
            }
            "status" => {
                let result = str_at(frame, "compact_result");
                if result.is_some_and(|result| result != "success")
                    && let Some(key) = self.compacting.take()
                {
                    out.push(compaction(&key, Status::Failed, None, None));
                }
            }
            "compact_boundary" => {
                let metadata = &frame["compact_metadata"];
                let key = self
                    .compacting
                    .take()
                    .unwrap_or_else(|| self.next_key("compaction"));
                out.push(compaction(
                    &key,
                    Status::Done,
                    metadata["pre_tokens"].as_u64(),
                    metadata["post_tokens"].as_u64(),
                ));
            }
            "api_retry" => {
                let attempt = frame["attempt"].as_u64().unwrap_or(1);
                out.push(EngineEvent::Live {
                    target: LiveKind::Status,
                    text: format!("Retrying (attempt {attempt})"),
                    append: false,
                });
            }
            "informational" => {
                if let MainTurn::Active {
                    refusal: Refusal::Declined { .. },
                } = self.turn
                    && let Some(text) = str_at(frame, "content")
                {
                    out.push(EngineEvent::Live {
                        target: LiveKind::Status,
                        text: text.to_owned(),
                        append: false,
                    });
                }
            }
            "model_refusal_fallback" => {
                let fallback =
                    RefusalFallback::deserialize(frame).map_err(DecodeError::Fallback)?;
                self.reroute(&fallback, out);
            }
            "task_started" | "task_updated" | "task_progress" | "task_notification" => {
                self.task(frame, out)?;
            }
            _ => {}
        }
        Ok(())
    }

    fn task(&mut self, frame: &Value, out: &mut Vec<EngineEvent>) -> Result<(), DecodeError> {
        match str_at(frame, "subtype") {
            Some("task_started") => self.task_started(frame, out),
            Some("task_updated") if frame["patch"]["is_backgrounded"].as_bool() == Some(true) => {
                if let Some(tool) = str_at(frame, "task_id")
                    .and_then(|task| self.task_tools.get(task))
                    .cloned()
                {
                    self.backgrounded(&tool, out);
                }
            }
            Some("task_progress") => out.extend(self.workflow_progress(frame)?),
            Some("task_notification") => {
                let progressed = self.workflow_progress(frame)?;
                let before = out.len();
                self.task_notification(frame, out);
                if out.len() == before {
                    out.extend(progressed);
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn task_started(&mut self, frame: &Value, out: &mut Vec<EngineEvent>) {
        if let Some(tool) = str_at(frame, "tool_use_id") {
            if let Some(task) = str_at(frame, "task_id") {
                self.task_tools.insert(task.to_owned(), tool.to_owned());
                if str_at(frame, "task_type") == Some("local_agent") {
                    self.agent_tasks.insert(task.to_owned(), tool.to_owned());
                    self.local_agent_started(tool, task, frame, out);
                }
            }
            if frame["is_backgrounded"].as_bool() == Some(true) {
                self.backgrounded(tool, out);
            }
        }
    }

    fn local_agent_started(
        &mut self,
        tool: &str,
        task: &str,
        frame: &Value,
        out: &mut Vec<EngineEvent>,
    ) {
        let agent = |background| ItemKind::Agent {
            engine: None,
            thread: None,
            machine: None,
            name: str_at(frame, "subagent_type").map(str::to_owned),
            description: str_at(frame, "description").unwrap_or("").into(),
            prompt: str_at(frame, "prompt").map(Into::into),
            agent_id: Some(task.to_owned()),
            context_used: None,
            model: None,
            background,
            result: None,
            label: None,
        };
        if let Some(known) = self.tools.get_mut(tool) {
            if let ItemKind::Agent {
                agent_id: slot @ None,
                ..
            } = &mut known.kind
            {
                *slot = Some(task.to_owned());
                out.push(known.event());
            } else if let ItemKind::Tool {
                tool:
                    ToolKind::AgentMessage {
                        direction: MessageDirection::Sent,
                        ..
                    },
                ..
            } = &known.kind
            {
                known.background |= frame["is_backgrounded"].as_bool() == Some(true);
                known.kind = agent(known.background);
                known.status = Status::Running;
                out.push(known.event());
            }
        } else {
            let agent = Tool {
                key: tool.to_owned(),
                parent: None,
                kind: agent(true),
                status: Status::Running,
                background: true,
            };
            out.push(agent.event());
            self.tools.insert(agent.key.clone(), agent);
        }
    }

    fn backgrounded(&mut self, tool: &str, out: &mut Vec<EngineEvent>) {
        if let Some(tool) = self.tools.get_mut(tool)
            && !tool.background
        {
            tool.background = true;
            if let ItemKind::Agent { background, .. }
            | ItemKind::Tool {
                tool: ToolKind::Shell { background, .. },
                ..
            } = &mut tool.kind
            {
                *background = true;
            }
            out.push(tool.event());
        }
    }

    fn workflow_progress(&mut self, frame: &Value) -> Result<Option<EngineEvent>, DecodeError> {
        let Some(entries) = frame
            .get("workflow_progress")
            .filter(|entries| entries.is_array())
        else {
            return Ok(None);
        };
        let Some((id, tool)) = str_at(frame, "tool_use_id")
            .and_then(|id| self.tools.get_mut(id).map(|tool| (id, tool)))
        else {
            return Ok(None);
        };
        let ItemKind::Tool {
            tool: ToolKind::Workflow { progress, .. },
            ..
        } = &mut tool.kind
        else {
            return Ok(None);
        };
        let next =
            super::workflow::progress(entries).map_err(|source| DecodeError::WorkflowProgress {
                tool: id.to_owned(),
                source,
            })?;
        if progress.as_ref() == Some(&next) {
            return Ok(None);
        }
        *progress = Some(next);
        Ok(Some(tool.event()))
    }

    fn task_notification(&mut self, frame: &Value, out: &mut Vec<EngineEvent>) {
        if str_at(frame, "task_id").is_some_and(|task| {
            self.agent_tasks.contains_key(task) && self.waiting_agents.contains(task)
        }) {
            return;
        }
        let Some(tool) = str_at(frame, "tool_use_id").and_then(|id| self.tools.get_mut(id)) else {
            return;
        };
        if !tool.background {
            return;
        }
        let status = match str_at(frame, "status") {
            Some("completed") => Status::Done,
            Some("failed") => Status::Failed,
            _ => Status::Cancelled,
        };
        match &mut tool.kind {
            ItemKind::Agent { result, .. } => {
                let summary = str_at(frame, "summary").filter(|_| status == Status::Done);
                if let Some(summary) = summary {
                    *result = Some(summary.into());
                } else if tool.status.is_terminal() {
                    return;
                }
            }
            _ if tool.status.is_terminal() => return,
            ItemKind::UserMessage { .. }
            | ItemKind::AssistantMessage { .. }
            | ItemKind::Tool { .. }
            | ItemKind::Question { .. }
            | ItemKind::Plan { .. }
            | ItemKind::Image { .. }
            | ItemKind::Compaction { .. }
            | ItemKind::Notice { .. }
            | ItemKind::Error { .. } => {}
        }
        tool.status = status;
        out.push(tool.event());
    }

    fn agent_context(&mut self, parent: &str, message: &Value, out: &mut Vec<EngineEvent>) {
        let usage = &message["usage"];
        let Some(input) = usage["input_tokens"].as_u64() else {
            return;
        };
        let used = input
            + usage["cache_creation_input_tokens"]
                .as_u64()
                .unwrap_or_default()
            + usage["cache_read_input_tokens"]
                .as_u64()
                .unwrap_or_default();
        let Some(tool) = self.tools.get_mut(parent) else {
            return;
        };
        if let ItemKind::Agent {
            context_used,
            model,
            ..
        } = &mut tool.kind
        {
            let seen = str_at(message, "model").map(str::to_owned);
            if *context_used == Some(used) && (seen.is_none() || *model == seen) {
                return;
            }
            *context_used = Some(used);
            if seen.is_some() {
                *model = seen;
            }
            out.push(tool.event());
        }
    }

    fn block_start(&self, event: &Value, out: &mut Vec<EngineEvent>) {
        let Some(id) = self.current.clone() else {
            return;
        };
        let Ok(IndexedBlock { index }) = <IndexedBlock as serde::Deserialize>::deserialize(event)
        else {
            tracing::warn!(session = ?self.session, message = %id, "Claude content block omitted a valid index");
            return;
        };
        match str_at(&event["content_block"], "type") {
            Some("text") => out.push(EngineEvent::Item {
                key: format!("{id}:{index}"),
                parent: None,
                status: Status::Running,
                kind: ItemKind::AssistantMessage {
                    text: (String::new()).into(),
                    phase: Phase::Commentary,
                },
            }),
            Some("thinking") => out.push(EngineEvent::Live {
                target: LiveKind::Reasoning,
                text: String::new(),
                append: false,
            }),
            _ => {}
        }
    }

    fn block_delta(&self, event: &Value, out: &mut Vec<EngineEvent>) {
        let Some(id) = self.current.as_deref() else {
            return;
        };
        let Ok(IndexedBlock { index }) = <IndexedBlock as serde::Deserialize>::deserialize(event)
        else {
            tracing::warn!(session = ?self.session, message = %id, "Claude content delta omitted a valid index");
            return;
        };
        let delta = &event["delta"];
        let (target, text) = match str_at(delta, "type") {
            Some("text_delta") => (
                LiveKind::Text {
                    key: format!("{id}:{index}"),
                },
                str_at(delta, "text"),
            ),
            Some("thinking_delta") => (LiveKind::Reasoning, str_at(delta, "thinking")),
            _ => return,
        };
        if let Some(text) = text.filter(|text| !text.is_empty()) {
            out.push(EngineEvent::Live {
                target,
                text: text.to_owned(),
                append: true,
            });
        }
    }

    fn stream_event(&mut self, event: &Value, out: &mut Vec<EngineEvent>) {
        match str_at(event, "type").unwrap_or_default() {
            "message_start" => {
                if let Some(id) = str_at(&event["message"], "id") {
                    self.streamed.insert(id.to_owned());
                    self.current = Some(id.to_owned());
                }
                if let Some(ttl) = cache_ttl_seconds(&event["message"]["usage"]) {
                    self.usage.cache_ttl_seconds = Some(ttl);
                }
                if let MainTurn::Active { refusal } = &mut self.turn
                    && let Refusal::Rerouting { fallback, .. } = refusal
                    && str_at(&event["message"], "model") == Some(fallback.as_str())
                {
                    *refusal = Refusal::Rerouted;
                }
            }
            "content_block_start" => self.block_start(event, out),
            "content_block_delta" => self.block_delta(event, out),
            "message_delta" => {
                let Some(id) = self.current.clone() else {
                    return;
                };
                let stop = str_at(&event["delta"], "stop_reason");
                self.settle_message(&id, stop == Some("end_turn"), out);
                if stop == Some("refusal") {
                    self.declined(&event["delta"]["stop_details"]);
                } else if stop.is_some()
                    && let MainTurn::Active { refusal } = &mut self.turn
                    && matches!(refusal, Refusal::Declined { .. })
                {
                    *refusal = Refusal::None;
                }
                let usage = &event["usage"];
                if let Some(input) = usage["input_tokens"].as_u64() {
                    self.usage.context_used = Some(
                        input
                            + usage["cache_creation_input_tokens"]
                                .as_u64()
                                .unwrap_or_default()
                            + usage["cache_read_input_tokens"]
                                .as_u64()
                                .unwrap_or_default(),
                    );
                    out.push(EngineEvent::Usage(self.usage.clone()));
                }
            }
            _ => {}
        }
    }

    fn declined(&mut self, details: &Value) {
        if let MainTurn::Active {
            refusal: Refusal::Rerouting { .. },
        } = self.turn
        {
            return;
        }
        self.turn = MainTurn::Active {
            refusal: Refusal::Declined {
                policy: match str_at(details, "category") {
                    Some("cyber") => crate::safety::Policy::Cyber,
                    Some(_) | None => crate::safety::Policy::Other,
                },
                reason: str_at(details, "explanation").map(str::to_owned),
            },
        };
    }

    fn reroute(&mut self, fallback: &RefusalFallback, out: &mut Vec<EngineEvent>) {
        let key = match &self.turn {
            MainTurn::Active {
                refusal: Refusal::Rerouting { key, .. },
            } => key.clone(),
            MainTurn::Idle
            | MainTurn::Active {
                refusal: Refusal::None | Refusal::Declined { .. } | Refusal::Rerouted,
            } => self.next_key("reroute"),
        };
        out.push(EngineEvent::Item {
            key: key.clone(),
            parent: None,
            status: Status::Done,
            kind: fallback.notice(),
        });
        self.turn = MainTurn::Active {
            refusal: Refusal::Rerouting {
                key,
                fallback: fallback.fallback_model.clone(),
            },
        };
    }

    fn assistant(&mut self, frame: &Value, parent: Option<String>, out: &mut Vec<EngineEvent>) {
        let message = &frame["message"];
        if frame["local_command_run"]["command"] == "goal" {
            out.extend(goal_notice(message, parent));
            return;
        }
        let Some(id) = str_at(message, "id")
            .or_else(|| str_at(frame, "uuid"))
            .map(str::to_owned)
        else {
            return;
        };
        if parent.is_none() && str_at(frame, "error") == Some("authentication_failed") {
            self.signed_out = true;
            return;
        }
        let streamed = self.streamed.contains(&id);
        if let Some(parent) = &parent {
            self.agent_context(parent, message, out);
        } else if let Some(ttl) = cache_ttl_seconds(&message["usage"]) {
            self.usage.cache_ttl_seconds = Some(ttl);
        }
        for block in message["content"].as_array().into_iter().flatten() {
            let entry = self.messages.entry(id.clone()).or_insert_with(|| Message {
                parent: parent.clone(),
                ..Message::default()
            });
            let index = entry.blocks;
            entry.blocks += 1;
            match str_at(block, "type") {
                Some("text") => {
                    let text = str_at(block, "text").unwrap_or_default();
                    if text.trim().is_empty() {
                        continue;
                    }
                    let key = format!("{id}:{index}");
                    entry.texts.push((key.clone(), text.to_owned()));
                    if !streamed {
                        out.push(EngineEvent::Item {
                            key: key.clone(),
                            parent: parent.clone(),
                            status: Status::Running,
                            kind: ItemKind::AssistantMessage {
                                text: (String::new()).into(),
                                phase: Phase::Commentary,
                            },
                        });
                    }
                    out.push(EngineEvent::Live {
                        target: LiveKind::Text { key },
                        text: text.to_owned(),
                        append: false,
                    });
                }
                Some("thinking") if !streamed && parent.is_none() => {
                    if let Some(text) = str_at(block, "thinking").filter(|text| !text.is_empty()) {
                        out.push(EngineEvent::Live {
                            target: LiveKind::Reasoning,
                            text: text.to_owned(),
                            append: false,
                        });
                    }
                }
                Some("tool_use") => {
                    let (Some(tool_id), Some(name)) = (str_at(block, "id"), str_at(block, "name"))
                    else {
                        continue;
                    };
                    self.tool_use(tool_id, name, &block["input"], parent.clone(), out);
                    if parent.is_none() && !is_bookkeeping(name) {
                        self.work_began(&id, out);
                    }
                }
                _ => {}
            }
        }
        if !streamed {
            self.settle_message(&id, str_at(message, "stop_reason") == Some("end_turn"), out);
        }
    }

    fn tool_use(
        &mut self,
        id: &str,
        name: &str,
        input: &Value,
        parent: Option<String>,
        out: &mut Vec<EngineEvent>,
    ) {
        if self.known_tool(id) {
            return;
        }
        if let Err(message) = validate_input(name, input) {
            out.push(error_item(
                format!("invalid-tool:{id}"),
                ErrorKind::Execution,
                message,
                false,
            ));
            return;
        }
        let text = |field: &str| str_at(input, field).map(str::to_owned);
        let (key, kind, status) = match name {
            "Task" | "Agent" => (
                id.to_owned(),
                ItemKind::Agent {
                    engine: None,
                    thread: None,
                    name: text("subagent_type"),
                    description: (text("description").unwrap_or_default()).into(),
                    prompt: (text("prompt")).map(Into::into),
                    agent_id: None,
                    context_used: None,
                    model: None,
                    background: input["run_in_background"].as_bool() == Some(true),
                    result: None,
                    label: None,
                    machine: None,
                },
                Status::Running,
            ),
            "TodoWrite" => (
                parent
                    .as_ref()
                    .map_or_else(|| "plan".to_owned(), |parent| format!("plan:{parent}")),
                ItemKind::Plan {
                    steps: (todo_steps(input)).into(),
                    proposal: None,
                    approval: None,
                },
                Status::Done,
            ),
            "ExitPlanMode" => (
                id.to_owned(),
                ItemKind::Plan {
                    steps: (Vec::new()).into(),
                    proposal: (text("plan")).map(Into::into),
                    approval: None,
                },
                Status::Running,
            ),
            "AskUserQuestion" => (
                id.to_owned(),
                ItemKind::Question {
                    blocking: true,
                    questions: (questions(input)).into(),
                    answers: None,
                    answer_text: None,
                },
                Status::Running,
            ),
            _ => (
                id.to_owned(),
                match tool_kind(name, input) {
                    Ok(tool) => ItemKind::Tool {
                        tool,
                        title: text("description"),
                        output: None,
                        exit_code: None,
                        approval: None,
                    },
                    Err(message) => ItemKind::Error {
                        kind: ErrorKind::Execution,
                        message: message.into(),
                        retryable: false,
                    },
                },
                Status::Running,
            ),
        };
        let background = input["run_in_background"].as_bool() == Some(true)
            || matches!(name, "Monitor" | "Workflow");
        let tool = Tool {
            key,
            parent,
            kind,
            status,
            background,
        };
        out.push(tool.event());
        self.tools.insert(id.to_owned(), tool);
    }

    fn user(&mut self, frame: &Value, parent: Option<String>, out: &mut Vec<EngineEvent>) {
        match str_at(&frame["origin"], "kind") {
            Some("peer") => return self.peer_message(frame, parent, out),
            Some(kind) if kind != "user" => return,
            _ => {}
        }
        if frame["isReplay"].as_bool() == Some(true) {
            self.said_since_work.clear();
            self.replayed(frame, out);
            return;
        }
        for block in frame["message"]["content"].as_array().into_iter().flatten() {
            if str_at(block, "type") != Some("tool_result") {
                continue;
            }
            let Some((id, tool)) = str_at(block, "tool_use_id")
                .and_then(|id| self.tools.get_mut(id).map(|tool| (id, tool)))
            else {
                continue;
            };
            if tool.status.is_terminal() {
                continue;
            }
            let failed = block["is_error"].as_bool() == Some(true);
            let text = crate::native::content_text(&block["content"]).unwrap_or_default();
            let interrupted = self.interrupted_tools.remove(id);
            let settled = match (failed, interrupted) {
                (false, _) => Status::Done,
                (true, true) => Status::Cancelled,
                (true, false) => Status::Failed,
            };
            match &mut tool.kind {
                ItemKind::Agent { .. } if tool.background && !failed => continue,
                ItemKind::Agent { result, .. } => {
                    *result = Some(text.into());
                    tool.status = settled;
                }
                ItemKind::Tool { output, .. } => {
                    *output = (!text.is_empty()).then(|| Output::from_text(&text));
                    if !tool.background || failed {
                        tool.status = settled;
                    }
                }
                ItemKind::UserMessage { .. }
                | ItemKind::AssistantMessage { .. }
                | ItemKind::Question { .. }
                | ItemKind::Plan { .. }
                | ItemKind::Image { .. }
                | ItemKind::Compaction { .. }
                | ItemKind::Notice { .. }
                | ItemKind::Error { .. } => tool.status = settled,
            }
            out.push(tool.event());
        }
    }

    fn peer_message(&mut self, frame: &Value, parent: Option<String>, out: &mut Vec<EngineEvent>) {
        let origin = &frame["origin"];
        let Some(body) = str_at(origin, "body").filter(|body| !body.trim().is_empty()) else {
            return;
        };
        let recipient = if str_at(origin, "senderTaskId").is_some() {
            str_at(origin, "from")
        } else {
            str_at(origin, "name").or_else(|| str_at(origin, "from"))
        };
        let Some(recipient) = recipient else {
            tracing::warn!("Claude peer message omitted its sender");
            return;
        };
        let key = match str_at(origin, "msg_id").or_else(|| str_at(frame, "uuid")) {
            Some(id) => format!("peer:{id}"),
            None => self.next_key("peer"),
        };
        out.push(EngineEvent::Item {
            key,
            parent,
            status: Status::Done,
            kind: ItemKind::Tool {
                tool: ToolKind::AgentMessage {
                    recipient: recipient.to_owned(),
                    target: None,
                    summary: None,
                    text: body.into(),
                    direction: MessageDirection::Received,
                },
                title: None,
                output: None,
                exit_code: None,
                approval: None,
            },
        });
    }

    fn note_cache_ttl(&mut self, usage: &Value) {
        if self.usage.cache_ttl_seconds.is_none() {
            self.usage.cache_ttl_seconds = cache_ttl_seconds(usage);
        }
    }

    fn result(&mut self, frame: &Value, out: &mut Vec<EngineEvent>) {
        self.interrupted_tools.clear();
        let refused = match std::mem::take(&mut self.turn) {
            MainTurn::Active {
                refusal: Refusal::Declined { policy, reason },
            } => Some(policy.refusal(reason.as_deref())),
            MainTurn::Idle | MainTurn::Active { .. } => None,
        };
        self.worked_this_turn = false;
        let usage = &frame["usage"];
        let count = |field: &str| usage[field].as_u64().unwrap_or_default();
        self.usage.input += count("input_tokens");
        self.usage.output += count("output_tokens");
        self.usage.reasoning += usage["output_tokens_details"]["thinking_tokens"]
            .as_u64()
            .unwrap_or_default();
        self.usage.cache_read += count("cache_read_input_tokens");
        self.usage.cache_write =
            Some(self.usage.cache_write.unwrap_or_default() + count("cache_creation_input_tokens"));
        self.note_cache_ttl(usage);
        if let Some(session_cost) = frame["total_cost_usd"].as_f64() {
            let turn_cost = if session_cost < self.session_cost_usd {
                session_cost
            } else {
                session_cost - self.session_cost_usd
            };
            self.session_cost_usd = session_cost;
            self.usage.cost_usd = Some(self.usage.cost_usd.unwrap_or_default() + turn_cost);
        }
        if let Some(window) = frame["modelUsage"].as_object().and_then(|models| {
            models
                .values()
                .filter_map(|model| model["contextWindow"].as_u64())
                .max()
        }) {
            self.usage.context_window = Some(window);
        }
        out.push(EngineEvent::Usage(self.usage.clone()));

        let aborted =
            str_at(frame, "terminal_reason").is_some_and(|reason| reason.starts_with("aborted"));
        let failed = frame["is_error"].as_bool() == Some(true)
            || str_at(frame, "subtype") != Some("success");
        self.settle_open_texts(
            if aborted {
                Status::Cancelled
            } else {
                Status::Done
            },
            out,
        );
        if let Some(key) = self.compacting.take() {
            let status = if aborted {
                Status::Cancelled
            } else if failed {
                Status::Failed
            } else {
                Status::Done
            };
            out.push(compaction(&key, status, None, None));
        }
        self.pending.clear();
        let outcome = if aborted {
            Outcome::cancelled()
        } else if failed {
            self.failed_result(frame, out)
        } else if let Some(message) = refused {
            self.refused(message, out)
        } else {
            Outcome::done()
        };
        self.limit_reached = None;
        self.signed_out = false;
        self.result = TurnResult::Arrived(outcome);
    }

    fn failed_result(&mut self, frame: &Value, out: &mut Vec<EngineEvent>) -> Outcome {
        let subtype = str_at(frame, "subtype").unwrap_or("error");
        let message = frame["errors"]
            .as_array()
            .map(|errors| {
                errors
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .filter(|message| !message.is_empty())
            .or_else(|| str_at(frame, "result").map(str::to_owned))
            .unwrap_or_else(|| subtype.to_owned());
        let signed_out = std::mem::take(&mut self.signed_out)
            || str_at(frame, "api_error") == Some("no_credential");
        let kind = match subtype {
            _ if signed_out => ErrorKind::SignedOut,
            "error_max_turns" => ErrorKind::MaxTurns,
            "error_during_execution" => ErrorKind::Execution,
            _ => ErrorKind::Api,
        };
        let status = frame["api_error_status"].as_u64();
        let retryable = status.is_some_and(|code| code == 429 || code >= 500);
        let key = self.next_key("error");
        let limit = self
            .limit_reached
            .take()
            .or_else(|| usage_limit_text(&message).then_some(LimitReached { resets_at: None }));
        let kind = match &limit {
            Some(limit) => ErrorKind::UsageLimit {
                resets_at: limit.resets_at,
            },
            None => kind,
        };
        out.push(error_item(key, kind, message.clone(), retryable));
        match limit {
            Some(LimitReached { resets_at }) => {
                Outcome::retryable(message, Retry::UsageLimit { resets_at })
            }
            None if retryable || message.to_lowercase().contains("overloaded") => {
                Outcome::retryable(message, Retry::Overloaded)
            }
            None if signed_out => Outcome::retryable(message, Retry::SignedOut),
            None => Outcome::failed(message),
        }
    }

    fn refused(&mut self, message: String, out: &mut Vec<EngineEvent>) -> Outcome {
        let key = self.next_key("error");
        out.push(error_item(key, ErrorKind::Refusal, message, false));
        Outcome::Refused
    }

    fn rate_limit(&mut self, info: &Value) {
        if str_at(info, "status") == Some("rejected") {
            let resets_at = info["resetsAt"].as_i64().map(|seconds| seconds * 1_000);
            self.limit_reached = Some(LimitReached { resets_at });
        }
    }

    fn control_request(&mut self, frame: &Value, out: &mut Vec<EngineEvent>) {
        let Some(request_id) = str_at(frame, "request_id") else {
            return;
        };
        let request = &frame["request"];
        let subtype = str_at(request, "subtype").unwrap_or_default();
        if subtype != "can_use_tool" {
            self.refuse(request_id, &format!("unsupported request {subtype}"));
            return;
        }
        let name = str_at(request, "tool_name").unwrap_or("tool");
        let input = request["input"].clone();
        let key = str_at(request, "tool_use_id")
            .unwrap_or(request_id)
            .to_owned();
        if !self.known_tool(&key) {
            if let Err(message) = validate_input(name, &input) {
                self.refuse(request_id, &message);
                out.push(error_item(
                    format!("invalid-tool:{key}"),
                    ErrorKind::Execution,
                    message,
                    false,
                ));
                return;
            }
            let before = out.len();
            self.tool_use(&key, name, &input, None, out);
            out.truncate(before);
        }
        let ask = Ask::of(request, request_id, input);
        let Some(tool) = self.tools.get_mut(&key) else {
            self.refuse(
                request_id,
                &format!("Artisan can't ask the user about {name}"),
            );
            return;
        };
        let asks_on = match &mut tool.kind {
            ItemKind::Tool {
                tool: kind,
                approval,
                ..
            } => {
                *approval = Some(Approval {
                    request: approval_request(kind, name, ask.reason.as_deref()),
                    reason: ask.reason.clone().map(Into::into),
                    options: ask.options.clone(),
                    decision: None,
                });
                Some(AsksOn::Operation)
            }
            ItemKind::Plan { approval, .. } => {
                *approval = Some(Approval {
                    request: ApprovalRequest::Action {
                        description: ("Start implementing this plan".to_owned()).into(),
                    },
                    reason: None,
                    options: vec![Decision::AllowOnce, Decision::DenyOnce],
                    decision: None,
                });
                Some(AsksOn::Operation)
            }
            ItemKind::Question { .. } => Some(AsksOn::Operation),
            ItemKind::Agent { .. } => Some(AsksOn::Gate),
            ItemKind::UserMessage { .. }
            | ItemKind::AssistantMessage { .. }
            | ItemKind::Image { .. }
            | ItemKind::Compaction { .. }
            | ItemKind::Notice { .. }
            | ItemKind::Error { .. } => None,
        };
        match asks_on {
            Some(AsksOn::Operation) => {
                tool.status = Status::AwaitingUser;
                out.push(tool.event());
                self.pending.insert(key, ask.pending(AsksOn::Operation));
            }
            Some(AsksOn::Gate) => {
                let parent = tool.parent.clone();
                self.gate_agent(&key, parent, name, ask, out);
            }
            None => self.refuse(
                request_id,
                &format!("Artisan can't ask the user about {name}"),
            ),
        }
    }

    fn gate_agent(
        &mut self,
        key: &str,
        parent: Option<String>,
        name: &str,
        ask: Ask,
        out: &mut Vec<EngineEvent>,
    ) {
        let agent = str_at(&ask.input, "description")
            .or_else(|| str_at(&ask.input, "subagent_type"))
            .unwrap_or("an agent");
        let gate = Tool {
            key: format!("approval:{key}"),
            parent,
            kind: ItemKind::Tool {
                tool: ToolKind::Other {
                    name: name.to_owned(),
                    input: None,
                },
                title: None,
                output: None,
                exit_code: None,
                approval: Some(Approval {
                    request: ApprovalRequest::Action {
                        description: format!("Start {agent}").into(),
                    },
                    reason: ask.reason.clone().map(Into::into),
                    options: ask.options.clone(),
                    decision: None,
                }),
            },
            status: Status::AwaitingUser,
            background: false,
        };
        out.push(gate.event());
        self.pending
            .insert(gate.key.clone(), ask.pending(AsksOn::Gate));
        self.tools.insert(gate.key.clone(), gate);
    }

    fn refuse(&mut self, request_id: &str, message: &str) {
        self.replies.push(json!({
            "type": "control_response",
            "response": { "subtype": "error", "request_id": request_id, "error": message },
        }));
    }

    fn control_response(&mut self, frame: &Value, out: &mut Vec<EngineEvent>) {
        let response = &frame["response"];
        if str_at(response, "subtype") == Some("error") {
            tracing::warn!(
                request = str_at(response, "request_id"),
                error = str_at(response, "error"),
                "Claude refused a control request"
            );
        }
        if !matches!(self.title, Title::Requested)
            || str_at(response, "request_id") != Some(TITLE_REQUEST_ID)
        {
            return;
        }
        self.title = Title::None;
        if let Some(title) = str_at(&response["response"], "title")
            .map(str::trim)
            .filter(|title| !title.is_empty())
        {
            self.title = Title::Given;
            out.push(EngineEvent::Title {
                title: title.to_owned(),
            });
        }
    }

    fn settle_message(&mut self, id: &str, end_turn: bool, out: &mut Vec<EngineEvent>) {
        let (texts, parent, worked) =
            self.messages
                .get_mut(id)
                .map_or_else(Default::default, |message| {
                    (
                        std::mem::take(&mut message.texts),
                        message.parent.clone(),
                        message.worked,
                    )
                });
        let said_after_work = parent.is_none() && !worked;
        if end_turn && parent.is_none() && !texts.is_empty() {
            self.fold_said(out, |said| said.after_idle_turn && said.is_passing_note());
        }
        let last = texts.len().saturating_sub(1);
        for (index, (key, text)) in texts.into_iter().enumerate() {
            let closes_turn = end_turn && (parent.is_none() || index == last);
            let phase = if closes_turn {
                Phase::Final
            } else {
                Phase::Commentary
            };
            if said_after_work {
                self.said_since_work.push(Said {
                    key: key.clone(),
                    text: text.clone(),
                    phase,
                    after_idle_turn: !self.worked_this_turn,
                });
            }
            out.push(assistant_text(key, parent.clone(), text, phase));
        }
        if end_turn && parent.is_none() {
            self.reply_with_what_was_said(out);
        }
    }

    fn reply_with_what_was_said(&mut self, out: &mut Vec<EngineEvent>) {
        for said in &mut self.said_since_work {
            if !said.is_reply() {
                said.phase = Phase::Final;
                out.push(assistant_text(
                    said.key.clone(),
                    None,
                    said.text.clone(),
                    Phase::Final,
                ));
            }
        }
    }

    fn work_began(&mut self, message: &str, out: &mut Vec<EngineEvent>) {
        if let Some(message) = self.messages.get_mut(message) {
            message.worked = true;
        }
        self.worked_this_turn = true;
        self.fold_said(out, Said::is_passing_note);
        self.said_since_work.clear();
    }

    fn fold_said(&mut self, out: &mut Vec<EngineEvent>, folds: impl Fn(&Said) -> bool) {
        let (folded, kept) = std::mem::take(&mut self.said_since_work)
            .into_iter()
            .partition(|said| folds(said));
        self.said_since_work = kept;
        out.extend(folded.into_iter().map(Said::folded));
    }

    fn settle_open_texts(&mut self, status: Status, out: &mut Vec<EngineEvent>) {
        let mut keys: Vec<String> = self
            .messages
            .values_mut()
            .flat_map(|message| std::mem::take(&mut message.texts))
            .map(|(key, _)| key)
            .collect();
        keys.sort();
        out.extend(
            keys.into_iter()
                .map(|key| EngineEvent::Status { key, status }),
        );
    }

    fn next_key(&mut self, prefix: &str) -> String {
        self.counter += 1;
        format!("{prefix}-{}", self.counter)
    }
}

impl crate::retained::Retains for ClaudeDecoder {
    fn retained(&mut self, key: &str) -> Option<&mut ItemKind> {
        self.tools.get_mut(key).map(|tool| &mut tool.kind)
    }
}

impl Tool {
    fn event(&self) -> EngineEvent {
        EngineEvent::Item {
            key: self.key.clone(),
            parent: self.parent.clone(),
            status: self.status,
            kind: self.kind.clone(),
        }
    }
}

fn assistant_text(key: String, parent: Option<String>, text: String, phase: Phase) -> EngineEvent {
    EngineEvent::Item {
        key,
        parent,
        status: Status::Done,
        kind: ItemKind::AssistantMessage {
            text: text.into(),
            phase,
        },
    }
}

fn is_bookkeeping(name: &str) -> bool {
    matches!(
        name,
        "TodoWrite"
            | "ScheduleWakeup"
            | "mcp__artisan__remember"
            | "mcp__artisan__forget"
            | "mcp__artisan__recall"
    )
}

fn approval_request(kind: &ToolKind, name: &str, reason: Option<&str>) -> ApprovalRequest {
    match kind {
        ToolKind::Shell { command, cwd, .. } => ApprovalRequest::Command {
            command: command.clone(),
            cwd: cwd.clone(),
        },
        ToolKind::Edit { .. } => ApprovalRequest::FileChange,
        ToolKind::AgentMessage { .. }
        | ToolKind::Agents { .. }
        | ToolKind::Read { .. }
        | ToolKind::Search { .. }
        | ToolKind::WebFetch { .. }
        | ToolKind::WebSearch { .. }
        | ToolKind::Mcp { .. }
        | ToolKind::ViewImage { .. }
        | ToolKind::Workflow { .. }
        | ToolKind::Other { .. } => ApprovalRequest::Action {
            description: (reason.map_or_else(|| format!("Use {name}"), str::to_owned)).into(),
        },
    }
}

#[expect(
    clippy::expect_used,
    reason = "native_collection_answers already proved the questions inline"
)]
fn answer_map(
    questions: &artisan_api::Collection<artisan_api::Question>,
    native: &[Option<Vec<String>>],
) -> Map<String, Value> {
    let mut map = Map::new();
    for (question, answer) in questions
        .inline()
        .expect("invariant: native_collection_answers proved the questions inline")
        .iter()
        .zip(native)
    {
        if let Some(labels) = answer.as_ref().filter(|labels| !labels.is_empty()) {
            map.insert(
                question
                    .text
                    .inline()
                    .expect("invariant: adapter question text is inline before storage")
                    .to_owned(),
                Value::String(labels.join(", ")),
            );
        }
    }
    map
}

fn compaction(key: &str, status: Status, before: Option<u64>, after: Option<u64>) -> EngineEvent {
    EngineEvent::Item {
        key: key.to_owned(),
        parent: None,
        status,
        kind: ItemKind::Compaction {
            summary: None,
            tokens_before: before,
            tokens_after: after,
            switch: None,
        },
    }
}

fn error_item(key: String, kind: ErrorKind, message: String, retryable: bool) -> EngineEvent {
    EngineEvent::Item {
        key,
        parent: None,
        status: Status::Done,
        kind: ItemKind::Error {
            kind,
            message: message.into(),
            retryable,
        },
    }
}

fn cache_ttl_seconds(usage: &Value) -> Option<u64> {
    const FIVE_MINUTES_SECONDS: u64 = 300;
    const ONE_HOUR_SECONDS: u64 = 3_600;
    let creation = usage.get("cache_creation")?;
    if creation
        .get("ephemeral_1h_input_tokens")
        .and_then(Value::as_u64)
        .is_some_and(|tokens| tokens > 0)
    {
        return Some(ONE_HOUR_SECONDS);
    }
    if creation
        .get("ephemeral_5m_input_tokens")
        .and_then(Value::as_u64)
        .is_some_and(|tokens| tokens > 0)
    {
        return Some(FIVE_MINUTES_SECONDS);
    }
    None
}

pub(super) fn str_at<'a>(value: &'a Value, field: &str) -> Option<&'a str> {
    value.get(field).and_then(Value::as_str)
}

#[derive(Debug, Clone, Copy)]
struct LimitReached {
    resets_at: Option<Timestamp>,
}

pub(super) fn usage_limit_text(message: &str) -> bool {
    let message = message.to_lowercase();
    message.contains("usage limit") || message.contains("hit your limit")
}

#[cfg(test)]
#[path = "../../tests/claude/turns.rs"]
mod turn_tests;
