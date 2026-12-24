use crate::{Hub, SpawnAgent, SpawnAgentError};
use artisan_api::daemon::ENABLED;
use artisan_api::daemon::relay::{Brief, Declined, Destination, Reply};

#[derive(Debug, thiserror::Error)]
pub enum DelegateError {
    #[error(transparent)]
    Setting(#[from] forge_store::ReadSettingError),
    #[error(transparent)]
    Projects(#[from] forge_store::ReadProjectsError),
    #[error(transparent)]
    Read(#[from] forge_store::ReadThreadError),
    #[error(transparent)]
    Start(#[from] SpawnAgentError),
}

fn declined(error: SpawnAgentError) -> Result<Reply, DelegateError> {
    let reason = match error {
        SpawnAgentError::Route(super::RouteError::Blocked { source, .. }) => {
            Declined::Route { source }
        }
        SpawnAgentError::ParentNotFound { .. } => Declined::Gone,
        SpawnAgentError::Store(ref error)
            if matches!(
                *error.cause,
                forge_store::SpawnFailure::Thread(
                    forge_store::CreateThreadError::ProjectNotFound { .. }
                        | forge_store::CreateThreadError::ProjectRemoved { .. }
                )
            ) =>
        {
            Declined::Gone
        }
        SpawnAgentError::Store(ref error)
            if matches!(*error.cause, forge_store::SpawnFailure::AtCapacity { .. }) =>
        {
            Declined::AtCapacity
        }
        other @ (SpawnAgentError::Route(_)
        | SpawnAgentError::Refused { .. }
        | SpawnAgentError::ReadThread(_)
        | SpawnAgentError::LatestRun(_)
        | SpawnAgentError::Store(_)
        | SpawnAgentError::Capacity { .. }) => return Err(other.into()),
    };
    Ok(Reply::Refused { reason })
}

impl Hub {
    async fn accepts_tasks(&self) -> Result<bool, DelegateError> {
        let current = self.store().setting(ENABLED).await?;
        Ok(artisan_api::switch_decl(ENABLED)
            .switch(current.as_ref())
            .on())
    }

    pub async fn daemon_projects(&self) -> Result<Vec<Destination>, DelegateError> {
        if !self.accepts_tasks().await? {
            return Ok(Vec::new());
        }
        Ok(self
            .store()
            .projects()
            .await?
            .into_iter()
            .filter(|project| !project.id.is_scratch())
            .map(|project| Destination {
                project: project.id,
                name: project.name,
            })
            .collect())
    }

    pub async fn receive_daemon_task(&self, brief: Brief) -> Result<Reply, DelegateError> {
        if !self.accepts_tasks().await? {
            return Ok(Reply::Refused {
                reason: Declined::Disabled,
            });
        }
        if let Err(reason) = brief.validate() {
            return Ok(Reply::Refused { reason });
        }
        let parent = brief.project.conversation();
        let request = SpawnAgent {
            task: brief.task,
            prompt: brief.prompt,
            ..SpawnAgent::default()
        };
        let worker = match self.start_for_peer(&parent, request).await {
            Ok(worker) => worker,
            Err(error) => return declined(error),
        };
        let Some(thread) = self.store().thread(&worker.thread).await? else {
            return Ok(Reply::Refused {
                reason: Declined::Gone,
            });
        };
        Ok(Reply::Started {
            thread: thread.id,
            config: Box::new(thread.config),
        })
    }
}
