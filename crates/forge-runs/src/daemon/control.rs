use super::WorkspaceError;
use crate::Hub;
use artisan_api::daemon::board::{Board, Condition, Watch};
use artisan_api::daemon::control::{Manage, Reason, Report, WatchRequest};
use artisan_api::daemon::{DAY, ENABLED};
use artisan_api::{ItemId, ProjectId, Timestamp};

#[derive(Debug, thiserror::Error)]
pub enum ManageError {
    #[error(transparent)]
    Project(#[from] forge_store::ReadProjectError),
    #[error(transparent)]
    Workspace(#[from] WorkspaceError),
    #[error(transparent)]
    Save(#[from] forge_store::daemon::UpdateBoardError),
    #[error(transparent)]
    Clear(#[from] forge_store::daemon::ClearCheckpointError),
}

fn future(now: Timestamp, at: Timestamp) -> Result<(), Reason> {
    if at > now && at.saturating_sub(now) <= 366 * DAY {
        Ok(())
    } else {
        Err(Reason::InvalidTime)
    }
}

fn watches(
    board: &mut Board,
    project: &ProjectId,
    now: Timestamp,
    request: WatchRequest,
) -> Result<Report, Reason> {
    match request {
        WatchRequest::List => {}
        WatchRequest::Add { purpose, condition } => {
            let purpose = purpose.trim();
            if purpose.is_empty() || purpose.chars().count() > 300 {
                return Err(Reason::Purpose);
            }
            if let Condition::Reminder { at } = condition {
                future(now, at)?;
            } else if project.is_scratch() {
                return Err(Reason::ProjectNeeded);
            }
            let exists = board.watches.values().any(|watch| {
                watch.project == *project
                    && watch.condition == condition
                    && (!matches!(condition, Condition::Reminder { .. })
                        || watch.purpose == purpose)
            });
            if !exists {
                if board.watches.len() >= 64 {
                    return Err(Reason::Limit);
                }
                if matches!(condition, Condition::Checks | Condition::Reviews) {
                    board.poll_due.insert(project.clone(), now);
                }
                board.watches.insert(
                    ItemId::new(),
                    Watch {
                        project: project.clone(),
                        purpose: purpose.to_owned(),
                        condition,
                    },
                );
            }
        }
        WatchRequest::Defer { id, at } => {
            future(now, at)?;
            let watch = board
                .watches
                .get_mut(&id)
                .filter(|watch| &watch.project == project)
                .ok_or(Reason::Gone)?;
            if !matches!(watch.condition, Condition::Reminder { .. }) {
                return Err(Reason::NotReminder);
            }
            watch.condition = Condition::Reminder { at };
        }
        WatchRequest::Remove { id } => {
            if board
                .watches
                .get(&id)
                .is_none_or(|watch| &watch.project != project)
            {
                return Err(Reason::Gone);
            }
            board.remove_watch(&id);
        }
    }
    let watches = board
        .watches
        .iter()
        .filter(|(_, watch)| &watch.project == project)
        .map(|(key, watch)| (key.clone(), watch.clone()))
        .collect();
    Ok(Report::Watches { watches })
}

impl Hub {
    pub async fn manage_daemon(&self, command: Manage) -> Result<Report, ManageError> {
        if !self.enabled(ENABLED).await {
            return Ok(Report::Refused {
                reason: Reason::Disabled,
            });
        }
        let store = self.store();
        let now = store.now();
        match command {
            Manage::Refresh => {
                store
                    .update_daemon(move |board| {
                        board.requested = true;
                        board.summary_due = Some(now);
                    })
                    .await?;
                Ok(Report::Saved)
            }
            Manage::Watch { project, request } => {
                if store
                    .project(&project)
                    .await?
                    .is_none_or(|project| project.removed)
                {
                    return Ok(Report::Refused {
                        reason: Reason::Removed,
                    });
                }
                Ok(store
                    .update_daemon(move |board| watches(board, &project, now, request))
                    .await?
                    .unwrap_or_else(|reason| Report::Refused { reason }))
            }
            Manage::Workspace { project, request } => {
                match self.daemon_workspace(&project, request).await {
                    Ok(response) => Ok(Report::Workspace { response }),
                    Err(error) if error.refused() => Ok(Report::Refused {
                        reason: Reason::Unavailable,
                    }),
                    Err(error) => Err(error.into()),
                }
            }
            Manage::ClearCheckpoint { project } => {
                store.clear_checkpoint(&project).await?;
                Ok(Report::Saved)
            }
        }
    }
}
