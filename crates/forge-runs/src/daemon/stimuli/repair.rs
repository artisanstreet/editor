use super::{suite_key, test_command};
use crate::{AgentInfo, AgentState};
use artisan_api::{Item, ItemKind, Status, ToolKind};
use forge_store::Store;

#[derive(Debug, thiserror::Error)]
pub enum RepairEvidenceError {
    #[error(transparent)]
    Source(#[from] forge_store::ReadItemError),
    #[error(transparent)]
    Checks(#[from] forge_store::daemon::RepairChecksError),
    #[error(transparent)]
    Command(#[from] forge_store::ResolveTextError),
}

#[derive(Debug, PartialEq, Eq)]
enum Verification {
    Passed(String),
    Failed(String),
    Missing,
}

fn selector(word: &str) -> bool {
    if word.starts_with('-') {
        matches!(
            word,
            "--" | "-q"
                | "-v"
                | "-vv"
                | "--quiet"
                | "-p"
                | "--package"
                | "--locked"
                | "--offline"
                | "--workspace"
                | "--all"
                | "--features"
                | "--all-features"
                | "--no-default-features"
                | "--tests"
                | "--lib"
                | "--test"
                | "--bin"
                | "--doc"
                | "--exact"
                | "--nocapture"
                | "--no-fail-fast"
                | "--test-threads"
                | "--runInBand"
                | "-run"
                | "--run"
                | "-k"
                | "-x"
        )
    } else {
        !word.starts_with('/') && !word.contains("..") && !word.contains(":/") && word.len() <= 128
    }
}

pub(super) async fn target(
    store: &Store,
    project: &artisan_api::Project,
    source: &artisan_api::daemon::board::Source,
) -> Result<Option<String>, super::RespondError> {
    let Some(item) = store
        .item(&source.item)
        .await?
        .filter(|item| (&item.thread_id, item.seq) == (&source.thread, source.seq))
    else {
        return Ok(None);
    };
    let ItemKind::Tool {
        tool: ToolKind::Shell { command, cwd, .. },
        ..
    } = &item.kind
    else {
        return Ok(None);
    };
    let raw = store.resolve_text(command).await?;
    let Some(family) = test_command(&raw) else {
        return Ok(None);
    };
    let words = raw.split_ascii_whitespace().collect::<Vec<_>>();
    if !words
        .iter()
        .skip(family.split_ascii_whitespace().count())
        .all(|word| selector(word))
    {
        return Ok(None);
    }
    let Some(directory) = super::repository::directory(project, cwd.as_deref()).await? else {
        return Ok(None);
    };
    Ok(Some(format!(
        "Working directory relative to the project: {directory}. Test command: `{}`.",
        words.join(" ")
    )))
}

async fn signature(
    store: &Store,
    item: &Item,
) -> Result<Option<([u8; 32], String)>, RepairEvidenceError> {
    let ItemKind::Tool {
        tool: ToolKind::Shell { command, cwd, .. },
        ..
    } = &item.kind
    else {
        return Ok(None);
    };
    if command.byte_len() > 512 {
        return Ok(None);
    }
    let text = store.resolve_text(command).await?;
    Ok(test_command(&text).map(|label| (suite_key(&text, cwd.as_deref()), label)))
}

async fn verify(store: &Store, info: &AgentInfo) -> Result<Verification, RepairEvidenceError> {
    let Some(original) = info.agent.failed_test() else {
        return Ok(Verification::Missing);
    };
    let Some(failure) = store.item(&original).await? else {
        return Ok(Verification::Missing);
    };
    let Some((expected, label)) = signature(store, &failure).await? else {
        return Ok(Verification::Missing);
    };
    for check in store.repair_checks(&info.thread).await? {
        if signature(store, &check)
            .await?
            .is_none_or(|(key, _)| key != expected)
        {
            continue;
        }
        let ItemKind::Tool { exit_code, .. } = &check.kind else {
            unreachable!(
                "invariant: test command {} in {} is a shell tool",
                check.id, info.thread
            );
        };
        return Ok(match exit_code {
            Some(0) if check.status == Status::Done => Verification::Passed(label),
            Some(_) => Verification::Failed(label),
            None => Verification::Missing,
        });
    }
    Ok(Verification::Missing)
}

pub(crate) async fn repair_report(
    store: &Store,
    info: &AgentInfo,
) -> Result<String, RepairEvidenceError> {
    match info.state {
        AgentState::Done => Ok(verify(store, info).await?.reply(info.result.as_deref())),
        AgentState::Failed => {
            Ok("I couldn’t finish the test repair. See Activity for details.".to_owned())
        }
        AgentState::Working | AgentState::WaitingForUser | AgentState::Cancelled => unreachable!(
            "invariant: repair {} cannot post in state {:?}",
            info.agent, info.state
        ),
    }
}

impl Verification {
    fn reply(self, report: Option<&str>) -> String {
        match self {
            Self::Passed(label) => {
                let mut text = format!("{label} passed on rerun.");
                if let Some(report) = report.filter(|text| !text.trim().is_empty()) {
                    text.push('\n');
                    text.push_str(&super::super::briefing::compact(report, 440));
                }
                text
            }
            Self::Failed(label) => {
                format!("{label} still fails. See Activity for the latest test output.")
            }
            Self::Missing => {
                "I couldn’t confirm a passing rerun. Check Activity before using the changes."
                    .to_owned()
            }
        }
    }
}
