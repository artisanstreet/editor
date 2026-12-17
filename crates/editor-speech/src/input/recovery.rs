use super::{CaptureError, Input};
use crate::voice::Feed;
use crossbeam_channel::{Receiver, RecvTimeoutError};
use std::time::Duration;

const FIRST_PAUSE: Duration = Duration::from_millis(100);
const LONGEST_PAUSE: Duration = Duration::from_secs(2);
const SILENT_AFTER: Duration = Duration::from_secs(4);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Microphone {
    #[default]
    Chosen,
    SystemDefault,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Recovery {
    failures: u32,
}

impl Recovery {
    #[must_use]
    pub fn microphone(self, chosen: &Input) -> Microphone {
        match chosen {
            Input::Device(_) if self.failures >= 2 && self.failures.is_multiple_of(2) => {
                Microphone::SystemDefault
            }
            Input::Device(_) | Input::System => Microphone::Chosen,
        }
    }

    pub fn failed(&mut self) -> Duration {
        let pause = FIRST_PAUSE
            .saturating_mul(2_u32.saturating_pow(self.failures))
            .min(LONGEST_PAUSE);
        self.failures = self.failures.saturating_add(1);
        pause
    }
}

pub(crate) enum Interruption<E> {
    Stopped,
    Lost(E),
    Silent,
}

pub(crate) fn until_interrupted<E>(
    stop: &Receiver<()>,
    lost: &Receiver<E>,
    feed: &Feed,
) -> Interruption<E> {
    let mut heard = feed.heard();
    loop {
        crossbeam_channel::select! {
            recv(stop) -> _stop => return Interruption::Stopped,
            recv(lost) -> error => {
                return Interruption::Lost(
                    error.expect("invariant: an open input stream owns the error callback"),
                );
            }
            default(SILENT_AFTER) => {
                let latest = feed.heard();
                if latest == heard {
                    return Interruption::Silent;
                }
                heard = latest;
            }
        }
    }
}

pub(crate) fn supervise(
    chosen: &Input,
    stop: &Receiver<()>,
    feed: &Feed,
    mut record: impl FnMut(&Input, &Receiver<()>, &Feed) -> Result<(), CaptureError>,
) {
    let mut recovery = Recovery::default();
    while feed.active() {
        let heard = feed.heard();
        let microphone = recovery.microphone(chosen);
        feed.listen_to(microphone);
        let input = match microphone {
            Microphone::Chosen => chosen,
            Microphone::SystemDefault => &Input::System,
        };
        let Err(error) = record(input, stop, feed) else {
            return;
        };
        if feed.heard() != heard {
            recovery = Recovery::default();
        }
        if recovery.failures == 0 {
            tracing::warn!(?error, ?microphone, "Microphone interrupted; reconnecting");
        } else {
            tracing::debug!(
                ?error,
                ?microphone,
                ?recovery,
                "Microphone still unavailable"
            );
        }
        let pause = recovery.failed();
        feed.reconnecting(error);
        match stop.recv_timeout(pause) {
            Err(RecvTimeoutError::Timeout) => {}
            Ok(()) | Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}
