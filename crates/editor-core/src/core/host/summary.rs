use super::{HostCompletion, HostData, HostEvent, HostMessage};
use crate::core::{client::CallError, delivery::DeliverySender, runtime::AbortOnDropHandle};
use artisan_api::{
    Collection, EngineId, Envelope, Event, InspectorAgent, InspectorSummary, InspectorTerminal,
    InspectorWorkflow, Item, ItemId, ItemKind, NoticeKind, OutlineEntry, PlanStep, Run,
    SenderMachine, Seq, Status, TextContent, ThreadEdits, ThreadId, ThreadQuestionnaire, ToolBody,
    ToolKind,
};
use std::sync::Arc;

#[derive(Debug)]
pub struct ThreadSummary {
    pub value: Option<Arc<InspectorSummary>>,
    pub outline: Arc<[OutlineEntry]>,
    pub loading: bool,
    pub error: Option<crate::core::Problem>,
}

impl Default for ThreadSummary {
    fn default() -> Self {
        Self {
            value: None,
            outline: Arc::from([]),
            loading: false,
            error: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SummaryChange {
    Work,
    Questions,
    Outline,
    Problem,
}

struct Shown {
    value: Option<Arc<InspectorSummary>>,
    outline: Arc<[OutlineEntry]>,
    problem: bool,
}

struct Request {
    generation: u64,
    arrived: Vec<(Seq, Fact)>,
    _task: AbortOnDropHandle<()>,
}

pub(super) struct Observed {
    thread: ThreadId,
    view: ThreadSummary,
    latest: Seq,
    standing: Standing,
    request: Option<Request>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Standing {
    Current,
    TotalsBehind,
    Stale,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct RunningAgent {
    id: ItemId,
    status: Status,
    description: TextContent,
    label: Option<String>,
    engine: Option<EngineId>,
    model: Option<String>,
    thread: Option<ThreadId>,
    machine: Option<SenderMachine>,
    background: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Fact {
    Terminal(InspectorTerminal),
    Workflow(InspectorWorkflow),
    Agent(RunningAgent),
    Question(ThreadQuestionnaire),
    Ended(ItemId),
    Moved { id: ItemId, status: Status },
    Prompt { id: ItemId, outlined: bool },
    Plan(Collection<PlanStep>),
    RunSettled,
    Goal,
    Edited { during_turn: bool },
    Edits(ThreadEdits),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Folded {
    Unchanged,
    Changed,
    BehindUntilTurnEnds,
    Unknown,
}

impl Fact {
    #[expect(
        clippy::too_many_lines,
        reason = "one exhaustive list of the item kinds the summary shows"
    )]
    fn of_item(item: &Item, run_live: bool, edits: Option<&ThreadEdits>) -> Option<Self> {
        let live = matches!(item.status, Status::Running | Status::AwaitingUser);
        match &item.kind {
            ItemKind::Tool {
                tool:
                    ToolKind::Shell {
                        command,
                        cwd,
                        background,
                        watch,
                    },
                ..
            } if live => Some(Self::Terminal(InspectorTerminal {
                id: item.id.clone(),
                command: match command {
                    ToolBody::Full(text) => text.clone(),
                    ToolBody::Elided { shown, .. } => shown.as_str().into(),
                },
                cwd: cwd.clone(),
                status: item.status,
                background: *background || (item.run_id.is_some() && !run_live),
                watch: *watch,
            })),
            ItemKind::Tool {
                tool: ToolKind::Workflow { name, progress, .. },
                ..
            } if live => Some(Self::Workflow(InspectorWorkflow {
                id: item.id.clone(),
                name: name.clone(),
                status: item.status,
                progress: progress.clone(),
            })),
            ItemKind::Agent {
                description,
                model,
                background,
                label,
                engine,
                thread,
                machine,
                ..
            } if live => Some(Self::Agent(RunningAgent {
                id: item.id.clone(),
                status: item.status,
                description: description.clone(),
                label: label.clone(),
                engine: *engine,
                model: model.clone(),
                thread: thread.clone(),
                machine: machine.clone(),
                background: *background || (item.run_id.is_some() && !run_live),
            })),
            ItemKind::Question {
                questions,
                answers: None,
                ..
            } if item.status == Status::AwaitingUser => Some(Self::Question(ThreadQuestionnaire {
                id: item.id.clone(),
                questions: questions.clone(),
            })),
            ItemKind::Tool {
                tool: ToolKind::Shell { .. } | ToolKind::Workflow { .. },
                ..
            }
            | ItemKind::Agent { .. }
            | ItemKind::Question { .. } => Some(Self::Ended(item.id.clone())),
            ItemKind::Tool {
                tool: ToolKind::Edit { .. },
                ..
            } => (edits.is_none() && !live).then_some(Self::Edited {
                during_turn: run_live,
            }),
            ItemKind::UserMessage {
                steer, from_agent, ..
            } => Some(Self::Prompt {
                id: item.id.clone(),
                outlined: item.parent_id.is_none()
                    && from_agent.is_none()
                    && !(*steer && item.run_id.is_some()),
            }),
            ItemKind::Plan { steps, .. } => {
                item.parent_id.is_none().then(|| Self::Plan(steps.clone()))
            }
            ItemKind::Notice {
                kind: NoticeKind::Goal { .. },
                ..
            } => item.parent_id.is_none().then_some(Self::Goal),
            ItemKind::Tool {
                tool:
                    ToolKind::AgentMessage { .. }
                    | ToolKind::Agents { .. }
                    | ToolKind::Read { .. }
                    | ToolKind::Search { .. }
                    | ToolKind::WebFetch { .. }
                    | ToolKind::WebSearch { .. }
                    | ToolKind::Mcp { .. }
                    | ToolKind::ViewImage { .. }
                    | ToolKind::Other { .. },
                ..
            }
            | ItemKind::AssistantMessage { .. }
            | ItemKind::Image { .. }
            | ItemKind::Compaction { .. }
            | ItemKind::Notice { .. }
            | ItemKind::Error { .. } => None,
        }
    }

    fn fold(&self, view: &mut ThreadSummary) -> Folded {
        let Some(value) = &mut view.value else {
            return match self {
                Self::Edits(_) => Folded::Unchanged,
                Self::Terminal(_)
                | Self::Workflow(_)
                | Self::Agent(_)
                | Self::Question(_)
                | Self::Ended(_)
                | Self::Moved { .. }
                | Self::Prompt { .. }
                | Self::Plan(_)
                | Self::RunSettled
                | Self::Goal
                | Self::Edited { .. } => Folded::Unknown,
            };
        };
        match self {
            Self::Terminal(terminal) => {
                let mut terminal = terminal.clone();
                let index = value
                    .terminals
                    .iter()
                    .position(|shown| shown.id == terminal.id);
                match index {
                    Some(index) => {
                        let shown = &value.terminals[index];
                        if covers(&shown.command, &terminal.command) {
                            terminal.command = shown.command.clone();
                        }
                        if *shown == terminal {
                            return Folded::Unchanged;
                        }
                        Arc::make_mut(value).terminals[index] = terminal;
                    }
                    None => Arc::make_mut(value).terminals.insert(0, terminal),
                }
                Folded::Changed
            }
            Self::Workflow(workflow) => {
                let index = value
                    .workflows
                    .iter()
                    .position(|shown| shown.id == workflow.id);
                match index {
                    Some(index) if value.workflows[index] == *workflow => return Folded::Unchanged,
                    Some(index) => Arc::make_mut(value).workflows[index] = workflow.clone(),
                    None => Arc::make_mut(value).workflows.insert(0, workflow.clone()),
                }
                Folded::Changed
            }
            Self::Question(question) => {
                let index = value
                    .questions
                    .iter()
                    .position(|shown| shown.id == question.id);
                match index {
                    Some(index) if value.questions[index] == *question => return Folded::Unchanged,
                    Some(index) => Arc::make_mut(value).questions[index] = question.clone(),
                    None => Arc::make_mut(value).questions.push(question.clone()),
                }
                Folded::Changed
            }
            Self::Agent(agent) => known(value.agents.iter().any(|shown| agent.is(shown))),
            Self::Ended(id) => end(value, id),
            Self::Moved { id, status } if status.is_terminal() => end(value, id),
            Self::Moved { id, status } => move_to(value, id, *status),
            Self::Prompt { id, outlined } => {
                known(view.outline.iter().any(|entry| entry.id == *id) == *outlined)
            }
            Self::Plan(steps) => known(value.plan == *steps),
            Self::RunSettled => settle(value),
            Self::Edited { during_turn: true } => Folded::BehindUntilTurnEnds,
            Self::Edits(edits) => {
                let edits = edits.clone().totals();
                if value.edits == edits {
                    return Folded::Unchanged;
                }
                Arc::make_mut(value).edits = edits;
                Folded::Changed
            }
            Self::Goal | Self::Edited { during_turn: false } => Folded::Unknown,
        }
    }
}

impl RunningAgent {
    fn is(&self, shown: &InspectorAgent) -> bool {
        shown.id == self.id
            && shown.status == self.status
            && shown.description == self.description
            && shown.model == self.model
            && shown.thread == self.thread
            && shown.machine == self.machine
            && shown.background == self.background
            && self
                .label
                .as_ref()
                .is_none_or(|label| label.is_empty() || *label == shown.label)
            && self
                .engine
                .is_none_or(|engine| shown.engine == Some(engine))
    }
}

fn covers(whole: &TextContent, line: &TextContent) -> bool {
    match (whole, line) {
        (TextContent::Stored(_), _) => true,
        (TextContent::Inline(whole), TextContent::Inline(line)) => whole.contains(line.as_str()),
        (TextContent::Inline(_), TextContent::Stored(_)) => false,
    }
}

const fn known(shown: bool) -> Folded {
    if shown {
        Folded::Unchanged
    } else {
        Folded::Unknown
    }
}

fn lists(value: &InspectorSummary, id: &ItemId) -> bool {
    value.terminals.iter().any(|shown| shown.id == *id)
        || value.workflows.iter().any(|shown| shown.id == *id)
        || value.agents.iter().any(|shown| shown.id == *id)
        || value.questions.iter().any(|shown| shown.id == *id)
}

fn end(value: &mut Arc<InspectorSummary>, id: &ItemId) -> Folded {
    if !lists(value, id) {
        return Folded::Unchanged;
    }
    let value = Arc::make_mut(value);
    value.terminals.retain(|shown| shown.id != *id);
    value.workflows.retain(|shown| shown.id != *id);
    value.agents.retain(|shown| shown.id != *id);
    value.questions.retain(|shown| shown.id != *id);
    Folded::Changed
}

fn move_to(value: &mut Arc<InspectorSummary>, id: &ItemId, status: Status) -> Folded {
    let waiting = status == Status::AwaitingUser;
    if !lists(value, id) {
        return known(!waiting);
    }
    let mut moved = InspectorSummary::clone(value);
    if !waiting {
        moved.questions.retain(|shown| shown.id != *id);
    }
    for shown in &mut moved.terminals {
        if shown.id == *id {
            shown.status = status;
        }
    }
    for shown in &mut moved.workflows {
        if shown.id == *id {
            shown.status = status;
        }
    }
    for shown in &mut moved.agents {
        if shown.id == *id {
            shown.status = status;
        }
    }
    if moved == **value {
        return Folded::Unchanged;
    }
    *value = Arc::new(moved);
    Folded::Changed
}

fn settle(value: &mut Arc<InspectorSummary>) -> Folded {
    if value.terminals.iter().all(|shown| shown.background)
        && value.agents.iter().all(|shown| shown.background)
    {
        return Folded::Unchanged;
    }
    let value = Arc::make_mut(value);
    for terminal in &mut value.terminals {
        terminal.background = true;
    }
    for agent in &mut value.agents {
        agent.background = true;
    }
    Folded::Changed
}

impl Observed {
    fn new(thread: ThreadId) -> Self {
        Self {
            thread,
            view: ThreadSummary::default(),
            latest: 0,
            standing: Standing::Stale,
            request: None,
        }
    }

    fn follow(&mut self, fact: &Fact) -> bool {
        let folded = fact.fold(&mut self.view);
        let turn_ended = *fact == Fact::RunSettled;
        let (standing, asks) = match folded {
            Folded::Unknown => (Standing::Stale, true),
            Folded::BehindUntilTurnEnds => (self.standing.max(Standing::TotalsBehind), false),
            Folded::Unchanged | Folded::Changed
                if turn_ended && self.standing != Standing::Current =>
            {
                (Standing::Stale, true)
            }
            Folded::Unchanged | Folded::Changed => (self.standing, false),
        };
        self.standing = standing;
        asks
    }

    fn learn(&mut self, seq: Seq, fact: Fact) {
        if self
            .view
            .value
            .as_ref()
            .is_some_and(|value| value.revision >= seq)
        {
            return;
        }
        self.latest = self.latest.max(seq);
        if self.follow(&fact) {
            self.view.error = None;
        }
        if let Some(request) = &mut self.request {
            request.arrived.push((seq, fact));
        }
    }

    fn accept(&mut self, mut value: InspectorSummary, arrived: &[(Seq, Fact)]) {
        let outline_kept = value.outline_revision > 0
            && self
                .view
                .value
                .as_ref()
                .is_some_and(|previous| previous.outline_revision == value.outline_revision);
        let outline = std::mem::take(&mut value.outline);
        if !outline_kept {
            self.view.outline = Arc::from(outline);
        }
        let revision = value.revision;
        self.view.value = Some(Arc::new(value));
        self.standing = Standing::Current;
        for (_, fact) in arrived.iter().filter(|(seq, _)| *seq > revision) {
            self.follow(fact);
        }
    }

    fn refuse(&mut self, problem: crate::core::Problem) {
        let asked_again = self.standing == Standing::Stale;
        self.standing = Standing::Stale;
        self.view.error = (!asked_again).then_some(problem);
    }

    fn start(
        &mut self,
        generation: u64,
        client: crate::core::ForgeClient,
        sender: DeliverySender<HostMessage>,
    ) {
        let asked_at = self.latest;
        let previous = self.view.value.clone();
        let thread = self.thread.clone();
        let task = crate::core::runtime::runtime().spawn(async move {
            let result = client.inspector(&thread, previous.as_deref()).await;
            sender
                .map(HostMessage::completion)
                .offer(HostCompletion::Summary(
                    thread, generation, asked_at, result,
                ))
                .await;
        });
        self.view.loading = true;
        self.standing = Standing::Current;
        self.request = Some(Request {
            generation,
            arrived: Vec::new(),
            _task: AbortOnDropHandle::new(task),
        });
    }

    fn drop_request(&mut self) {
        self.request = None;
        self.view.loading = false;
        self.standing = Standing::Stale;
    }
}

impl ThreadSummary {
    fn shown(&self) -> Shown {
        Shown {
            value: self.value.clone(),
            outline: Arc::clone(&self.outline),
            problem: self.error.is_some(),
        }
    }

    fn changes_since(&self, before: &Shown) -> Vec<SummaryChange> {
        let (work, questions) = match (&before.value, &self.value) {
            (None, None) => (false, false),
            (Some(before), Some(now)) if Arc::ptr_eq(before, now) => (false, false),
            (Some(before), Some(now)) => (
                !shows_the_same_work(before, now),
                before.questions != now.questions,
            ),
            (None, Some(_)) | (Some(_), None) => (true, true),
        };
        [
            (SummaryChange::Work, work),
            (SummaryChange::Questions, questions),
            (
                SummaryChange::Outline,
                !Arc::ptr_eq(&before.outline, &self.outline) && before.outline != self.outline,
            ),
            (
                SummaryChange::Problem,
                before.problem != self.error.is_some(),
            ),
        ]
        .into_iter()
        .filter_map(|(change, changed)| changed.then_some(change))
        .collect()
    }
}

#[expect(
    clippy::unneeded_field_pattern,
    reason = "a new summary field has to be sorted into the change it causes"
)]
fn shows_the_same_work(previous: &InspectorSummary, value: &InspectorSummary) -> bool {
    let InspectorSummary {
        goal,
        questions: _,
        revision: _,
        terminals,
        agents,
        workflows,
        plan,
        edits,
        outline: _,
        outline_revision: _,
    } = value;
    previous.goal == *goal
        && previous.terminals == *terminals
        && previous.agents == *agents
        && previous.workflows == *workflows
        && previous.plan == *plan
        && previous.edits == *edits
}

impl HostData {
    pub fn thread_summary(&self, thread: &ThreadId) -> Option<&ThreadSummary> {
        self.summary
            .as_ref()
            .filter(|summary| &summary.thread == thread)
            .map(|summary| &summary.view)
    }

    pub fn load_thread_summary(&mut self, thread: &ThreadId, retry: bool) {
        if !self.is_live() {
            return;
        }
        let Some(summary) = self
            .summary
            .as_mut()
            .filter(|summary| &summary.thread == thread)
        else {
            return;
        };
        if summary.request.is_some()
            || (!retry && (summary.view.error.is_some() || summary.standing != Standing::Stale))
        {
            return;
        }
        self.summary_generation = self.summary_generation.wrapping_add(1);
        let before = summary.view.shown();
        summary.view.error = None;
        summary.start(
            self.summary_generation,
            self.client.clone(),
            self.delivery.sender(),
        );
        let changes = summary.view.changes_since(&before);
        self.report_summary(thread, changes);
    }

    fn report_summary(&self, thread: &ThreadId, changes: Vec<SummaryChange>) {
        for change in changes {
            self.pending_events.push(HostEvent::ThreadSummaryChanged {
                thread_id: thread.clone(),
                change,
            });
        }
    }

    pub(super) fn refresh_stale_summary(&mut self) {
        if let Some(thread) = self
            .summary
            .as_ref()
            .filter(|summary| summary.standing == Standing::Stale)
            .map(|summary| summary.thread.clone())
        {
            self.load_thread_summary(&thread, false);
        }
    }

    pub(super) fn reset_thread_summary(&mut self) {
        self.summary = self.observed.borrow().clone().map(Observed::new);
        self.refresh_stale_summary();
    }

    pub(super) fn summary_connection_changed(&mut self) {
        let Some(summary) = self.summary.as_mut() else {
            return;
        };
        summary.drop_request();
        let thread = summary.thread.clone();
        self.load_thread_summary(&thread, true);
    }

    pub(super) fn follow_thread_summary(&mut self, envelope: &Envelope) {
        let Envelope {
            seq, edits, event, ..
        } = envelope;
        let fact = match event {
            Event::Item { item } => Fact::of_item(item, self.runs_item(item), edits.as_ref()),
            Event::ItemState { id, status, .. } => Some(Fact::Moved {
                id: id.clone(),
                status: *status,
            }),
            Event::Run { run } => {
                (!run.status().is_live() && self.latest_run(run)).then_some(Fact::RunSettled)
            }
            Event::Hello { .. }
            | Event::Project { .. }
            | Event::Thread { .. }
            | Event::ThreadRemoved { .. }
            | Event::RunUsage { .. }
            | Event::Setting { .. }
            | Event::Live { .. }
            | Event::Suggestion { .. }
            | Event::Engine { .. }
            | Event::EngineInstall { .. }
            | Event::EngineUsage { .. }
            | Event::EngineDiscovery { .. }
            | Event::EngineSignIn { .. }
            | Event::EditorCall { .. }
            | Event::Browsers { .. }
            | Event::Activity { .. }
            | Event::SettledThreads { .. }
            | Event::Reset => None,
        };
        let facts: Vec<Fact> = fact
            .into_iter()
            .chain(edits.clone().map(Fact::Edits))
            .collect();
        let (false, Some(seq), Some(thread)) = (facts.is_empty(), *seq, event.thread_id()) else {
            return;
        };
        let Some(summary) = self
            .summary
            .as_mut()
            .filter(|summary| &summary.thread == thread)
        else {
            return;
        };
        let before = summary.view.shown();
        for fact in facts {
            summary.learn(seq, fact);
        }
        let changes = summary.view.changes_since(&before);
        self.report_summary(thread, changes);
    }

    fn runs_item(&self, item: &Item) -> bool {
        self.runs
            .get(&item.thread_id)
            .is_some_and(|run| item.run_id.as_ref() == Some(&run.id) && run.status().is_live())
    }

    fn latest_run(&self, run: &Run) -> bool {
        self.runs
            .get(&run.thread_id)
            .is_none_or(|known| known.id == run.id || known.started_at <= run.started_at)
    }

    pub(super) fn finish_summary(
        &mut self,
        thread: &ThreadId,
        generation: u64,
        asked_at: Seq,
        result: Result<InspectorSummary, CallError>,
    ) {
        let Some(summary) = self.summary.as_mut().filter(|summary| {
            summary.thread == *thread
                && summary
                    .request
                    .as_ref()
                    .is_some_and(|request| request.generation == generation)
        }) else {
            return;
        };
        let request = summary
            .request
            .take()
            .expect("invariant: the summary request was matched by its generation");
        summary.view.loading = false;
        let before = summary.view.shown();
        match result {
            Ok(value) if value.revision < asked_at => {
                summary.refuse(crate::core::Problem::new(
                    "Forge returned thread details older than its latest update. Try again to refresh them.",
                ));
            }
            Ok(value) => summary.accept(value, &request.arrived),
            Err(error) => summary.refuse(crate::core::Problem::calling_forge(
                "Couldn't load thread details.",
                &error,
            )),
        }
        let changes = summary.view.changes_since(&before);
        self.report_summary(thread, changes);
    }
}
