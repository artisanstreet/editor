use artisan_api::{WorkflowAgent, WorkflowAgentState, WorkflowPhase, WorkflowProgress};
use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Entry {
    WorkflowPhase {
        index: u64,
        title: String,
    },
    WorkflowAgent {
        index: u64,
        label: String,
        state: String,
        #[serde(default, rename = "phaseIndex")]
        phase_index: Option<u64>,
    },
    #[serde(other)]
    Other,
}

pub(super) fn progress(entries: &Value) -> Result<WorkflowProgress, serde_json::Error> {
    let entries = Vec::<Entry>::deserialize(entries)?;
    let mut phases = Vec::new();
    let mut agents = Vec::new();
    for entry in entries {
        match entry {
            Entry::WorkflowPhase { index, title } => phases.push((index, title)),
            Entry::WorkflowAgent {
                index,
                label,
                state: raw,
                phase_index,
            } => agents.push((
                phase_index,
                index,
                WorkflowAgent {
                    label,
                    state: state(&raw),
                },
            )),
            Entry::Other => {}
        }
    }
    phases.sort_by_key(|(index, _)| *index);
    agents.sort_by_key(|(_, index, _)| *index);
    let mut progress = WorkflowProgress {
        phases: phases
            .iter()
            .map(|(_, title)| WorkflowPhase {
                title: title.clone(),
                agents: Vec::new(),
            })
            .collect(),
        unphased: Vec::new(),
    };
    for (phase, _, agent) in agents {
        let slot = phase
            .and_then(|phase| phases.iter().position(|(index, _)| *index == phase))
            .map(|position| &mut progress.phases[position].agents);
        match slot {
            Some(agents) => agents.push(agent),
            None => progress.unphased.push(agent),
        }
    }
    Ok(progress)
}

fn state(raw: &str) -> WorkflowAgentState {
    match raw {
        "queued" | "pending" | "waiting" => WorkflowAgentState::Queued,
        "start" | "progress" | "running" | "retry" => WorkflowAgentState::Running,
        "done" | "completed" => WorkflowAgentState::Done,
        "error" | "failed" => WorkflowAgentState::Failed,
        "cancelled" | "canceled" | "killed" | "aborted" | "skipped" => {
            WorkflowAgentState::Cancelled
        }
        unknown => {
            tracing::warn!(
                state = unknown,
                "Claude reported a workflow agent state Forge does not know; showing it as running"
            );
            WorkflowAgentState::Running
        }
    }
}
