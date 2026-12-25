use super::{
    host,
    token::{Token, TokenError},
};
use crate::{
    ipc::{Account, ScreenSession, Seat, SessionId, SessionScene},
    platform::Sessions,
};
use std::time::Duration;
use tokio::{sync::watch, time::timeout};
use windows::{
    Win32::System::RemoteDesktop::{
        WTS_CONNECTSTATE_CLASS, WTS_SESSION_INFOW, WTSActive, WTSConnected, WTSEnumerateSessionsW,
        WTSFreeMemory, WTSGetActiveConsoleSessionId, WTSINFOEXW, WTSQuerySessionInformationW,
        WTSSessionInfoEx,
    },
    core::{Error as OsError, PWSTR},
};

const UNKNOWN: u32 = u32::MAX;
const LOCKED: i32 = 0;
const RECHECK: Duration = Duration::from_secs(1);

#[derive(Debug, thiserror::Error)]
pub enum WatchSeatsError {
    #[error("list the sessions on this computer")]
    List(#[source] OsError),
    #[error("find who is signed in")]
    Account(#[from] TokenError),
    #[error("the desktop service is stopping")]
    Stopping,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Present {
    id: u32,
    active: bool,
    locked: bool,
    account: Option<Account>,
}

impl Present {
    fn show(&self) -> Seat {
        Seat::Showing(ScreenSession {
            id: SessionId::new(self.id.to_string()),
            scene: match (&self.account, self.locked) {
                (None, _) => SessionScene::SignIn,
                (Some(account), true) => SessionScene::Locked {
                    account: account.clone(),
                },
                (Some(account), false) => SessionScene::Active {
                    account: account.clone(),
                },
            },
        })
    }
}

fn choose(present: &[Present], console: Option<u32>, owner: &Account) -> Seat {
    let on_console = |session: &&Present| Some(session.id) == console;
    let held = || {
        present
            .iter()
            .filter(|session| session.active && session.account.as_ref() == Some(owner))
    };
    held()
        .find(on_console)
        .or_else(|| held().next())
        .or_else(|| {
            present
                .iter()
                .filter(|session| session.active)
                .find(on_console)
        })
        .map_or(Seat::Changing, Present::show)
}

struct Buffer<T>(*mut T);

impl<T> Drop for Buffer<T> {
    fn drop(&mut self) {
        unsafe { WTSFreeMemory(self.0.cast()) };
    }
}

pub(super) fn locked(session: u32) -> bool {
    let mut raw = PWSTR::null();
    let mut length = 0;
    if let Err(error) = unsafe {
        WTSQuerySessionInformationW(
            None,
            session,
            WTSSessionInfoEx,
            &raw mut raw,
            &raw mut length,
        )
    } {
        tracing::debug!(session, %error, "a session ended while it was being read");
        return true;
    }
    let buffer = Buffer(raw.0);
    let information = unsafe { buffer.0.cast::<u8>().cast::<WTSINFOEXW>().read_unaligned() };
    information.Level != 1 || unsafe { information.Data.WTSInfoExLevel1.SessionFlags } == LOCKED
}

fn can_be_shown(session: u32, state: WTS_CONNECTSTATE_CLASS) -> bool {
    session != 0 && (state == WTSActive || state == WTSConnected)
}

fn shown_sessions() -> Result<Vec<u32>, WatchSeatsError> {
    let mut raw: *mut WTS_SESSION_INFOW = std::ptr::null_mut();
    let mut count = 0;
    unsafe { WTSEnumerateSessionsW(None, 0, 1, &raw mut raw, &raw mut count) }
        .map_err(WatchSeatsError::List)?;
    let buffer = Buffer(raw);
    Ok(
        unsafe { std::slice::from_raw_parts(buffer.0, count as usize) }
            .iter()
            .filter(|session| can_be_shown(session.SessionId, session.State))
            .map(|session| session.SessionId)
            .collect(),
    )
}

fn read_session(id: u32) -> Option<Present> {
    let account =
        Token::of_session(id).and_then(|token| token.map(|token| token.account()).transpose());
    match account {
        Ok(account) => Some(Present {
            id,
            active: true,
            locked: account.is_some() && locked(id),
            account,
        }),
        Err(error) => {
            tracing::warn!(session = id, error = %diagnostics::chain(&error), "read who uses a session");
            None
        }
    }
}

fn read_sessions() -> Result<Vec<Present>, WatchSeatsError> {
    Ok(shown_sessions()?
        .into_iter()
        .filter_map(read_session)
        .collect())
}

#[derive(Debug)]
pub struct SeatWatch {
    owner: Account,
    signals: watch::Receiver<host::Signal>,
    shown: Option<Seat>,
}

impl SeatWatch {
    pub(super) fn new(owner: Account) -> Self {
        Self {
            owner,
            signals: host::signals(),
            shown: None,
        }
    }
}

impl Sessions for SeatWatch {
    type Error = WatchSeatsError;

    async fn next(&mut self) -> Result<Seat, WatchSeatsError> {
        loop {
            if self.signals.borrow_and_update().stopping {
                return Err(WatchSeatsError::Stopping);
            }
            let console = match unsafe { WTSGetActiveConsoleSessionId() } {
                UNKNOWN => None,
                session => Some(session),
            };
            let seat = choose(&read_sessions()?, console, &self.owner);
            if self.shown.as_ref() != Some(&seat) {
                self.shown = Some(seat.clone());
                return Ok(seat);
            }
            match timeout(RECHECK, self.signals.changed()).await {
                Ok(Ok(())) | Err(_) => {}
                Ok(Err(error)) => unreachable!("invariant: session signals never close: {error}"),
            }
        }
    }
}

#[cfg(test)]
#[path = "../../../tests/platform/windows/seats.rs"]
mod tests;
