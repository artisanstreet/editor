mod console;
mod identity;
mod install;
mod logs;
mod pad;
mod places;
mod resident;
mod running;
mod sockets;

pub(crate) use console::signed_in_accounts;
pub use console::{Console, ConsoleError, ConsoleUser, seat_of};
pub use identity::{IdentityError, Requirement};
pub use install::{InstallError, MacService};
pub use logs::{LogError, keep_log};
pub use pad::{Pad, PadError, Resident, open_to_agents};
pub use places::{APP_NAME, BUNDLE_ID, app, helper_program};
pub use resident::reside;
pub use running::RunningError;
pub use sockets::{MacConnector, MacListener, SocketError};

use super::{Attention, Platform};
use crate::{
    broker::RunError,
    ipc::{Account, Endpoint, ScreenSession},
};
use std::path::PathBuf;

#[derive(Debug)]
pub struct Macos;

#[derive(Debug)]
pub struct NoAttention;

#[derive(Debug, thiserror::Error)]
#[error("macOS has no secure attention sequence to send to session {session}")]
pub struct AttentionError {
    session: crate::ipc::SessionId,
}

#[derive(Debug, thiserror::Error)]
pub enum MacError {
    #[error("open the desktop service sockets")]
    Socket(#[from] SocketError),
    #[error("follow the sessions on this Mac")]
    Console(#[from] ConsoleError),
    #[error("reach the desktop agents on this Mac")]
    Pad(#[from] PadError),
    #[error("keep the desktop service log")]
    Log(#[from] LogError),
    #[error("serve remote desktop")]
    Serve(#[from] RunError),
}

impl Attention for NoAttention {
    type Error = AttentionError;

    fn send(&mut self, session: &ScreenSession) -> Result<(), AttentionError> {
        Err(AttentionError {
            session: session.id.clone(),
        })
    }
}

impl Platform for Macos {
    type Listener = MacListener;
    type Sessions = Console;
    type Launcher = Pad;
    type Attention = NoAttention;
    type Service = MacService;
    type Connector = MacConnector;
    type Error = MacError;

    fn account() -> Result<Account, MacError> {
        Ok(Account::new(unsafe { libc::geteuid() }.to_string()))
    }

    fn settings() -> PathBuf {
        places::settings()
    }

    fn listener() -> Result<MacListener, MacError> {
        Ok(MacListener::service()?)
    }

    fn helper_listener(_forge: &Account) -> Result<(Endpoint, MacListener), MacError> {
        Ok(MacListener::helper()?)
    }

    fn sessions() -> Result<Console, MacError> {
        Ok(Console::open(Pad::shared()?)?)
    }

    fn launcher() -> Result<Pad, MacError> {
        Ok(Pad::shared()?)
    }

    fn attention() -> NoAttention {
        NoAttention
    }

    fn service() -> MacService {
        MacService
    }

    fn connector() -> MacConnector {
        MacConnector
    }

    fn run(serve: impl FnOnce() -> Result<(), RunError>) -> Result<(), MacError> {
        keep_log("service")?;
        Ok(serve()?)
    }
}
