use crate::{
    frame::{Encoder, Size, Surface},
    session::Backend,
};
use artisan_api::{
    DeviceId,
    desktop::{ClipboardError, Failure, Input, Poll, Reply},
};
use std::{sync::Arc, time::Duration};
use tokio::{task::JoinSet, time::timeout};

const PROMPT_LIFETIME: Duration = Duration::from_secs(120);
const PROBE: Duration = Duration::from_millis(350);

pub(crate) enum Update {
    Image(Arc<Surface>, Option<String>),
    Input(Size, Option<String>),
    ClipboardFailed(ClipboardError),
}

pub(crate) trait Platform: Send + Sized + 'static {
    fn approve(owner: DeviceId) -> impl Future<Output = Result<Self, Failure>> + Send;
    fn active(&mut self) -> Result<(), Failure>;
    fn update(
        &mut self,
        capture: bool,
        input: Vec<Input>,
    ) -> impl Future<Output = Result<Update, Failure>> + Send;
    fn stop(self) -> impl Future<Output = ()> + Send;
}

type Prompt<T> = JoinSet<Result<T, Failure>>;

pub(crate) enum Desktop<T> {
    Requesting(Prompt<T>),
    Sharing { host: T, encoder: Encoder },
}

impl<T: Platform> Backend for Desktop<T> {
    fn open(owner: &DeviceId) -> Result<Self, Failure> {
        let owner = owner.clone();
        let mut prompt = JoinSet::new();
        prompt.spawn(async move {
            match timeout(PROMPT_LIFETIME, T::approve(owner.clone())).await {
                Ok(result) => result,
                Err(error) => {
                    tracing::info!(%owner, %error, "desktop approval timed out");
                    Err(Failure::ApprovalExpired)
                }
            }
        });
        Ok(Self::Requesting(prompt))
    }

    async fn exchange(&mut self, owner: &DeviceId, mut poll: Poll) -> Result<Reply, Failure> {
        if let Self::Requesting(prompt) = self {
            let desktop = match timeout(PROBE, prompt.join_next()).await {
                Err(_) => return Ok(Reply::AwaitingApproval),
                Ok(Some(Ok(approved))) => approved?,
                Ok(Some(Err(error))) => {
                    tracing::error!(%owner, %error, "run the desktop approval prompt");
                    return Err(Failure::DesktopUnavailable);
                }
                Ok(None) => unreachable!(
                    "invariant: a pending desktop session has an approval task for {owner}"
                ),
            };
            poll.events.clear();
            poll.capture = true;
            *self = Self::Sharing {
                host: desktop,
                encoder: Encoder::default(),
            };
        }
        let Self::Sharing { host, encoder } = self else {
            unreachable!("invariant: desktop for {owner} just received approval")
        };
        host.active()?;
        let update = host.update(poll.capture, poll.events).await?;
        let response = match update {
            Update::ClipboardFailed(error) => Reply::ClipboardFailed(error),
            Update::Input(size, clipboard) => Reply::Frame(size.empty_frame(clipboard)),
            Update::Image(surface, clipboard) => {
                let mut worker = std::mem::take(encoder);
                let (next, result) = tokio::task::spawn_blocking(move || {
                    let result = worker.frame(surface, poll.quality, poll.mbps, clipboard);
                    (worker, result)
                })
                .await
                .map_err(|error| {
                    tracing::error!(%owner, %error, "run the screen encoder");
                    Failure::Capture
                })?;
                *encoder = next;
                Reply::Frame(result.map_err(|error| {
                    tracing::warn!(
                        %owner,
                        error = %diagnostics::chain(&error),
                        "encode a desktop frame"
                    );
                    Failure::Capture
                })?)
            }
        };
        host.active()?;
        Ok(response)
    }

    async fn stop(self, _owner: &DeviceId) {
        match self {
            Self::Sharing { host, .. } => host.stop().await,
            Self::Requesting(mut prompt) => prompt.shutdown().await,
        }
    }
}

#[cfg(test)]
#[path = "../tests/interactive.rs"]
mod tests;
