use super::context::{ContextError, history};
use super::inference::{InferenceError, infer};
use crate::Hub;
use artisan_api::daemon::board::{Board, Briefing, Entry};
use artisan_api::daemon::{DAY, HOUR, Role};
use artisan_api::{ProjectId, Seq, Timestamp};
use forge_store::daemon::Checkpoint;
use serde::Deserialize;

#[derive(Debug, thiserror::Error)]
pub(super) enum BriefingError {
    #[error(transparent)]
    Inference(#[from] InferenceError),
    #[error(transparent)]
    History(#[from] ContextError),
    #[error(transparent)]
    Checkpoint(#[from] forge_store::daemon::ReadCheckpointError),
    #[error(transparent)]
    Save(#[from] forge_store::daemon::SaveCheckpointError),
    #[error(transparent)]
    Board(#[from] forge_store::daemon::UpdateBoardError),
    #[error(transparent)]
    ReadThread(#[from] forge_store::ReadThreadError),
    #[error(transparent)]
    Projects(#[from] forge_store::ReadProjectsError),
    #[error("decode the briefing")]
    Malformed(#[source] serde_json::Error),
    #[error("the briefing has a missing, duplicate or invalid source")]
    NoSource,
    #[error("the checkpoint for {project} is empty or too long")]
    Empty { project: ProjectId },
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Line {
    source: usize,
    text: String,
}

pub(super) fn compact(text: &str, limit: usize) -> String {
    let mut result = String::new();
    for word in text.split_whitespace() {
        if result.len() + word.len() + 1 > limit {
            if result.is_empty() {
                result.push_str(word.split_at(word.floor_char_boundary(limit)).0);
            }
            result.push('…');
            break;
        }
        if !result.is_empty() {
            result.push(' ');
        }
        result.push_str(word);
    }
    result
}

fn lines(raw: &str, evidence: &[Entry]) -> Result<Vec<Entry>, BriefingError> {
    let trimmed = raw.trim();
    let json = trimmed
        .strip_prefix("```json")
        .or_else(|| trimmed.strip_prefix("```"))
        .and_then(|body| body.strip_suffix("```"))
        .unwrap_or(trimmed);
    let lines: Vec<Line> = serde_json::from_str(json).map_err(BriefingError::Malformed)?;
    let mut entries = Vec::new();
    for Line { source, text } in lines.into_iter().take(5) {
        let mut entry = evidence.get(source).ok_or(BriefingError::NoSource)?.clone();
        if text.trim().is_empty()
            || entries
                .iter()
                .any(|old: &Entry| old.project == entry.project)
        {
            return Err(BriefingError::NoSource);
        }
        entry.text = compact(&text, 420);
        entries.push(entry);
    }
    Ok(entries)
}

fn publish(
    board: &mut Board,
    evidence: &[Entry],
    mut entries: Vec<Entry>,
    now: Timestamp,
    through: Seq,
) {
    let current = |entry: &Entry| {
        board
            .recent
            .get(&entry.project)
            .is_some_and(|live| live.source == entry.source)
    };
    if board
        .briefing
        .as_ref()
        .is_some_and(|latest| latest.written > now)
    {
        return;
    }
    entries.retain(current);
    let changed = evidence.iter().any(|entry| !current(entry));
    if !changed
        && board
            .recent
            .values()
            .all(|entry| entry.project.is_scratch() || entry.source.seq <= through)
    {
        board.briefing = Some(Briefing {
            through,
            written: now,
            entries,
        });
        board.summary_due = None;
        board.requested = false;
    }
}

pub(super) async fn rewrite(hub: &Hub, board: &Board) -> Result<(), BriefingError> {
    let now = hub.store().now();
    let through = board.cursor;
    let mut evidence = board
        .recent
        .values()
        .filter(|entry| !entry.project.is_scratch() && entry.at > now - 7 * DAY)
        .cloned()
        .collect::<Vec<_>>();
    evidence.sort_by_key(|entry| std::cmp::Reverse(entry.at));
    evidence.truncate(20);
    let projects = hub.store().projects().await?;
    evidence.retain(|entry| {
        projects
            .iter()
            .any(|project| !project.removed && project.id == entry.project)
    });
    let entries = if evidence.is_empty() {
        Vec::new()
    } else {
        let facts=evidence.iter().enumerate().map(|(index,entry)| {
            let name=projects.iter().find(|project|project.id==entry.project).expect("invariant: briefing sources are current projects");
            let prior=board.briefing.as_ref().and_then(|brief|brief.entries.iter().find(|old|old.source==entry.source));
            serde_json::json!({"source":index,"project":name.name,"evidence":prior.unwrap_or(entry).text})
        }).collect::<Vec<_>>();
        let request = format!(
            "Write a concise Home briefing as a JSON array of objects with only source (integer from the input) and text (one short sentence). Start with blockers and decisions, then outcomes and useful next steps. Keep up to five. Skip small talk, empty updates and invented links. Never infer completion from silence. Return [] if nothing needs attention.\nEvidence:\n{}",
            serde_json::Value::Array(facts)
        );
        let text = infer(hub, &ProjectId::scratch(), Role::Summary, &request).await?;
        lines(&text, &evidence)?
    };
    hub.store()
        .update_daemon(move |current| publish(current, &evidence, entries, now, through))
        .await?;
    Ok(())
}

async fn clear_due(
    hub: &Hub,
    project: &ProjectId,
    seq: Seq,
    later: Option<Timestamp>,
) -> Result<(), BriefingError> {
    let project = project.clone();
    hub.store()
        .update_daemon(move |board| {
            if board
                .recent
                .get(&project)
                .is_none_or(|entry| entry.source.seq == seq)
            {
                if let Some(when) = later {
                    board.memory_due.insert(project, when);
                } else {
                    board.memory_due.remove(&project);
                }
            }
        })
        .await?;
    Ok(())
}

pub(super) async fn remember(
    hub: &Hub,
    project: &ProjectId,
    board: &Board,
) -> Result<(), BriefingError> {
    let now = hub.store().now();
    let Some(entry) = board.recent.get(project) else {
        return clear_due(hub, project, 0, None).await;
    };
    let seq = entry.source.seq;
    let Some(thread) = hub.store().thread(&entry.source.thread).await? else {
        return clear_due(hub, project, seq, None).await;
    };
    let prior = hub.store().checkpoint(project).await?;
    if let Some(checkpoint) = &prior {
        if checkpoint.source.seq >= seq {
            return clear_due(hub, project, seq, None).await;
        }
        if checkpoint.written + HOUR > now {
            return clear_due(hub, project, seq, Some(checkpoint.written + HOUR)).await;
        }
    }
    let after = prior.as_ref().map_or_else(
        || board.reset_after(project),
        |checkpoint| checkpoint.source.seq,
    );
    let messages = history(hub, &thread, Seq::MAX, after, 32).await?;
    if messages.len() < 1800 && messages.lines().count() < 12 {
        return clear_due(hub, project, seq, None).await;
    }
    let old = prior
        .as_ref()
        .map_or("", |checkpoint| checkpoint.text.as_str());
    let request = format!(
        "Maintain a compact project checkpoint under 400 words. Keep decisions, open work, unresolved references and corrections. Merge duplicates. Tie claims to item IDs and separate stated facts from uncertain inferences. Do not promote anything to global memory. Return only the checkpoint.\nEarlier checkpoint:\n{old}\nNew messages:\n{messages}"
    );
    let text = infer(hub, project, Role::Memory, &request).await?;
    if text.trim().is_empty() || text.len() > 8192 {
        return Err(BriefingError::Empty {
            project: project.clone(),
        });
    }
    let checkpoint = Checkpoint {
        source: entry.source.clone(),
        text,
        written: now,
    };
    let updated = hub.store().save_checkpoint(project, checkpoint).await?;
    tracing::debug!(%project,seq,updated,"checkpoint processed");
    clear_due(hub, project, seq, None).await
}
