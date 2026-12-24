mod attention;
pub mod device;
mod environment;
mod launcher;
mod listener;
mod lockers;
mod login;
mod notify;
mod peer;
mod service;
mod sessions;
mod trust;

pub use attention::{Attention, AttentionError};
pub use launcher::{LaunchError, Launcher};
pub use listener::{Connector, ListenError, Listener};
pub use notify::NotifyError;
pub use service::{Service, ServiceError};
pub use sessions::{SessionError, Sessions};
pub use trust::TrustError;

use super::Platform;
use crate::{
    broker::RunError,
    ipc::{Account, Endpoint},
};
use std::path::{Path, PathBuf};

const RUNTIME: &str = "/run/artisan-desktop";
const SERVICE_SOCKET: &str = "/run/artisan-desktop/service.sock";
const SETTINGS: &str = "/var/lib/artisan-desktop/settings.json";
const PROGRAMS: &str = "/usr/local/libexec/artisan-desktop";
const SERVICE_PROGRAM: &str = "artisan-desktop-service";
const HELPER_PROGRAM: &str = "artisan-desktop-helper";
const COMPUTER_PROGRAM: &str = "artisan-computer";
const FORGE_PROGRAM: &str = "forge";
const INSTALLED: &str = "programs.json";
const DIRECTORY_VARIABLE: &str = "ARTISAN_DESKTOP_DIRECTORY";

fn helper_program() -> PathBuf {
    Path::new(PROGRAMS).join(HELPER_PROGRAM)
}

#[derive(Debug)]
pub struct Linux;

#[derive(Debug, thiserror::Error)]
pub enum LinuxError {
    #[error("listen for desktop connections")]
    Listen(#[from] ListenError),
    #[error("watch the sessions on this computer")]
    Sessions(#[from] SessionError),
    #[error("tell systemd that the desktop service is ready")]
    Notify(#[from] NotifyError),
    #[error("this desktop helper was not started by the desktop service")]
    HelperDirectory(#[source] std::env::VarError),
    #[error("write the desktop service log")]
    Log(#[from] diagnostics::SubscribeError),
    #[error("serve remote desktop")]
    Serve(#[from] RunError),
}

impl Platform for Linux {
    type Listener = Listener;
    type Sessions = Sessions;
    type Launcher = Launcher;
    type Attention = Attention;
    type Service = Service;
    type Connector = Connector;
    type Error = LinuxError;

    fn account() -> Result<Account, LinuxError> {
        let user = rustix::process::getuid().as_raw();
        Ok(Account::new(user.to_string()))
    }

    fn settings() -> PathBuf {
        PathBuf::from(SETTINGS)
    }

    fn listener() -> Result<Listener, LinuxError> {
        Ok(Listener::service()?)
    }

    fn helper_listener(_forge: &Account) -> Result<(Endpoint, Listener), LinuxError> {
        let directory = std::env::var(DIRECTORY_VARIABLE).map_err(LinuxError::HelperDirectory)?;
        let socket = Path::new(&directory).join("forge.sock");
        let listener = Listener::helper(&socket)?;
        Ok((Endpoint::Socket(socket), listener))
    }

    fn sessions() -> Result<Sessions, LinuxError> {
        Ok(Sessions::default())
    }

    fn launcher() -> Result<Launcher, LinuxError> {
        let launcher = Launcher::open();
        notify::ready()?;
        Ok(launcher)
    }

    fn attention() -> Attention {
        Attention
    }

    fn service() -> Service {
        Service
    }

    fn connector() -> Connector {
        Connector
    }

    fn run(serve: impl FnOnce() -> Result<(), RunError>) -> Result<(), LinuxError> {
        diagnostics::subscribe("info", std::io::stderr)?;
        Ok(serve()?)
    }
}
