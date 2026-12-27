use super::{Command, Consent, Install, Stored};
use crate::core::{
    config_file::{self, UpdateConfigError, WriteConfigError},
    runtime::{JoinError, runtime, sleep},
};
use artisan_account::network::{
    CoreSessionClient, NetworkError,
    telemetry::{InstallId, LARGEST_BATCH, Recorded},
};
use std::{collections::HashSet, path::PathBuf, time::Duration};
use tokio::sync::mpsc::UnboundedReceiver;

const LONGEST_WAIT: Duration = Duration::from_hours(1);

#[derive(Debug, thiserror::Error)]
enum QueueError {
    #[error("change the telemetry queue")]
    Update(#[source] UpdateConfigError),
    #[error("clear the telemetry queue")]
    Clear(#[source] WriteConfigError),
    #[error("the telemetry queue's writer stopped")]
    Stopped(#[source] JoinError),
}

struct Batch {
    id: InstallId,
    events: Vec<Recorded>,
}

enum Next {
    Command(Option<Command>),
    Due,
}

enum Sent {
    Delivered,
    Refused,
    Later,
}

pub(super) async fn run(
    path: PathBuf,
    http: CoreSessionClient,
    pace: Duration,
    mut commands: UnboundedReceiver<Command>,
) {
    let mut sharing = None;
    let mut wait = pace;
    let mut timer = Box::pin(sleep(wait));
    loop {
        let next = tokio::select! {
            biased;
            command = commands.recv() => Next::Command(command),
            slept = &mut timer => match slept {
                Ok(()) => Next::Due,
                Err(error) => {
                    tracing::warn!(error = %::diagnostics::chain(&error), "telemetry can't schedule its next delivery");
                    return;
                }
            },
        };
        match next {
            Next::Command(None) => return,
            Next::Command(Some(command)) => logged(apply(&path, &mut sharing, command).await),
            Next::Due => {
                let Some(batch) = waiting(&path, sharing.as_ref()).await else {
                    match commands.recv().await {
                        Some(command) => logged(apply(&path, &mut sharing, command).await),
                        None => return,
                    }
                    wait = pace;
                    timer.set(sleep(wait));
                    continue;
                };
                let outcome = tokio::select! {
                    biased;
                    command = commands.recv() => match command {
                        Some(command) => {
                            logged(apply(&path, &mut sharing, command).await);
                            timer.set(sleep(wait));
                            continue;
                        }
                        None => return,
                    },
                    result = http.send_telemetry(&batch.id, &batch.events) => settle(result),
                };
                wait = match outcome {
                    Sent::Delivered | Sent::Refused => {
                        logged(remove(&path, batch).await);
                        pace
                    }
                    Sent::Later => (wait * 2).min(LONGEST_WAIT),
                };
                timer.set(sleep(wait));
            }
        }
    }
}

fn settle(result: Result<(), NetworkError>) -> Sent {
    match result {
        Ok(()) => Sent::Delivered,
        Err(error) if error.core_code() == Some("bad_request") => {
            tracing::warn!(error = %::diagnostics::chain(&error), "Core refused these telemetry events, so they were dropped");
            Sent::Refused
        }
        Err(error) => {
            tracing::debug!(error = %::diagnostics::chain(&error), "telemetry will be sent later");
            Sent::Later
        }
    }
}

fn logged(result: Result<(), QueueError>) {
    if let Err(error) = result {
        tracing::warn!(error = %::diagnostics::chain(&error), "couldn't keep the telemetry queue");
    }
}

async fn apply(
    path: &std::path::Path,
    sharing: &mut Option<(InstallId, Consent)>,
    command: Command,
) -> Result<(), QueueError> {
    match command {
        Command::Forget => {
            *sharing = None;
            clear(path.to_owned()).await
        }
        Command::Follow { id, consent } => {
            *sharing = Some((id.clone(), consent));
            change(path, move |stored| {
                let mut install = stored
                    .install
                    .take()
                    .filter(|install| install.id == id)
                    .unwrap_or_else(|| Install::new(id));
                env!("CARGO_PKG_VERSION").clone_into(&mut install.version);
                install.queue.retain(|event| consent.covers(event.event()));
                stored.install = Some(install);
            })
            .await
        }
        Command::Record(event) => {
            change(path, move |stored| {
                if let Some(install) = &mut stored.install {
                    install.push(event);
                }
            })
            .await
        }
    }
}

async fn clear(path: PathBuf) -> Result<(), QueueError> {
    runtime()
        .spawn_blocking(move || config_file::write(&path, &Stored::default()))
        .await
        .map_err(QueueError::Stopped)?
        .map_err(QueueError::Clear)
}

async fn change<R: Send + 'static>(
    path: &std::path::Path,
    edit: impl FnOnce(&mut Stored) -> R + Send + 'static,
) -> Result<R, QueueError> {
    let path = path.to_owned();
    runtime()
        .spawn_blocking(move || config_file::update(&path, edit))
        .await
        .map_err(QueueError::Stopped)?
        .map(|(_, outcome)| outcome)
        .map_err(QueueError::Update)
}

async fn waiting(path: &std::path::Path, sharing: Option<&(InstallId, Consent)>) -> Option<Batch> {
    let (id, consent) = sharing?.clone();
    let read = change(path, move |stored| {
        stored
            .install
            .as_ref()
            .filter(|install| install.id == id)
            .and_then(|install| {
                let events: Vec<_> = install
                    .queue
                    .iter()
                    .filter(|event| consent.covers(event.event()))
                    .take(LARGEST_BATCH)
                    .cloned()
                    .collect();
                (!events.is_empty()).then(|| Batch {
                    id: install.id.clone(),
                    events,
                })
            })
    })
    .await;
    match read {
        Ok(batch) => batch,
        Err(error) => {
            logged(Err(error));
            None
        }
    }
}

async fn remove(path: &std::path::Path, batch: Batch) -> Result<(), QueueError> {
    change(path, move |stored| {
        let sent: HashSet<_> = batch.events.iter().map(Recorded::id).collect();
        if let Some(install) = &mut stored.install {
            install.queue.retain(|event| !sent.contains(event.id()));
        }
    })
    .await
}

#[cfg(test)]
#[path = "../../../tests/core/telemetry/sender.rs"]
mod tests;
