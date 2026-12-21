mod github;
mod repository;

use super::inference::{InferenceError, infer};
use crate::{Hub, SpawnAgent, SpawnAgentError};
use artisan_api::daemon::board::{Activity, Board, Condition, Incident, Source, Trigger};
use artisan_api::daemon::{DAY, ENABLED, Initiative, Profile, Role};
use artisan_api::{
    Item, ItemId, ItemKind, ProjectId, Status, Thread, ThreadId, Timestamp, ToolKind,
};
pub(super) use github::{PollError, poll};
use sha2::{Digest as _, Sha256};

#[derive(Debug, thiserror::Error)]
pub(super) enum ObserveError {
    #[error(transparent)]
    Project(#[from] forge_store::ReadProjectError),
    #[error(transparent)]
    Board(#[from] forge_store::daemon::ReadBoardError),
    #[error(transparent)]
    Command(#[from] forge_store::ResolveTextError),
}

#[derive(Debug, thiserror::Error)]
pub(super) enum RespondError {
    #[error(transparent)]
    Project(#[from] forge_store::ReadProjectError),
    #[error(transparent)]
    ReadOutput(#[from] forge_store::ResolveTextError),
    #[error(transparent)]
    Existing(#[from] forge_store::ReadItemError),
    #[error(transparent)]
    Activity(#[from] forge_store::daemon::ActiveError),
    #[error(transparent)]
    Board(#[from] forge_store::daemon::ReadBoardError),
    #[error(transparent)]
    Save(#[from] forge_store::daemon::UpdateBoardError),
    #[error(transparent)]
    Notify(#[from] forge_store::daemon::PostError),
    #[error(transparent)]
    Classify(#[from] InferenceError),
    #[error(transparent)]
    Route(#[from] super::RouteError),
    #[error(transparent)]
    Delegate(#[from] SpawnAgentError),
    #[error(transparent)]
    Git(#[from] repository::ReadError),
}

fn safe_label(text: &str, limit: usize) -> String {
    text.chars()
        .filter(|ch| ch.is_alphanumeric() || " -_./:".contains(*ch))
        .take(limit)
        .collect()
}

fn test_command(raw: &str) -> Option<String> {
    if raw.len() > 512
        || !raw
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b" ._:-/".contains(&byte))
    {
        return None;
    }
    let words = raw.split_ascii_whitespace().collect::<Vec<_>>();
    let task = match words.as_slice() {
        ["cargo", "test", ..] => "cargo test",
        ["cargo", "nextest", "run", ..] => "cargo nextest run",
        [
            "pnpm" | "npm" | "yarn" | "bun" | "go" | "zig" | "dotnet" | "deno" | "./gradlew"
            | "gradle" | "mvn",
            "test",
            ..,
        ] => return Some(words[..2].join(" ")),
        ["npm" | "pnpm" | "yarn" | "bun", "run", "test", ..] => return Some(words[..3].join(" ")),
        ["pytest", ..] => "pytest",
        ["python" | "python3", "-m", "pytest", ..] => "python -m pytest",
        ["vitest", "run", ..] => "vitest run",
        _ => return None,
    };
    Some(task.to_owned())
}

pub(super) enum Signal {
    Raised(ProjectId, Trigger),
    Passed(ProjectId, String),
}

fn revision(trigger: &Trigger) -> &str {
    match trigger {
        Trigger::Test { revision, .. }
        | Trigger::Check { revision, .. }
        | Trigger::Review { revision, .. } => revision,
    }
}

fn fingerprint(project: &ProjectId, trigger: &Trigger) -> String {
    let (kind, label) = match trigger {
        Trigger::Test { command, .. } => ("local", command),
        Trigger::Check { name, .. } => ("check", name),
        Trigger::Review { review, .. } => ("review", review),
    };
    hex::encode(Sha256::digest(
        format!("{project}\0{kind}\0{}\0{label}", revision(trigger)).as_bytes(),
    ))
}

impl Signal {
    pub(super) fn apply(self, board: &mut Board, now: Timestamp) {
        match self {
            Self::Passed(project, command) => {
                board.pending.retain(|event|event.project!=project||!matches!(&event.trigger,Trigger::Test{command:task,..} if task==&command));
            }
            Self::Raised(project, trigger) => {
                board.seen.retain(|_, at| now.saturating_sub(*at) < DAY);
                let key = fingerprint(&project, &trigger);
                if board.seen.contains_key(&key)
                    || board.pending.iter().any(|pending| {
                        pending.project == project && fingerprint(&project, &pending.trigger) == key
                    })
                {
                    return;
                }
                if board.pending.len() >= 64 || board.seen.len() >= 512 {
                    return;
                }
                let due = if matches!(trigger, Trigger::Test { .. }) {
                    now.saturating_add(45_000)
                } else {
                    now
                };
                let id = ItemId(format!("incident-{}", ItemId::new()));
                board.pending.push_back(Incident {
                    id,
                    project,
                    due,
                    trigger,
                });
            }
        }
    }
}

fn watched(board: &Board, project: &ProjectId, condition: &Condition) -> bool {
    board
        .watches
        .values()
        .any(|watch| watch.project == *project && watch.condition == *condition)
}

pub(super) async fn observe(
    hub: &Hub,
    thread: &Thread,
    item: &Item,
    profile: &Profile,
) -> Result<Option<Signal>, ObserveError> {
    let ItemKind::Tool {
        tool: ToolKind::Shell { command, .. },
        exit_code,
        ..
    } = &item.kind
    else {
        return Ok(None);
    };
    let id = &thread.project_id;
    if id.is_scratch() || thread.is_automatic_repair() {
        return Ok(None);
    }
    if profile.initiative(id) == Initiative::Passive
        && !watched(&hub.store().daemon_board().await?, id, &Condition::Tests)
    {
        return Ok(None);
    }
    let Some(command) = test_command(&hub.store().resolve_text(command).await?) else {
        return Ok(None);
    };
    if *exit_code == Some(0) && item.status == Status::Done {
        return Ok(Some(Signal::Passed(id.clone(), command)));
    }
    if profile.paused
        || exit_code.is_none() && item.status != Status::Failed
        || hub.store().now().saturating_sub(item.updated_at) > DAY
    {
        return Ok(None);
    }
    let Some(project) = hub
        .store()
        .project(id)
        .await?
        .filter(|project| !project.removed)
    else {
        return Ok(None);
    };
    let revision = match repository::revision(&project).await {
        Ok(revision) => revision,
        Err(error) => {
            tracing::debug!(project=%id,"test run without a verifiable revision: {}",diagnostics::chain(&error));
            String::new()
        }
    };
    let source = Source {
        thread: item.thread_id.clone(),
        item: item.id.clone(),
        seq: item.seq,
    };
    Ok(Some(Signal::Raised(
        id.clone(),
        Trigger::Test {
            source,
            command,
            revision,
        },
    )))
}

fn message(trigger: &Trigger) -> String {
    match trigger {
        Trigger::Test { command, .. } => format!("The last {command} run failed."),
        Trigger::Check { name, url, .. } => format!("Checks failed on [{name}]({url})."),
        Trigger::Review { title, url, .. } => format!("[{title}]({url})."),
    }
}

async fn finish(
    hub: &Hub,
    incident: &Incident,
    detail: &str,
    thread: Option<ThreadId>,
) -> Result<(), RespondError> {
    let now = hub.store().now();
    let key = fingerprint(&incident.project, &incident.trigger);
    let id = incident.id.clone();
    let project = incident.project.clone();
    let detail = detail.to_owned();
    hub.store()
        .update_daemon(move |board| {
            board.pending.retain(|event| event.id != id);
            board.seen.insert(key, now);
            board.record(Activity {
                at: now,
                project,
                role: Role::Stimuli,
                detail,
                thread,
            });
        })
        .await?;
    Ok(())
}

async fn busy(hub: &Hub, id: &ProjectId) -> Result<bool, RespondError> {
    Ok(!hub.store().active_in_project(id).await?.is_empty())
}

async fn defer(hub: &Hub, incident: &Incident) -> Result<(), RespondError> {
    let id = incident.id.clone();
    let later = hub.store().now() + 120_000;
    hub.store()
        .update_daemon(move |board| {
            if let Some(event) = board.pending.iter_mut().find(|event| event.id == id) {
                event.due = later;
            }
        })
        .await?;
    Ok(())
}

fn subscription(trigger: &Trigger) -> Condition {
    match trigger {
        Trigger::Test { .. } => Condition::Tests,
        Trigger::Check { .. } => Condition::Checks,
        Trigger::Review { .. } => Condition::Reviews,
    }
}

fn test_evidence(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .filter(|line| {
            line.starts_with("test ") && line.ends_with("FAILED")
                || [
                    "FAIL ",
                    "--- FAIL:",
                    "error[E",
                    "AssertionError:",
                    "FAILED ",
                    "test result: FAILED",
                ]
                .iter()
                .any(|prefix| line.starts_with(prefix))
        })
        .take(6)
        .map(|line| safe_label(line, 140))
        .collect::<Vec<_>>()
        .join(" | ")
}

async fn propose(
    hub: &Hub,
    incident: &Incident,
    action: Initiative,
    explicit: bool,
) -> Result<Option<String>, RespondError> {
    let mut text = message(&incident.trigger);
    if action != Initiative::Proactive {
        return Ok(Some(text));
    }
    let Trigger::Test { source, .. } = &incident.trigger else {
        return Ok(Some(text));
    };
    let Some(item) = hub.store().item(&source.item).await? else {
        return Ok(None);
    };
    if item.seq != source.seq {
        return Ok(None);
    }
    let evidence = if let ItemKind::Tool {
        output: Some(output),
        ..
    } = &item.kind
    {
        test_evidence(&hub.store().resolve_text(&output.text).await?)
    } else {
        String::new()
    };
    let prompt = format!(
        "Triage a project test failure. Respond IGNORE for noise or a transient event. For an actionable failure respond ALERT followed by at most one short sentence naming the failing test or a likely cause supported by evidence. Never claim to have fixed it. Omit unsupported detail. Evidence: {text} {evidence}"
    );
    let decision = infer(hub, &incident.project, Role::Stimuli, &prompt).await?;
    if let Some(hint) = decision.trim().strip_prefix("ALERT") {
        let hint = hint.trim_start_matches([' ', ':', '-']);
        if !hint.is_empty() && !evidence.is_empty() && !hint.contains("://") {
            text.push(' ');
            text.push_str(&super::briefing::compact(hint, 200));
        }
        Ok(Some(text))
    } else {
        Ok(explicit.then_some(text))
    }
}

async fn launch(hub: &Hub, incident: &Incident, command: &str) -> Result<(), RespondError> {
    let project = &incident.project;
    let prompt = format!(
        "An opted-in test repair on revision {}. Verify the revision and a clean tree first. The last {command} failed. Reproduce locally, make only a small reversible project fix, and rerun the affected tests. Stop if you cannot reproduce it, changes overlap, or the task requires network, credentials, installing packages, deleting files, changing permissions, a commit, publishing or a new job. Do not change the tests to mask the failure. Report evidence and leave changes for review.",
        revision(&incident.trigger)
    );
    let request = SpawnAgent {
        task: format!("Investigate {command}"),
        prompt,
        permissions: Some(artisan_api::Permissions::Auto),
        background: true,
        ..SpawnAgent::default()
    };
    let worker = hub
        .repair(&project.conversation(), incident.id.clone(), request)
        .await?;
    finish(
        hub,
        incident,
        "Started a local test repair.",
        Some(worker.thread),
    )
    .await
}

pub(super) async fn respond(
    hub: &Hub,
    profile: &Profile,
    board: &Board,
    incident: &Incident,
) -> Result<(), RespondError> {
    let id = &incident.project;
    let parent = id.conversation();
    let action = profile.initiative(id);
    let explicit = watched(board, id, &subscription(&incident.trigger));
    if !explicit
        && (action == Initiative::Passive || !matches!(incident.trigger, Trigger::Test { .. }))
    {
        return finish(hub, incident, "Watch no longer active.", None).await;
    }
    if hub.store().item(&incident.id).await?.is_some() {
        return finish(hub, incident, "Already handled.", None).await;
    }
    let Some(project) = hub
        .store()
        .project(id)
        .await?
        .filter(|project| !project.removed)
    else {
        return finish(hub, incident, "Project removed.", None).await;
    };
    let head = revision(&incident.trigger);
    if !head.is_empty() && repository::revision(&project).await? != head {
        return finish(
            hub,
            incident,
            "A newer revision superseded this update.",
            None,
        )
        .await;
    }
    if busy(hub, id).await? {
        return defer(hub, incident).await;
    }
    let Some(mut text) = propose(hub, incident, action, explicit).await? else {
        return finish(hub, incident, "Skipped a low-priority update.", None).await;
    };
    if !hub.enabled(ENABLED).await
        || profile != &hub.daemon_profile().await?
        || !hub.store().daemon_board().await?.pending.contains(incident)
    {
        return Ok(());
    }
    if let Trigger::Test { command, .. } = &incident.trigger {
        if action == Initiative::Cracked
            && !head.is_empty()
            && repository::clean(&project).await?
            && !busy(hub, id).await?
        {
            return launch(hub, incident, command).await;
        }
        if action != Initiative::Passive {
            text.push_str(" Want me to take a look?");
        }
    }
    hub.store()
        .daemon_post(parent.clone(), incident.id.clone(), text)
        .await?;
    finish(hub, incident, "Sent a project update.", Some(parent)).await
}
