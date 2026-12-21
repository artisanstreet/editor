use crate::inspector::InspectorAction;
use artisan_api::{
    Collection, InspectorWorkflow, PlanStep, StepStatus, TextContent, ThreadGoal, ThreadGoalState,
    WorkflowAgent, WorkflowAgentState, WorkflowProgress,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    Plain,
    Pending,
    Active,
    Done,
    Failed,
    Cancelled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Depth {
    Step,
    Nested,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hint {
    pub title: String,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    pub text: String,
    pub mark: Mark,
    pub depth: Depth,
    pub hint: Option<Hint>,
    pub opens: Option<InspectorAction>,
}

impl Step {
    fn new(text: impl Into<String>, mark: Mark) -> Self {
        Self {
            text: text.into(),
            mark,
            depth: Depth::Step,
            hint: None,
            opens: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Section {
    pub key: String,
    pub title: String,
    pub steps: Vec<Step>,
}

#[must_use]
pub fn sections(
    goal: Option<&ThreadGoal>,
    plan: &Collection<PlanStep>,
    workflows: &[InspectorWorkflow],
) -> Vec<Section> {
    goal.map(goal_section)
        .into_iter()
        .chain(checklist_section(plan))
        .chain(workflows.iter().map(workflow_section))
        .collect()
}

fn goal_section(goal: &ThreadGoal) -> Section {
    let summary = goal
        .summary
        .lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or_default()
        .trim()
        .to_owned();
    let objective = match &goal.objective {
        TextContent::Inline(text) if !text.trim().is_empty() => text.trim().to_owned(),
        TextContent::Inline(_) | TextContent::Stored(_) => summary.clone(),
    };
    let title = goal_title(goal);
    let mut step = Step::new(summary, Mark::Plain);
    step.hint = Some(Hint {
        title: title.to_owned(),
        text: objective,
    });
    Section {
        key: "goal".to_owned(),
        title: "Goal".to_owned(),
        steps: vec![step],
    }
}

fn checklist_section(plan: &Collection<PlanStep>) -> Option<Section> {
    let steps = match plan {
        Collection::Inline(steps) if steps.is_empty() => return None,
        Collection::Inline(steps) => steps.iter().map(plan_step).collect(),
        Collection::Stored(_) => {
            let mut step = Step::new("Read the checklist", Mark::Pending);
            step.opens = Some(InspectorAction::OpenPlan);
            vec![step]
        }
    };
    Some(Section {
        key: "checklist".to_owned(),
        title: "Checklist".to_owned(),
        steps,
    })
}

fn plan_step(step: &PlanStep) -> Step {
    let mark = match step.status {
        StepStatus::Pending => Mark::Pending,
        StepStatus::InProgress => Mark::Active,
        StepStatus::Done => Mark::Done,
        StepStatus::Cancelled => Mark::Cancelled,
    };
    match &step.text {
        TextContent::Inline(text) => Step::new(text.trim(), mark),
        TextContent::Stored(source) => {
            let mut step = Step::new("Read step", mark);
            step.opens = Some(InspectorAction::OpenStep(source.clone()));
            step
        }
    }
}

fn workflow_section(workflow: &InspectorWorkflow) -> Section {
    let steps = workflow
        .progress
        .as_ref()
        .map_or_else(|| vec![Step::new("Starting", Mark::Active)], workflow_steps);
    Section {
        key: format!("workflow-{}", workflow.id),
        title: workflow
            .name
            .clone()
            .unwrap_or_else(|| "Workflow".to_owned()),
        steps,
    }
}

fn workflow_steps(progress: &WorkflowProgress) -> Vec<Step> {
    let mut steps = Vec::new();
    for phase in &progress.phases {
        let mark = phase_mark(&phase.agents);
        steps.push(Step::new(phase.title.clone(), mark));
        if matches!(mark, Mark::Active | Mark::Failed) {
            steps.extend(phase.agents.iter().map(|agent| {
                let mut step = agent_step(agent);
                step.depth = Depth::Nested;
                step
            }));
        }
    }
    steps.extend(progress.unphased.iter().map(agent_step));
    steps
}

fn agent_step(agent: &WorkflowAgent) -> Step {
    Step::new(agent.label.clone(), agent_mark(agent.state))
}

const fn agent_mark(state: WorkflowAgentState) -> Mark {
    match state {
        WorkflowAgentState::Queued => Mark::Pending,
        WorkflowAgentState::Running => Mark::Active,
        WorkflowAgentState::Done => Mark::Done,
        WorkflowAgentState::Failed => Mark::Failed,
        WorkflowAgentState::Cancelled => Mark::Cancelled,
    }
}

fn phase_mark(agents: &[WorkflowAgent]) -> Mark {
    let any = |state| agents.iter().any(|agent| agent.state == state);
    if agents.is_empty() {
        Mark::Pending
    } else if any(WorkflowAgentState::Running) || any(WorkflowAgentState::Queued) {
        Mark::Active
    } else if any(WorkflowAgentState::Failed) {
        Mark::Failed
    } else if any(WorkflowAgentState::Done) {
        Mark::Done
    } else {
        Mark::Cancelled
    }
}

pub(super) fn goal_title(goal: &ThreadGoal) -> &'static str {
    match goal.state {
        ThreadGoalState::Active => "Goal",
        ThreadGoalState::Paused => "Paused goal",
        ThreadGoalState::Blocked => "Blocked goal",
        ThreadGoalState::UsageLimited => "Goal waiting for usage",
        ThreadGoalState::BudgetLimited => "Goal out of budget",
    }
}
