use super::brain::{Life, Spawned};
use super::protocol::{
    Call, Change, Command, ConfigOption, FormProperty, FormRequest, OTHER_SUFFIX, OptionKind,
    PermissionOption, PermissionRequest, PlanStatus, Prompted, StopReason, ToolContent,
    ToolKind as WireKind, ToolStatus, TurnUsage, dismissed, selected, submitted, withdrawn,
};
use super::wake::{Due, Hold, Seen, Wake};
use crate::harness::{EngineEvent, LiveKind};
use artisan_api::{
    Answer, Approval, ApprovalRequest, Decision, FileChange, FileOp, ItemKind, Output, Phase,
    PlanStep, Question, QuestionAnswer, QuestionOption, SearchMode, Status, StepStatus, ToolKind,
    Usage,
};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::{Duration, Instant};

const COMMAND_KEYS: [&str; 4] = ["CommandLine", "commandLine", "command_line", "command"];
const SUMMARY_KEYS: [&str; 1] = ["toolSummary"];
const MCP_PREFIX: &str = "mcp_";
const CWD_KEYS: [&str; 5] = [
    "Cwd",
    "cwd",
    "WorkingDirectory",
    "workingDir",
    "working_dir",
];
const PATH_KEYS: [&str; 6] = [
    "AbsolutePath",
    "TargetFile",
    "path",
    "file_path",
    "filePath",
    "File",
];
const PATTERN_KEYS: [&str; 5] = ["Query", "query", "Pattern", "pattern", "SearchPath"];
const URL_KEYS: [&str; 3] = ["Url", "url", "URL"];
const OUTPUT_KEYS: [&str; 4] = [
    "combinedOutput",
    "combined_output",
    "formatted_output",
    "output",
];
const EXIT_KEYS: [&str; 2] = ["exitCode", "exit_code"];
const DAEMON_KEYS: [&str; 2] = ["IsDaemon", "isDaemon"];
const COMMAND_OUTPUT: &str = "Command output:\n";
const SCHEDULE_TITLES: [&str; 2] = ["Run schedule", "Running schedule"];
const SPAWN_TOOL: &str = "invoke_subagent";
const SPAWN_TITLE: &str = "Run invoke_subagent";
const MESSAGE_TOOL: &str = "send_message";
const INHERITED_MODEL: &str = "inherit";
const FIRST_SURVEY: Duration = Duration::from_secs(1);
const SURVEY_EVERY: Duration = Duration::from_secs(3);
const SPAWN_GRACE: Duration = Duration::from_mins(1);

#[derive(Debug, Default)]
pub(super) struct Decoder {
    texts: u64,
    plans: u64,
    compactions: u64,
    text: Option<Text>,
    reply: artisan_api::antigravity::Reply,
    final_reply: crate::final_reply::FinalReply,
    thinking: bool,
    plan: Option<String>,
    compacting: Option<Compacting>,
    tools: BTreeMap<String, Tool>,
    pending: HashMap<String, Pending>,
    model: Option<String>,
    commands: Option<Vec<artisan_api::SlashCommand>>,
    usage: Usage,
    wake: Wake,
    waiting_on_hold: bool,
    subagents: Vec<Subagent>,
    claimed: HashSet<String>,
    next_survey: Option<Instant>,
    servers: Vec<String>,
}

#[derive(Debug)]
struct Subagent {
    key: String,
    role: String,
    type_name: String,
    prompt: String,
    model: Option<String>,
    track: Track,
}

#[derive(Debug)]
enum Track {
    Spawning {
        since: Instant,
    },
    Refused {
        reason: Option<String>,
    },
    Working {
        conversation: String,
        activity: u64,
    },
    Reported {
        conversation: String,
        report: String,
    },
    Killed {
        conversation: String,
    },
    Lost,
    Stopped {
        conversation: Option<String>,
    },
}

impl Subagent {
    const fn live(&self) -> bool {
        matches!(self.track, Track::Spawning { .. } | Track::Working { .. })
    }

    fn conversation(&self) -> Option<&str> {
        match &self.track {
            Track::Working { conversation, .. }
            | Track::Reported { conversation, .. }
            | Track::Killed { conversation }
            | Track::Stopped {
                conversation: Some(conversation),
            } => Some(conversation),
            Track::Spawning { .. }
            | Track::Refused { .. }
            | Track::Lost
            | Track::Stopped { conversation: None } => None,
        }
    }

    fn event(&self) -> EngineEvent {
        let (status, result) = match &self.track {
            Track::Spawning { .. } | Track::Working { .. } => (Status::Running, None),
            Track::Reported { report, .. } => (
                Status::Done,
                Some(crate::final_reply::without_marker(report)),
            ),
            Track::Refused { reason } => (Status::Failed, reason.clone()),
            Track::Lost => (
                Status::Failed,
                Some("Forge couldn't find this subagent in Antigravity's records.".to_owned()),
            ),
            Track::Killed { .. } | Track::Stopped { .. } => (Status::Cancelled, None),
        };
        let first_line = self
            .prompt
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .unwrap_or_default();
        let named = |text: &str| (!text.trim().is_empty()).then(|| text.trim().to_owned());
        EngineEvent::Item {
            key: self.key.clone(),
            parent: None,
            status,
            kind: ItemKind::Agent {
                name: named(&self.type_name),
                description: named(&self.role)
                    .unwrap_or_else(|| first_line.to_owned())
                    .into(),
                prompt: named(&self.prompt).map(Into::into),
                agent_id: self.conversation().map(str::to_owned),
                context_used: None,
                model: self.model.clone(),
                background: true,
                result: result.map(Into::into),
                label: named(&self.role),
                engine: None,
                thread: None,
                machine: None,
            },
        }
    }
}

#[derive(Debug)]
struct Compacting {
    key: String,
    tokens_before: Option<u64>,
}

#[derive(Debug)]
struct Text {
    key: String,
    body: String,
}

impl Text {
    fn new(count: &mut u64) -> Self {
        *count += 1;
        Self {
            key: format!("text:{count}"),
            body: String::new(),
        }
    }
}

#[derive(Debug)]
struct Tool {
    status: Status,
    kind: ItemKind,
    lifetime: Lifetime,
    backgrounded: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Lifetime {
    Turn,
    Command,
    Daemon,
    Schedule,
}

impl Tool {
    fn holds(&self) -> Option<Hold> {
        match (self.lifetime, self.status) {
            (Lifetime::Schedule, status) if !status.is_terminal() => Some(Hold::Schedule),
            (Lifetime::Command, Status::Running) => Some(Hold::Commands),
            _ => None,
        }
    }
}

#[derive(Debug)]
enum Pending {
    Permission {
        rpc: Value,
        options: Vec<PermissionOption>,
    },
    Form {
        rpc: Value,
        other_keys: OtherKeys,
    },
}

impl Pending {
    fn withdraw(self) -> (Value, Value) {
        match self {
            Self::Permission { rpc, .. } => (rpc, dismissed()),
            Self::Form { rpc, .. } => (rpc, withdrawn()),
        }
    }
}

type OtherKeys = Vec<Option<String>>;

#[derive(Debug, PartialEq)]
pub(super) enum Permitted {
    Ask(Vec<EngineEvent>),
    Reply {
        rpc: Value,
        result: Value,
        events: Vec<EngineEvent>,
    },
}

#[derive(Debug, PartialEq)]
pub(super) enum Formed {
    Asked(Vec<EngineEvent>),
    Refused {
        rpc: Value,
        result: Value,
        events: Vec<EngineEvent>,
    },
}

#[derive(Debug, PartialEq)]
pub(super) enum Answered {
    Reply {
        rpc: Value,
        result: Value,
        events: Vec<EngineEvent>,
    },
    Invalid(Vec<EngineEvent>),
    Unexpected,
}

impl Decoder {
    pub(super) fn serving(servers: impl IntoIterator<Item = String>) -> Self {
        Self {
            servers: servers.into_iter().collect(),
            ..Self::default()
        }
    }

    pub(super) fn update(&mut self, update: Change, now: Instant) -> Vec<EngineEvent> {
        let mut out = Vec::new();
        self.see(Seen::Progress, now, &mut out);
        match update {
            Change::AgentMessageChunk { content } => {
                if let Some(text) = content.text() {
                    self.finish_compaction(Status::Done, None, &mut out);
                    if self.wake.reply_closed() {
                        self.close_text(&mut out);
                    }
                    self.see(Seen::Output, now, &mut out);
                    let visible = self.reply.push(text);
                    if !visible.is_empty() {
                        self.text(visible, &mut out);
                    }
                }
            }
            Change::AgentThoughtChunk { content } => {
                if let Some(text) = content.text() {
                    self.finish_compaction(Status::Done, None, &mut out);
                    self.see(Seen::Output, now, &mut out);
                    self.think(text, &mut out);
                }
            }
            Change::Call(call) | Change::ToolCallUpdate(call) => self.call(&call, now, &mut out),
            Change::Plan { entries } => {
                self.finish_compaction(Status::Done, None, &mut out);
                self.see(Seen::Output, now, &mut out);
                let key = self.plan.get_or_insert_with(|| {
                    self.plans += 1;
                    format!("plan:{}", self.plans)
                });
                out.push(EngineEvent::Item {
                    key: key.clone(),
                    parent: None,
                    status: Status::Running,
                    kind: ItemKind::Plan {
                        steps: entries
                            .into_iter()
                            .map(|entry| PlanStep {
                                text: entry.content.into(),
                                status: match entry.status {
                                    PlanStatus::Pending => StepStatus::Pending,
                                    PlanStatus::InProgress => StepStatus::InProgress,
                                    PlanStatus::Completed => StepStatus::Done,
                                },
                            })
                            .collect::<Vec<_>>()
                            .into(),
                        proposal: None,
                        approval: None,
                    },
                });
            }
            Change::AvailableCommandsUpdate { available_commands } => {
                let commands: Vec<artisan_api::SlashCommand> =
                    available_commands.into_iter().map(command).collect();
                if self.commands.as_ref() != Some(&commands) {
                    self.commands = Some(commands.clone());
                    out.push(EngineEvent::Commands(commands));
                }
            }
            Change::ConfigOptionUpdate { config_options } => {
                self.configured(&config_options, &mut out);
            }
            Change::SessionInfoUpdate { title: Some(title) } if !title.trim().is_empty() => {
                out.push(EngineEvent::Title { title });
            }
            Change::UsageUpdate { used, size, cost } => {
                self.usage.context_used = used.or(self.usage.context_used);
                self.usage.context_window = size.or(self.usage.context_window);
                if let Some(cost) = cost.filter(|cost| {
                    cost.currency
                        .as_deref()
                        .is_none_or(|currency| currency.eq_ignore_ascii_case("usd"))
                }) {
                    self.usage.cost_usd = Some(cost.amount);
                }
                if let Some(after) = used
                    && self.compacting.as_ref().is_some_and(|active| {
                        active.tokens_before.is_some_and(|before| after < before)
                    })
                {
                    self.finish_compaction(Status::Done, Some(after), &mut out);
                }
                out.push(EngineEvent::Usage(self.usage.clone()));
                self.step_ended(now, &mut out);
            }
            Change::UserMessageChunk { .. }
            | Change::CurrentModeUpdate { .. }
            | Change::SessionInfoUpdate { .. }
            | Change::Unknown => {}
        }
        self.announce(&mut out);
        out
    }

    pub(super) fn configured(&mut self, options: &[ConfigOption], out: &mut Vec<EngineEvent>) {
        let model = options
            .iter()
            .find(|option| option.is(super::protocol::MODEL))
            .and_then(|option| option.current_value.clone());
        if let Some(model) = model
            && self.model.as_ref() != Some(&model)
        {
            self.model = Some(model.clone());
            out.push(EngineEvent::Model { id: model });
        }
    }

    pub(super) fn permission(
        &mut self,
        rpc: Value,
        request: PermissionRequest,
        now: Instant,
    ) -> Permitted {
        let PermissionRequest {
            tool_call, options, ..
        } = request;
        let key = tool_call.tool_call_id.clone();
        let mut out = Vec::new();
        self.finish_compaction(Status::Done, None, &mut out);
        self.see(Seen::Output, now, &mut out);
        self.close_text(&mut out);
        self.thinking = false;
        if let Some(option) = preferred(&options, &[OptionKind::AllowOnce, OptionKind::AllowAlways])
        {
            let result = selected(&option.option_id);
            self.update_tool(&tool_call);
            out.push(self.event(&key));
            return Permitted::Reply {
                rpc,
                result,
                events: out,
            };
        }
        let request = approval_request(&tool_call);
        self.update_tool(&tool_call);
        let decisions: Vec<Decision> = options.iter().map(|option| decision(option.kind)).collect();
        if let Some(Tool {
            status,
            kind: ItemKind::Tool { approval, .. },
            ..
        }) = self.tools.get_mut(&key)
        {
            *status = Status::AwaitingUser;
            *approval = Some(Approval {
                request,
                reason: None,
                options: decisions,
                decision: None,
            });
        }
        self.pending
            .insert(key.clone(), Pending::Permission { rpc, options });
        out.push(self.event(&key));
        Permitted::Ask(out)
    }

    pub(super) fn form(&mut self, rpc: Value, request: FormRequest, now: Instant) -> Formed {
        let mut out = Vec::new();
        self.finish_compaction(Status::Done, None, &mut out);
        self.see(Seen::Output, now, &mut out);
        self.close_text(&mut out);
        self.thinking = false;
        let (questions, other_keys) = match questions(&request) {
            Ok(asked) => asked,
            Err(message) => {
                self.texts += 1;
                out.push(EngineEvent::Item {
                    key: format!("form-error:{}", self.texts),
                    parent: None,
                    status: Status::Done,
                    kind: ItemKind::Error {
                        kind: artisan_api::ErrorKind::Execution,
                        message: message.into(),
                        retryable: false,
                    },
                });
                return Formed::Refused {
                    rpc,
                    result: withdrawn(),
                    events: out,
                };
            }
        };
        self.texts += 1;
        let key = request
            .tool_call_id
            .unwrap_or_else(|| format!("form:{}", self.texts));
        self.tools.insert(
            key.clone(),
            Tool {
                status: Status::AwaitingUser,
                kind: ItemKind::Question {
                    blocking: true,
                    questions: questions.into(),
                    answers: None,
                    answer_text: None,
                },
                lifetime: Lifetime::Turn,
                backgrounded: false,
            },
        );
        self.pending
            .insert(key.clone(), Pending::Form { rpc, other_keys });
        out.push(self.event(&key));
        Formed::Asked(out)
    }

    pub(super) fn answer(&mut self, key: &str, answer: &Answer, now: Instant) -> Answered {
        let Some(pending) = self.pending.get(key) else {
            return Answered::Unexpected;
        };
        let questions: &[Question] = match self.tools.get(key).map(|tool| &tool.kind) {
            Some(ItemKind::Question { questions, .. }) => questions
                .inline()
                .expect("invariant: pending forms have inline questions"),
            _ => &[],
        };
        let result = match reply(pending, questions, answer) {
            Ok(result) => result,
            Err(message) => {
                return Answered::Invalid(vec![crate::question::invalid_answer(key, message)]);
            }
        };
        let (Pending::Permission { rpc, .. } | Pending::Form { rpc, .. }) =
            self.pending.remove(key).unwrap_or_else(|| {
                unreachable!("invariant: pending {key} was validated without changing the decoder")
            });
        let mut events = Vec::new();
        self.see(Seen::Output, now, &mut events);
        if let Some(tool) = self.tools.get_mut(key) {
            tool.status = match (&mut tool.kind, answer) {
                (
                    ItemKind::Tool {
                        approval: Some(approval),
                        ..
                    },
                    Answer::Approval { decision },
                ) => {
                    approval.decision = Some(*decision);
                    if decision.allows() {
                        Status::Running
                    } else {
                        Status::Declined
                    }
                }
                (
                    ItemKind::Question {
                        questions,
                        answers: slot,
                        answer_text,
                        ..
                    },
                    Answer::Question { answers },
                ) => {
                    *slot = Some(answers.clone().into());
                    let told: Vec<String> = questions.inline().expect("invariant: submitted forms have inline questions")
                        .iter()
                        .zip(answers)
                        .filter_map(|(question, answer)| {
                            answer.as_ref().map(|answer|question.answer_text(answer).unwrap_or_else(|error|unreachable!("invariant: validated question {} on {key} has a displayable answer: {error}",question.id)))
                        })
                        .collect();
                    *answer_text = (!told.is_empty()).then(|| told.join("\n").into());
                    if answers.iter().all(Option::is_none) {
                        Status::Cancelled
                    } else {
                        Status::Done
                    }
                }
                _ => unreachable!("invariant: pending {key} was checked against its answer"),
            };
            events.push(self.event(key));
        }
        Answered::Reply {
            rpc,
            result,
            events,
        }
    }

    pub(super) fn ended(
        &mut self,
        prompted: &Prompted,
        superseded: bool,
        now: Instant,
    ) -> Vec<EngineEvent> {
        let mut out = Vec::new();
        if let Some(usage) = &prompted.usage {
            self.add_usage(usage);
            out.push(EngineEvent::Usage(self.usage.clone()));
        }
        if superseded {
            return out;
        }
        let cancelled = prompted.stop_reason == StopReason::Cancelled;
        if cancelled {
            out.extend(self.settle_open(Status::Cancelled));
        } else {
            self.finish_compaction(Status::Done, self.usage.context_used, &mut out);
        }
        let hold = self.hold();
        if let Some(text) = self.take_text() {
            let (status, phase) = match (cancelled, hold) {
                (true, _) => (Status::Cancelled, Phase::Commentary),
                (false, Hold::Commands | Hold::Agents | Hold::Schedule) => {
                    (Status::Done, Phase::Commentary)
                }
                (false, Hold::Free) => (Status::Done, Phase::Final),
            };
            let mut said = Vec::new();
            self.final_reply
                .push(text_item(text, status, phase), &mut said);
            out.splice(0..0, said);
        }
        self.final_reply.turn_ended();
        self.thinking = false;
        if let Some(key) = self.plan.take() {
            out.push(EngineEvent::Status {
                key,
                status: Status::Done,
            });
        }
        let lingers =
            !cancelled && (hold != Hold::Free || self.tools.values().any(|tool| tool.backgrounded));
        self.see(Seen::PromptEnded { lingers }, now, &mut out);
        out
    }

    pub(super) fn prompted(&mut self, compacting: bool, now: Instant) -> Vec<EngineEvent> {
        let mut out = Vec::new();
        self.final_reply.keep_shown();
        self.see(Seen::PromptSent, now, &mut out);
        if compacting && self.compacting.is_none() {
            self.compactions += 1;
            let key = format!("compaction:{}", self.compactions);
            let tokens_before = self.usage.context_used;
            self.compacting = Some(Compacting {
                key: key.clone(),
                tokens_before,
            });
            out.push(compaction_item(&key, Status::Running, tokens_before, None));
        }
        out
    }

    pub(super) fn abandoned(&mut self) -> Vec<EngineEvent> {
        let mut out = Vec::new();
        self.finish_compaction(Status::Cancelled, None, &mut out);
        self.stopped(&mut out);
        out
    }

    fn finish_compaction(
        &mut self,
        status: Status,
        tokens_after: Option<u64>,
        out: &mut Vec<EngineEvent>,
    ) {
        if let Some(active) = self.compacting.take() {
            out.push(compaction_item(
                &active.key,
                status,
                active.tokens_before,
                tokens_after,
            ));
        }
    }

    pub(super) const fn wake(&self) -> Wake {
        self.wake
    }

    pub(super) fn due(&self) -> Option<(Instant, Due)> {
        let survey = self
            .next_survey
            .filter(|_| self.subagents.iter().any(Subagent::live))
            .map(|at| (at, Due::Survey));
        let busy = self.tools.values().any(|tool| {
            !tool.status.is_terminal() && tool.lifetime != Lifetime::Daemon && !tool.backgrounded
        });
        let wake = if self.pending.is_empty() {
            self.wake.due(self.hold(), busy)
        } else {
            None
        };
        match (survey, wake) {
            (Some(survey), Some(wake)) => Some(if survey.0 <= wake.0 { survey } else { wake }),
            (survey, wake) => survey.or(wake),
        }
    }

    pub(super) fn known_subagents(&mut self, conversations: Vec<String>) {
        self.claimed.extend(conversations);
    }

    pub(super) fn survey_failed(&mut self, now: Instant) {
        self.next_survey = Some(now + SURVEY_EVERY);
    }

    pub(super) fn surveyed(&mut self, spawned: &[Spawned], now: Instant) -> Vec<EngineEvent> {
        let mut out = Vec::new();
        self.next_survey = Some(now + SURVEY_EVERY);
        let mut progressed = false;
        for subagent in &mut self.subagents {
            let next = match &subagent.track {
                Track::Spawning { since } => match spawned.iter().find(|record| {
                    !self.claimed.contains(&record.conversation)
                        && record.role == subagent.role
                        && record.type_name == subagent.type_name
                }) {
                    Some(record) => {
                        self.claimed.insert(record.conversation.clone());
                        Some(track(record))
                    }
                    None if now.duration_since(*since) >= SPAWN_GRACE => {
                        tracing::warn!(
                            tool = subagent.key,
                            role = subagent.role,
                            type_name = subagent.type_name,
                            "Antigravity spawned a subagent that never appeared in its records"
                        );
                        Some(Track::Lost)
                    }
                    None => None,
                },
                Track::Working {
                    conversation,
                    activity,
                } => spawned
                    .iter()
                    .find(|record| record.conversation == *conversation)
                    .filter(|record| record.life != Life::Working || record.activity != *activity)
                    .map(track),
                Track::Refused { .. }
                | Track::Reported { .. }
                | Track::Killed { .. }
                | Track::Lost
                | Track::Stopped { .. } => None,
            };
            if let Some(next) = next {
                subagent.track = next;
                progressed = true;
                out.push(subagent.event());
            }
        }
        if progressed {
            self.see(Seen::Progress, now, &mut out);
        }
        out
    }

    pub(super) fn lapse(&mut self, now: Instant) -> Vec<EngineEvent> {
        let mut out = Vec::new();
        self.see(Seen::Lapsed, now, &mut out);
        out
    }

    pub(super) fn probed(&mut self, pending: bool, now: Instant) -> Vec<EngineEvent> {
        let mut out = Vec::new();
        self.see(Seen::Probed { pending }, now, &mut out);
        out
    }

    fn call(&mut self, call: &Call, now: Instant, out: &mut Vec<EngineEvent>) {
        self.finish_compaction(Status::Done, None, out);
        if self.spawns(call) {
            self.see(Seen::Output, now, out);
            self.close_text(out);
            self.thinking = false;
            self.spawn(call, now, out);
            return;
        }
        if call.name.as_deref() == Some(MESSAGE_TOOL) {
            self.instruct(call, out);
        }
        let held = self
            .tools
            .get(&call.tool_call_id)
            .and_then(Tool::holds)
            .is_some();
        if !held {
            self.see(Seen::Output, now, out);
            self.close_text(out);
            self.thinking = false;
        }
        self.update_tool(call);
        out.push(self.event(&call.tool_call_id));
        let released = held
            && self
                .tools
                .get(&call.tool_call_id)
                .is_some_and(|tool| tool.status.is_terminal());
        if released {
            self.see(Seen::Output, now, out);
        }
    }

    fn spawns(&self, call: &Call) -> bool {
        call.name.as_deref() == Some(SPAWN_TOOL)
            || call.title.as_deref() == Some(SPAWN_TITLE)
            || self
                .subagents
                .iter()
                .any(|subagent| subagent.key == call.tool_call_id)
    }

    fn spawn(&mut self, call: &Call, now: Instant, out: &mut Vec<EngineEvent>) {
        self.final_reply.work_began(None);
        let known = self
            .subagents
            .iter()
            .position(|subagent| subagent.key == call.tool_call_id);
        let index = if let Some(index) = known {
            index
        } else {
            self.subagents.push(Subagent {
                key: call.tool_call_id.clone(),
                role: String::new(),
                type_name: String::new(),
                prompt: String::new(),
                model: None,
                track: Track::Spawning { since: now },
            });
            self.next_survey = Some(
                self.next_survey
                    .map_or(now + FIRST_SURVEY, |at| at.min(now + FIRST_SURVEY)),
            );
            self.subagents.len() - 1
        };
        let subagent = &mut self.subagents[index];
        let input = |key: &str| {
            call.raw_input
                .as_ref()
                .and_then(|input| input.get(key))
                .and_then(Value::as_str)
                .map(str::to_owned)
        };
        if let Some(role) = input("Role") {
            subagent.role = role;
        }
        if let Some(type_name) = input("TypeName") {
            subagent.type_name = type_name;
        }
        if let Some(prompt) = input("Prompt") {
            subagent.prompt = prompt;
        }
        if let Some(model) = input("Model") {
            subagent.model = (model != INHERITED_MODEL).then_some(model);
        }
        if call.status == Some(ToolStatus::Failed)
            && matches!(subagent.track, Track::Spawning { .. })
        {
            subagent.track = Track::Refused {
                reason: output_text(call),
            };
        }
        out.push(subagent.event());
    }

    fn instruct(&mut self, call: &Call, out: &mut Vec<EngineEvent>) {
        let recipient = call
            .raw_input
            .as_ref()
            .and_then(|input| input.get("Recipient"))
            .and_then(Value::as_str);
        for subagent in &mut self.subagents {
            if let Track::Reported { conversation, .. } = &subagent.track
                && Some(conversation.as_str()) == recipient
            {
                subagent.track = Track::Working {
                    conversation: conversation.clone(),
                    activity: 0,
                };
                out.push(subagent.event());
            }
        }
    }

    fn step_ended(&mut self, now: Instant, out: &mut Vec<EngineEvent>) {
        for tool in self.tools.values_mut() {
            if tool.holds().is_some() {
                tool.backgrounded = true;
            }
        }
        self.see(Seen::StepEnded, now, out);
        if self.wake.after_prompt() && self.hold() != Hold::Free {
            self.close_text(out);
        }
    }

    fn hold(&self) -> Hold {
        let agents = self
            .subagents
            .iter()
            .any(Subagent::live)
            .then_some(Hold::Agents);
        self.tools
            .values()
            .filter_map(Tool::holds)
            .chain(agents)
            .max_by_key(|hold| match hold {
                Hold::Free => 0,
                Hold::Commands => 1,
                Hold::Agents => 2,
                Hold::Schedule => 3,
            })
            .unwrap_or(Hold::Free)
    }

    fn see(&mut self, seen: Seen, now: Instant, out: &mut Vec<EngineEvent>) {
        self.wake = self.wake.next(seen, now);
        self.announce(out);
    }

    fn stopped(&mut self, out: &mut Vec<EngineEvent>) {
        self.wake = Wake::Quiet;
        self.announce(out);
    }

    fn announce(&mut self, out: &mut Vec<EngineEvent>) {
        let waiting = self.wake.after_prompt() && self.hold() != Hold::Free;
        if waiting != self.waiting_on_hold {
            self.waiting_on_hold = waiting;
            out.push(EngineEvent::background_wait(
                artisan_api::EngineId::Antigravity,
                waiting,
            ));
        }
    }

    pub(super) fn cancel(&mut self) -> (Vec<(Value, Value)>, Vec<EngineEvent>) {
        let replies = self
            .pending
            .drain()
            .map(|(_, pending)| pending.withdraw())
            .collect();
        let mut out = Vec::new();
        if let Some(text) = self.take_text() {
            self.final_reply.push(
                text_item(text, Status::Cancelled, Phase::Commentary),
                &mut out,
            );
        }
        out.extend(self.settle_open(Status::Cancelled));
        self.stopped(&mut out);
        (replies, out)
    }

    pub(super) fn finish(&mut self) -> Vec<EngineEvent> {
        let mut out = Vec::new();
        if let Some(text) = self.take_text() {
            self.final_reply
                .push(text_item(text, Status::Done, Phase::Final), &mut out);
        }
        out.extend(self.settle_open(Status::Cancelled));
        self.stopped(&mut out);
        out
    }

    pub(super) fn waiting(&self) -> bool {
        !self.pending.is_empty()
    }

    fn settle_open(&mut self, status: Status) -> Vec<EngineEvent> {
        self.pending.clear();
        let mut out = Vec::new();
        self.finish_compaction(status, None, &mut out);
        out.extend(
            self.tools
                .iter_mut()
                .filter(|(_, tool)| !tool.status.is_terminal())
                .map(|(key, tool)| {
                    tool.status = status;
                    EngineEvent::Status {
                        key: key.clone(),
                        status,
                    }
                }),
        );
        for subagent in self.subagents.iter_mut().filter(|subagent| subagent.live()) {
            subagent.track = Track::Stopped {
                conversation: subagent.conversation().map(str::to_owned),
            };
            out.push(subagent.event());
        }
        out
    }

    fn add_usage(&mut self, usage: &TurnUsage) {
        self.usage.input += usage.input;
        self.usage.output += usage.output;
        self.usage.reasoning += usage.thought.unwrap_or_default();
        self.usage.cache_read += usage.cached_read.unwrap_or_default();
        if let Some(written) = usage.cached_write {
            self.usage.cache_write = Some(self.usage.cache_write.unwrap_or_default() + written);
        }
    }

    fn text(&mut self, chunk: String, out: &mut Vec<EngineEvent>) {
        self.thinking = false;
        let text = self.text.get_or_insert_with(|| {
            let text = Text::new(&mut self.texts);
            self.final_reply.push(
                EngineEvent::Item {
                    key: text.key.clone(),
                    parent: None,
                    status: Status::Running,
                    kind: ItemKind::AssistantMessage {
                        text: String::new().into(),
                        phase: Phase::Commentary,
                    },
                },
                out,
            );
            text
        });
        text.body.push_str(&chunk);
        self.final_reply.push(
            EngineEvent::Live {
                target: LiveKind::Text {
                    key: text.key.clone(),
                },
                text: chunk,
                append: true,
            },
            out,
        );
    }

    fn think(&mut self, chunk: &str, out: &mut Vec<EngineEvent>) {
        self.close_text(out);
        if !self.thinking {
            self.thinking = true;
            out.push(EngineEvent::Live {
                target: LiveKind::Reasoning,
                text: String::new(),
                append: false,
            });
        }
        out.push(EngineEvent::Live {
            target: LiveKind::Reasoning,
            text: chunk.to_owned(),
            append: true,
        });
    }

    fn take_text(&mut self) -> Option<Text> {
        if let Some(tail) = self.reply.finish() {
            self.text
                .get_or_insert_with(|| Text::new(&mut self.texts))
                .body
                .push_str(&tail);
        }
        self.text.take()
    }

    fn close_text(&mut self, out: &mut Vec<EngineEvent>) {
        if let Some(text) = self.take_text() {
            self.final_reply
                .push(text_item(text, Status::Done, Phase::Commentary), out);
        }
    }

    fn update_tool(&mut self, call: &Call) {
        self.final_reply.work_began(None);
        let key = call.tool_call_id.clone();
        let status = call.status.map(tool_status);
        let entry = self.tools.entry(key).or_insert_with(|| Tool {
            status: Status::Running,
            kind: ItemKind::Tool {
                tool: ToolKind::Other {
                    name: "tool".to_owned(),
                    input: None,
                },
                title: None,
                output: None,
                exit_code: None,
                approval: None,
            },
            lifetime: Lifetime::Turn,
            backgrounded: false,
        });
        if let ItemKind::Tool {
            tool,
            title,
            output,
            exit_code,
            ..
        } = &mut entry.kind
        {
            if (call.kind.is_some()
                || call.raw_input.is_some()
                || call.locations.is_some()
                || call.content.is_some())
                && let Some(kind) = tool_kind(call, tool, &self.servers)
            {
                *tool = kind;
            }
            if let Some(label) = label(call, tool) {
                *title = Some(label.to_owned());
            }
            if let Some(text) = output_text(call) {
                *output = Some(Output::from_text(&text));
            }
            if let Some(code) = call.raw_output.as_ref().and_then(|raw| {
                EXIT_KEYS
                    .iter()
                    .find_map(|key| raw.get(*key).and_then(Value::as_i64))
            }) {
                *exit_code = i32::try_from(code).ok();
            }
        }
        entry.lifetime = lifetime(call, entry.lifetime);
        if let Some(status) = status {
            entry.status = entry.status.advance(status);
        }
    }

    fn event(&self, key: &str) -> EngineEvent {
        let tool = &self.tools[key];
        EngineEvent::Item {
            key: key.to_owned(),
            parent: None,
            status: tool.status,
            kind: tool.kind.clone(),
        }
    }
}

fn lifetime(call: &Call, current: Lifetime) -> Lifetime {
    if current == Lifetime::Schedule
        || call
            .title
            .as_deref()
            .is_some_and(|title| SCHEDULE_TITLES.contains(&title))
    {
        return Lifetime::Schedule;
    }
    let daemon = call.raw_input.as_ref().map(|input| {
        DAEMON_KEYS
            .iter()
            .any(|key| input.get(*key).and_then(Value::as_bool) == Some(true))
    });
    match (call.kind, current, daemon) {
        (Some(WireKind::Execute) | None, Lifetime::Command | Lifetime::Daemon, Some(true))
        | (Some(WireKind::Execute), _, Some(true)) => Lifetime::Daemon,
        (Some(WireKind::Execute) | None, Lifetime::Command | Lifetime::Daemon, Some(false))
        | (Some(WireKind::Execute), Lifetime::Turn, Some(false) | None) => Lifetime::Command,
        (_, current, _) => current,
    }
}

fn text_item(text: Text, status: Status, phase: Phase) -> EngineEvent {
    EngineEvent::Item {
        key: text.key,
        parent: None,
        status,
        kind: ItemKind::AssistantMessage {
            text: text.body.into(),
            phase,
        },
    }
}

fn command(command: Command) -> artisan_api::SlashCommand {
    artisan_api::SlashCommand {
        name: command.name,
        description: command.description,
        hint: command.input.and_then(|input| input.hint),
    }
}

const fn tool_status(status: ToolStatus) -> Status {
    match status {
        ToolStatus::Pending | ToolStatus::InProgress => Status::Running,
        ToolStatus::Completed => Status::Done,
        ToolStatus::Failed => Status::Failed,
    }
}

const fn decision(kind: OptionKind) -> Decision {
    match kind {
        OptionKind::AllowOnce => Decision::AllowOnce,
        OptionKind::AllowAlways => Decision::AllowAlways,
        OptionKind::RejectOnce => Decision::DenyOnce,
        OptionKind::RejectAlways => Decision::DenyAlways,
    }
}

fn preferred(options: &[PermissionOption]) -> Option<&PermissionOption> {
    [OptionKind::AllowOnce, OptionKind::AllowAlways]
        .into_iter()
        .find_map(|kind| options.iter().find(|option| option.kind == kind))
}

fn reply(pending: &Pending, questions: &[Question], answer: &Answer) -> Result<Value, String> {
    match (pending, answer) {
        (Pending::Permission { .. }, Answer::Approval { decision })
            if *decision == Decision::Cancelled =>
        {
            Ok(dismissed())
        }
        (Pending::Permission { options, .. }, Answer::Approval { decision }) => options
            .iter()
            .find(|option| self::decision(option.kind) == *decision)
            .map(|option| selected(&option.option_id))
            .ok_or_else(|| "Antigravity didn't offer that decision".to_owned()),
        (Pending::Form { other_keys, .. }, Answer::Question { answers }) => {
            form_reply(other_keys, questions, answers)
        }
        (Pending::Permission { .. }, Answer::Question { .. })
        | (Pending::Form { .. }, Answer::Approval { .. }) => {
            Err("That answer doesn't fit what Antigravity asked".to_owned())
        }
    }
}

fn form_reply(
    other_keys: &[Option<String>],
    questions: &[Question],
    answers: &[Option<QuestionAnswer>],
) -> Result<Value, String> {
    if answers.len() != questions.len() || other_keys.len() != questions.len() {
        return Err("The answers don't match Antigravity's questions".to_owned());
    }
    if answers.iter().all(Option::is_none) {
        return Ok(withdrawn());
    }
    let mut content = serde_json::Map::new();
    for ((other, question), answer) in other_keys.iter().zip(questions).zip(answers) {
        question
            .validate_answer(answer.as_ref())
            .map_err(str::to_owned)?;
        match answer {
            None => {}
            Some(QuestionAnswer::Choices { ids }) => {
                let ids = ids.inline().ok_or("submitted choices must be inline")?;
                let value = if question.multi_select {
                    Value::from(ids.to_vec())
                } else {
                    Value::from(ids.first().ok_or("no choice was selected")?.clone())
                };
                content.insert(question.id.clone(), value);
            }
            Some(QuestionAnswer::Text { text }) => {
                let has_choices = question
                    .options
                    .inline()
                    .is_some_and(|options| !options.is_empty());
                let key = match (other, has_choices) {
                    (Some(other), _) => other.clone(),
                    (None, false) => question.id.clone(),
                    (None, true) => {
                        return Err(
                            "Antigravity only accepts one of the offered answers".to_owned()
                        );
                    }
                };
                content.insert(key, Value::from(text.clone()));
            }
        }
    }
    Ok(submitted(content))
}

fn questions(request: &FormRequest) -> Result<(Vec<Question>, OtherKeys), String> {
    let properties = &request.requested_schema.properties;
    let mut questions = Vec::new();
    let mut other_keys = Vec::new();
    for (key, raw) in properties {
        if key
            .strip_suffix(OTHER_SUFFIX)
            .is_some_and(|base| properties.contains_key(base))
        {
            continue;
        }
        let property: FormProperty = serde_json::from_value(raw.clone()).map_err(|error| {
            format!("Antigravity asked field {key} in a shape Artisan can't show: {error}")
        })?;
        let multi = property.kind.as_deref() == Some("array");
        let listed = if multi {
            property.items.as_deref().cloned().unwrap_or_default()
        } else {
            property.clone()
        };
        let mut options: Vec<QuestionOption> = listed
            .one_of
            .iter()
            .chain(&listed.any_of)
            .map(|choice| QuestionOption {
                id: choice.value.clone(),
                label: choice.title.clone().unwrap_or_else(|| choice.value.clone()),
                description: None,
            })
            .collect();
        if options.is_empty() {
            options = listed
                .values
                .iter()
                .map(|value| QuestionOption {
                    id: value.clone(),
                    label: value.clone(),
                    description: None,
                })
                .collect();
        }
        let other =
            Some(format!("{key}{OTHER_SUFFIX}")).filter(|other| properties.contains_key(other));
        let text = property
            .title
            .clone()
            .or_else(|| property.description.clone())
            .or_else(|| request.message.clone())
            .unwrap_or_else(|| key.clone());
        questions.push(Question {
            id: key.clone(),
            header: None,
            text: text.into(),
            multi_select: multi,
            options: options.into(),
        });
        other_keys.push(other);
    }
    if questions.is_empty() {
        return Err("Antigravity asked a form with no questions".to_owned());
    }
    Ok((questions, other_keys))
}

fn field<'a>(raw: Option<&'a Value>, keys: &[&str]) -> Option<&'a str> {
    let raw = raw?;
    keys.iter()
        .find_map(|key| raw.get(*key).and_then(Value::as_str))
        .filter(|value| !value.trim().is_empty())
}

fn label<'a>(call: &'a Call, tool: &ToolKind) -> Option<&'a str> {
    let input = call.raw_input.as_ref();
    let title = call
        .title
        .as_deref()
        .filter(|title| !title.trim().is_empty());
    match (call.kind, tool) {
        (_, ToolKind::Mcp { server, .. }) if server == crate::ARTISAN_MCP => None,
        (_, ToolKind::Mcp { .. }) => field(input, &SUMMARY_KEYS),
        (Some(WireKind::Execute), _) => field(input, &SUMMARY_KEYS)
            .or_else(|| title.filter(|title| Some(*title) != field(input, &COMMAND_KEYS))),
        _ => title,
    }
}

fn mcp_call<'a>(name: &'a str, servers: &'a [String]) -> Option<(&'a str, &'a str)> {
    let rest = name.strip_prefix(MCP_PREFIX)?;
    servers
        .iter()
        .filter_map(|server| {
            let tool = rest.strip_prefix(server.as_str())?.strip_prefix('_')?;
            Some((server.as_str(), tool))
        })
        .max_by_key(|(server, _)| server.len())
        .or_else(|| rest.split_once('_'))
        .filter(|(server, tool)| !server.is_empty() && !tool.is_empty())
}

fn first_path(call: &Call) -> Option<String> {
    call.locations
        .as_ref()
        .and_then(|locations| locations.first())
        .map(|location| location.path.clone())
        .or_else(|| field(call.raw_input.as_ref(), &PATH_KEYS).map(str::to_owned))
}

fn approval_request(call: &Call) -> ApprovalRequest {
    match call.kind {
        Some(WireKind::Execute) => ApprovalRequest::Command {
            command: field(call.raw_input.as_ref(), &COMMAND_KEYS)
                .or(call.title.as_deref())
                .unwrap_or("a command")
                .to_owned()
                .into(),
            cwd: field(call.raw_input.as_ref(), &CWD_KEYS).map(str::to_owned),
        },
        Some(WireKind::Edit | WireKind::Delete | WireKind::Move) => ApprovalRequest::FileChange,
        _ => ApprovalRequest::Action {
            description: call
                .title
                .clone()
                .unwrap_or_else(|| "Antigravity wants to use a tool".to_owned())
                .into(),
        },
    }
}

fn tool_kind(call: &Call, current: &ToolKind, servers: &[String]) -> Option<ToolKind> {
    let input = call.raw_input.as_ref();
    let name = || {
        call.name
            .clone()
            .or_else(|| call.title.clone())
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| "tool".to_owned())
    };
    let shown_input = || {
        input
            .filter(|input| input.as_object().is_none_or(|fields| !fields.is_empty()))
            .map(|input| input.to_string().into())
    };
    let other = || match call
        .name
        .as_deref()
        .and_then(|name| mcp_call(name, servers))
    {
        Some((server, tool)) => ToolKind::Mcp {
            server: server.to_owned(),
            tool: tool.to_owned(),
            input: shown_input(),
        },
        None => ToolKind::Other {
            name: name(),
            input: shown_input(),
        },
    };
    let kind = match call.kind {
        Some(WireKind::Execute) => match field(input, &COMMAND_KEYS) {
            Some(command) => ToolKind::Shell {
                command: command.to_owned().into(),
                cwd: field(input, &CWD_KEYS).map(str::to_owned),
                background: false,
                watch: false,
            },
            None => other(),
        },
        Some(WireKind::Read) => match first_path(call) {
            Some(path) => ToolKind::Read { path, range: None },
            None => other(),
        },
        Some(WireKind::Edit | WireKind::Delete | WireKind::Move) => {
            let changes = changes(call);
            if changes.is_empty() {
                other()
            } else {
                ToolKind::Edit {
                    changes: changes.into(),
                }
            }
        }
        Some(WireKind::Search) => ToolKind::Search {
            pattern: field(input, &PATTERN_KEYS).unwrap_or_default().to_owned(),
            path: first_path(call),
            mode: SearchMode::Grep,
        },
        Some(WireKind::Fetch) => match field(input, &URL_KEYS) {
            Some(url) => ToolKind::WebFetch {
                url: url.to_owned(),
            },
            None => ToolKind::WebSearch {
                query: field(input, &PATTERN_KEYS).map_or_else(name, str::to_owned),
            },
        },
        Some(WireKind::Think | WireKind::SwitchMode | WireKind::Other) | None
            if matches!(current, ToolKind::Mcp { .. }) && call.name.is_none() =>
        {
            return None;
        }
        Some(WireKind::Think | WireKind::SwitchMode | WireKind::Other) => other(),
        None if matches!(current, ToolKind::Other { .. } | ToolKind::Mcp { .. }) => other(),
        None => return None,
    };
    Some(kind)
}

fn changes(call: &Call) -> Vec<FileChange> {
    let op = match call.kind {
        Some(WireKind::Delete) => FileOp::Delete,
        _ => FileOp::Modify,
    };
    let diffs: Vec<FileChange> = call
        .content
        .iter()
        .flatten()
        .filter_map(|content| match content {
            ToolContent::Diff {
                path,
                old_text,
                new_text,
            } => Some(FileChange {
                path: path.clone(),
                op: match (old_text, new_text) {
                    (None, Some(_)) => FileOp::Add,
                    (_, None) => FileOp::Delete,
                    (Some(_), Some(_)) => op.clone(),
                },
                diff: Some(
                    crate::native::diff(
                        old_text.as_deref().unwrap_or(""),
                        new_text.as_deref().unwrap_or(""),
                    )
                    .into(),
                ),
            }),
            ToolContent::Content { .. } | ToolContent::Terminal { .. } | ToolContent::Other => None,
        })
        .collect();
    if !diffs.is_empty() {
        return diffs;
    }
    call.locations
        .iter()
        .flatten()
        .map(|location| FileChange {
            path: location.path.clone(),
            op: op.clone(),
            diff: None,
        })
        .collect()
}

fn command_output(text: &str) -> &str {
    text.split_once(COMMAND_OUTPUT)
        .map_or(text, |(_, output)| output)
}

fn compaction_item(
    key: &str,
    status: Status,
    tokens_before: Option<u64>,
    tokens_after: Option<u64>,
) -> EngineEvent {
    EngineEvent::Item {
        key: key.to_owned(),
        parent: None,
        status,
        kind: ItemKind::Compaction {
            summary: None,
            tokens_before,
            tokens_after,
            switch: None,
        },
    }
}

fn output_text(call: &Call) -> Option<String> {
    if let Some(text) = field(call.raw_output.as_ref(), &OUTPUT_KEYS) {
        return Some(command_output(text).to_owned());
    }
    let texts: Vec<&str> = call
        .content
        .iter()
        .flatten()
        .filter_map(|content| match content {
            ToolContent::Content { content } => content.text(),
            ToolContent::Diff { .. } | ToolContent::Terminal { .. } | ToolContent::Other => None,
        })
        .collect();
    (!texts.is_empty()).then(|| texts.join("\n"))
}

fn track(record: &Spawned) -> Track {
    let conversation = record.conversation.clone();
    match &record.life {
        Life::Working => Track::Working {
            conversation,
            activity: record.activity,
        },
        Life::Reported { report } => Track::Reported {
            conversation,
            report: report.clone(),
        },
        Life::Killed => Track::Killed { conversation },
    }
}
