use crate::shared::platform::{Observer, Sight};
use artisan_api::desktop::shared::CaptureFailure;
use tokio::sync::watch;

#[derive(Debug)]
pub struct Attentive<O> {
    inner: O,
    touches: Option<watch::Receiver<u64>>,
    last: Option<Sight>,
}

impl<O> Attentive<O> {
    pub(super) const fn new(inner: O, touches: Option<watch::Receiver<u64>>) -> Self {
        Self {
            inner,
            touches,
            last: None,
        }
    }
}

async fn touched(touches: &mut Option<watch::Receiver<u64>>) {
    let Some(following) = touches else {
        return std::future::pending().await;
    };
    if let Err(error) = following.changed().await {
        tracing::warn!(%error, "the desktop service no longer tells when someone is at the computer");
        *touches = None;
        std::future::pending::<()>().await;
    }
}

impl<O: Observer> Observer for Attentive<O> {
    async fn next(&mut self) -> Result<Sight, CaptureFailure> {
        loop {
            tokio::select! {
                sight = self.inner.next() => {
                    let seen = sight?;
                    let guessed = seen.touched && self.touches.is_none();
                    let sight = Sight { touched: guessed, ..seen };
                    self.last = Some(sight.clone());
                    return Ok(sight);
                }
                () = touched(&mut self.touches) => {
                    if let Some(last) = &self.last {
                        return Ok(Sight { touched: true, ..last.clone() });
                    }
                }
            }
        }
    }
}

#[cfg(feature = "helper")]
pub(super) use service::follow;

#[cfg(feature = "helper")]
mod service {
    use desktop_service::{
        ipc::{DeviceAccess, Endpoint},
        platform::linux::device::{Channel, ChannelError},
    };
    use std::time::Duration;
    use tokio::sync::watch;

    const REST: Duration = Duration::from_millis(500);
    const AWAY: Duration = Duration::from_secs(1);

    fn listen(channel: &Channel, touches: &watch::Sender<u64>) -> ChannelError {
        let mut known = None;
        loop {
            match channel.touches(known) {
                Ok(count) if known.is_some_and(|known| count > known) => {
                    touches.send_replace(count);
                    known = Some(count);
                    std::thread::sleep(REST);
                }
                Ok(count) => known = Some(count),
                Err(ChannelError::Refused(refusal)) => {
                    tracing::debug!(%refusal, "wait to follow who is at the computer");
                    known = None;
                    std::thread::sleep(AWAY);
                }
                Err(
                    error @ (ChannelError::Connect { .. }
                    | ChannelError::Send(_)
                    | ChannelError::Receive(_)
                    | ChannelError::Mismatch),
                ) => return error,
            }
        }
    }

    pub(in crate::shared::platform::linux) fn follow(
        devices: &DeviceAccess,
    ) -> Option<watch::Receiver<u64>> {
        let DeviceAccess::Touches(Endpoint::Socket(path)) = devices else {
            return None;
        };
        match Channel::connect(path) {
            Ok(channel) => {
                let (sender, touches) = watch::channel(0);
                std::thread::spawn(move || {
                    let error = listen(&channel, &sender);
                    tracing::warn!(error = %diagnostics::chain(&error), "stop following who is at the computer");
                });
                Some(touches)
            }
            Err(error) => {
                tracing::error!(error = %diagnostics::chain(&error), "follow who is at the computer");
                None
            }
        }
    }
}

#[cfg(test)]
#[path = "../../../../tests/shared/platform/linux/attention.rs"]
mod tests;
