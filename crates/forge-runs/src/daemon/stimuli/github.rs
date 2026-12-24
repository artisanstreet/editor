use super::{Signal, repository};
use crate::Hub;
use artisan_api::daemon::board::{Board, Condition, Trigger};
use artisan_api::daemon::{HOUR, Initiative, Profile};
use artisan_api::{ProjectId, Timestamp};
use serde::Deserialize;

#[derive(Debug, thiserror::Error)]
pub(in crate::daemon) enum PollError {
    #[error(transparent)]
    Project(#[from] forge_store::ReadProjectError),
    #[error(transparent)]
    Repository(#[from] repository::ReadError),
    #[error("decode pull requests for project {project}")]
    Malformed {
        project: ProjectId,
        #[source]
        source: serde_json::Error,
    },
    #[error(transparent)]
    Save(#[from] forge_store::daemon::UpdateBoardError),
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Pull {
    number: u64,
    head_ref_oid: String,
    url: String,
    status_check_rollup: Vec<Check>,
    review_decision: String,
    reviews: Vec<Review>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum Check {
    Run {
        name: String,
        conclusion: Option<String>,
    },
    Status {
        context: String,
        state: String,
    },
}

#[derive(Debug, Deserialize)]
struct Review {
    id: String,
    state: String,
}

fn failed(check: &Check) -> Option<&str> {
    let (name, result) = match check {
        Check::Run { name, conclusion } => (name, conclusion.as_deref()?),
        Check::Status { context, state } => (context, state.as_str()),
    };
    matches!(
        result,
        "FAILURE" | "ERROR" | "TIMED_OUT" | "ACTION_REQUIRED"
    )
    .then_some(name)
}

fn subscriptions(board: &Board, id: &ProjectId) -> (bool, bool) {
    let subscribed = |kind| {
        board
            .watches
            .values()
            .any(|watch| watch.project == *id && watch.condition == kind)
    };
    (
        subscribed(Condition::Checks),
        subscribed(Condition::Reviews),
    )
}

fn collect(pulls: &[Pull], head: &str, checks: bool, reviews: bool) -> Vec<Trigger> {
    let mut events = Vec::new();
    for pull in pulls {
        if pull.head_ref_oid != head
            || !pull.url.starts_with("https://github.com/")
            || !pull
                .url
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b":/._-".contains(&byte))
        {
            continue;
        }
        if checks {
            let names = pull
                .status_check_rollup
                .iter()
                .filter_map(failed)
                .take(4)
                .map(|text| super::safe_label(text, 70))
                .collect::<Vec<_>>();
            if !names.is_empty() {
                events.push(Trigger::Check {
                    revision: head.into(),
                    name: format!("#{} · {}", pull.number, names.join(", ")),
                    url: pull.url.clone(),
                });
            }
        }
        if reviews
            && pull.review_decision == "CHANGES_REQUESTED"
            && let Some(review) = pull
                .reviews
                .iter()
                .rev()
                .find(|review| review.state == "CHANGES_REQUESTED")
        {
            events.push(Trigger::Review {
                revision: head.into(),
                title: format!("Changes requested on #{}", pull.number),
                url: pull.url.clone(),
                review: review.id.clone(),
            });
        }
    }
    events
}

async fn save(
    hub: &Hub,
    project: &ProjectId,
    events: Vec<Trigger>,
    next: Option<Timestamp>,
) -> Result<(), PollError> {
    let project = project.clone();
    let now = hub.store().now();
    hub.store()
        .update_daemon(move |board| {
            let (checks, reviews) = subscriptions(board, &project);
            board.pending.retain(|event| {
                event.project != project || matches!(event.trigger, Trigger::Test { .. })
            });
            if let Some(next) = next.filter(|_| checks || reviews) {
                board.poll_due.insert(project.clone(), next);
                for trigger in events {
                    if matches!(trigger, Trigger::Check { .. }) && checks
                        || matches!(trigger, Trigger::Review { .. }) && reviews
                    {
                        Signal::Raised(project.clone(), trigger).apply(board, now);
                    }
                }
            } else {
                board.poll_due.remove(&project);
            }
        })
        .await?;
    Ok(())
}

pub(in crate::daemon) async fn poll(
    hub: &Hub,
    profile: &Profile,
    board: &Board,
    id: &ProjectId,
) -> Result<(), PollError> {
    let (checks, reviews) = subscriptions(board, id);
    if !(checks || reviews) {
        return save(hub, id, Vec::new(), None).await;
    }
    let Some(project) = hub
        .store()
        .project(id)
        .await?
        .filter(|project| !project.removed)
    else {
        return save(hub, id, Vec::new(), None).await;
    };
    let interval = match profile.initiative(id) {
        Initiative::Passive => HOUR / 2,
        Initiative::Proactive | Initiative::Cracked => HOUR / 4,
    };
    let head = repository::revision(&project).await?;
    let output = repository::pull_requests(&project).await?;
    let pulls: Vec<Pull> =
        serde_json::from_str(&output).map_err(|source| PollError::Malformed {
            project: id.clone(),
            source,
        })?;
    let events = collect(&pulls, &head, checks, reviews);
    save(hub, id, events, Some(hub.store().now() + interval)).await
}

#[cfg(test)]
#[path = "../../../tests/daemon/stimuli/github.rs"]
mod tests;
