use crate::network::NetworkError;
use std::time::Duration;
#[cfg(not(target_arch = "wasm32"))]
use tokio::time::Instant;
#[cfg(target_arch = "wasm32")]
use web_time::Instant;

pub const HELD_REDIAL: Duration = Duration::from_mins(10);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RelayClose {
    Replaced,
    Revoked,
    Unauthenticated,
    Forbidden,
    Protocol,
    OverQuota,
    SendFailed,
    RoomFull,
    Other { code: u16 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Redial {
    Backoff,
    Hold,
    Stop,
}

#[derive(Clone, Debug, Default)]
pub(super) struct RedialGate(std::sync::Arc<std::sync::Mutex<Admission>>);

#[derive(Debug, Default)]
enum Admission {
    #[default]
    Ready,
    Held {
        close: RelayClose,
        until: Instant,
    },
    Stopped(RelayClose),
}

impl RedialGate {
    fn state(&self) -> std::sync::MutexGuard<'_, Admission> {
        self.0
            .lock()
            .expect("invariant: updating the Relay redial decision cannot panic")
    }

    pub(super) fn observe(&self, close: RelayClose) {
        let mut state = self.state();
        match close.redial() {
            Redial::Stop => *state = Admission::Stopped(close),
            Redial::Hold if !matches!(*state, Admission::Stopped(_)) => {
                *state = Admission::Held {
                    close,
                    until: Instant::now() + HELD_REDIAL,
                };
            }
            Redial::Backoff | Redial::Hold => {}
        }
    }

    pub(super) fn observe_failure(&self, error: &super::SocketError) {
        if let Some(close) = error.relay_close() {
            self.observe(close);
        }
    }

    pub(super) fn blocked(&self) -> Option<RelayClose> {
        let mut state = self.state();
        match *state {
            Admission::Ready => None,
            Admission::Stopped(close) => Some(close),
            Admission::Held { close, until } if Instant::now() < until => Some(close),
            Admission::Held { .. } => {
                *state = Admission::Ready;
                None
            }
        }
    }

    pub(super) fn release(&self) {
        *self.state() = Admission::Ready;
    }
}

impl RelayClose {
    #[must_use]
    pub const fn from_code(code: u16) -> Self {
        match code {
            4001 => Self::Replaced,
            4002 => Self::Revoked,
            4401 => Self::Unauthenticated,
            4403 => Self::Forbidden,
            4408 => Self::Protocol,
            4429 => Self::OverQuota,
            1011 => Self::SendFailed,
            1013 => Self::RoomFull,
            code => Self::Other { code },
        }
    }

    #[must_use]
    pub fn of_ticket_refusal(error: &NetworkError) -> Option<Self> {
        match error.core_code()? {
            "quota_exceeded" => Some(Self::OverQuota),
            "forbidden" => Some(Self::Forbidden),
            _ => None,
        }
    }

    #[must_use]
    pub const fn redial(self) -> Redial {
        match self {
            Self::Revoked | Self::Forbidden => Redial::Stop,
            Self::Replaced | Self::OverQuota | Self::Protocol => Redial::Hold,
            Self::Unauthenticated | Self::SendFailed | Self::RoomFull | Self::Other { .. } => {
                Redial::Backoff
            }
        }
    }
}

impl Redial {
    #[must_use]
    pub const fn after(close: Option<RelayClose>) -> Self {
        match close {
            Some(close) => close.redial(),
            None => Self::Backoff,
        }
    }

    #[must_use]
    pub fn delay(self, backoff: Duration) -> Option<Duration> {
        match self {
            Self::Backoff => Some(backoff),
            Self::Hold => Some(backoff.max(HELD_REDIAL)),
            Self::Stop => None,
        }
    }
}

impl std::fmt::Display for RelayClose {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Replaced => f.write_str("a newer connection for this machine replaced it"),
            Self::Revoked => f.write_str("the machine was removed from the account"),
            Self::Unauthenticated => f.write_str("the Relay did not accept the admission"),
            Self::Forbidden => f.write_str("the machine is not active in the account"),
            Self::Protocol => f.write_str("the Relay rejected a frame"),
            Self::OverQuota => f.write_str("the account is over its Relay quota"),
            Self::SendFailed => f.write_str("the Relay could not deliver a frame"),
            Self::RoomFull => f.write_str("the machine has too many connections"),
            Self::Other { code } => write!(f, "close code {code}"),
        }
    }
}
