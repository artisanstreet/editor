use crate::sync::MachineIdentity;
use artisan_account::{
    CoreMachineClient, MachineCredential, network::NetworkError, network::push::Kind,
};
use artisan_api::{RunStatus, Status, ThreadId};
use forge_store::{Attention, Store};
use futures::StreamExt as _;
use std::time::Duration;
use tokio::sync::broadcast::{Receiver, error::RecvError};
use tokio_util::sync::CancellationToken;

#[derive(Debug, thiserror::Error)]
enum NotifyError {
    #[error(transparent)]
    Thread(#[from] forge_store::ReadThreadError),
    #[error(transparent)]
    Project(#[from] forge_store::ReadProjectError),
    #[error(transparent)]
    Run(#[from] forge_store::LatestRunError),
    #[error(transparent)]
    Item(#[from] forge_store::ReadItemError),
    #[error(transparent)]
    Waiting(#[from] forge_store::AwaitsUserError),
    #[error(transparent)]
    Setting(#[from] forge_store::ReadSettingError),
    #[error("look up notification recipients for machine {machine}")]
    Recipients {
        machine: String,
        #[source]
        source: Box<NetworkError>,
    },
    #[error("deliver {kind:?} for thread {thread} on machine {machine}")]
    Send {
        machine: String,
        thread: ThreadId,
        kind: Kind,
        #[source]
        source: Box<NetworkError>,
    },
}

async fn current(store: &Store, attention: &Attention) -> Result<Option<Kind>, NotifyError> {
    let Some(thread) = store.thread(attention.thread()).await? else {
        return Ok(None);
    };
    if thread.archived
        || thread.parent_thread_id.is_some()
        || store
            .project(&thread.project_id)
            .await?
            .is_none_or(|project| project.removed)
    {
        return Ok(None);
    }
    match attention {
        Attention::Question { item, .. } => Ok(store
            .item(item)
            .await?
            .filter(|item| item.thread_id == thread.id && item.status == Status::AwaitingUser)
            .map(|_| Kind::Question)),
        Attention::Stopped { run, .. } => {
            if !thread.is_unread()
                || thread.background_work
                || thread.parked_until.is_some()
                || store.awaits_user(&thread.id).await?
            {
                return Ok(None);
            }
            let Some(latest) = store
                .latest_run(&thread.id)
                .await?
                .filter(|latest| &latest.id == run)
            else {
                return Ok(None);
            };
            Ok(match latest.status() {
                RunStatus::Done => Some(Kind::Finished),
                RunStatus::Failed => Some(Kind::Failed),
                RunStatus::Refused => Some(Kind::Refused),
                RunStatus::Interrupted => {
                    let key = forge_store::CONTINUE_AFTER_RESTART_KEY;
                    let value = store.setting(key).await?;
                    let resume = artisan_api::switch_decl(key).switch(value.as_ref()).on();
                    (!resume).then_some(Kind::Interrupted)
                }
                RunStatus::Running | RunStatus::Cancelled => None,
            })
        }
    }
}

async fn recipients(core: &CoreMachineClient) -> Result<bool, NotifyError> {
    let mut delays = [1, 3].into_iter();
    loop {
        match core.push_enabled().await {
            Ok(enabled) => return Ok(enabled),
            Err(error) if error.status() == Some(404) => return Ok(false),
            Err(source) => {
                if matches!(source.status(), None | Some(500..=599))
                    && let Some(seconds) = delays.next()
                {
                    tracing::debug!(
                        machine = core.machine_id(),
                        error = diagnostics::chain(&source),
                        "retrying notification recipient check"
                    );
                    tokio::time::sleep(Duration::from_secs(seconds)).await;
                    continue;
                }
                return Err(NotifyError::Recipients {
                    machine: core.machine_id().to_owned(),
                    source: Box::new(source),
                });
            }
        }
    }
}

async fn notify(
    store: &Store,
    core: &CoreMachineClient,
    attention: &Attention,
) -> Result<(), NotifyError> {
    if current(store, attention).await?.is_none() || !recipients(core).await? {
        return Ok(());
    }
    if let Some(kind) = current(store, attention).await? {
        core.notify(attention.thread(), kind)
            .await
            .map_err(|source| NotifyError::Send {
                machine: core.machine_id().to_owned(),
                thread: attention.thread().clone(),
                kind,
                source: Box::new(source),
            })?;
    }
    Ok(())
}

async fn forward(store: &Store, core: &CoreMachineClient, changes: Receiver<Attention>) {
    let pending = futures::stream::unfold(changes, |mut changes| async move {
        loop {
            match changes.recv().await {
                Ok(change) => return Some((change, changes)),
                Err(RecvError::Lagged(skipped)) => {
                    tracing::warn!(
                        machine = core.machine_id(),
                        skipped,
                        "notification queue overflowed"
                    );
                }
                Err(RecvError::Closed) => return None,
            }
        }
    });
    pending.for_each_concurrent(4, |change| async move {
        tokio::time::sleep(Duration::from_millis(400)).await;
        if let Err(error) = notify(store, core, &change).await {
            tracing::warn!(machine = core.machine_id(), thread = %change.thread(), error = diagnostics::chain(&error), "could not deliver device notification");
        }
    }).await;
}

pub(crate) async fn run(identity: MachineIdentity, store: Store, shutdown: CancellationToken) {
    let credentials = MachineCredential::new(
        identity.account_id,
        identity.machine_id.clone(),
        identity.secret,
    );
    let core = match CoreMachineClient::new(&crate::core::core_base_url(None), credentials) {
        Ok(core) => core,
        Err(error) => {
            tracing::warn!(machine = %identity.machine_id, error = diagnostics::chain(&error), "cannot send device notifications");
            return;
        }
    };
    tokio::select! {
        () = shutdown.cancelled() => {}
        () = forward(&store, &core, store.subscribe_attention()) => {}
    }
}

#[cfg(test)]
#[path = "../tests/push.rs"]
mod tests;
