mod access;
mod attention;
mod delivery;
mod host;
mod identity;
mod launcher;
mod library;
mod pipe;
mod places;
mod seats;
mod service;
mod text;
mod token;

use super::Platform;
use crate::{
    broker::{LoadSettingsError, RunError, Settings},
    ipc::{Account, Endpoint},
};
use std::path::PathBuf;

use attention::SasAttention;
use host::HostError;
use launcher::{HelperLauncher, LaunchError};
use pipe::{ListenError, PipeConnector, PipeListener};
use seats::SeatWatch;
use service::ManagedService;
use token::TokenError;

#[derive(Debug)]
pub struct Windows;

#[derive(Debug, thiserror::Error)]
pub enum WindowsError {
    #[error("listen for desktop connections")]
    Listen(#[from] ListenError),
    #[error("identify the account this program runs as")]
    Account(#[from] TokenError),
    #[error("find the account that owns remote desktop")]
    Owner(#[from] LoadSettingsError),
    #[error("prepare to launch desktop helpers")]
    Launcher(#[from] LaunchError),
    #[error("run as a Windows service")]
    Host(#[from] HostError),
}

impl Platform for Windows {
    type Listener = PipeListener;
    type Sessions = SeatWatch;
    type Launcher = HelperLauncher;
    type Attention = SasAttention;
    type Service = ManagedService;
    type Connector = PipeConnector;
    type Error = WindowsError;

    fn account() -> Result<Account, WindowsError> {
        Ok(token::Token::current()?.account()?)
    }

    fn settings() -> PathBuf {
        places::settings()
    }

    fn listener() -> Result<PipeListener, WindowsError> {
        let listener = PipeListener::service()?;
        host::ready()?;
        Ok(listener)
    }

    fn helper_listener(forge: &Account) -> Result<(Endpoint, PipeListener), WindowsError> {
        let (name, listener) = PipeListener::helper(forge)?;
        Ok((Endpoint::Pipe(name), listener))
    }

    fn sessions() -> Result<SeatWatch, WindowsError> {
        Ok(SeatWatch::new(Settings::load(&places::settings())?.owner))
    }

    fn launcher() -> Result<HelperLauncher, WindowsError> {
        Ok(HelperLauncher::new()?)
    }

    fn attention() -> SasAttention {
        SasAttention
    }

    fn service() -> ManagedService {
        ManagedService
    }

    fn connector() -> PipeConnector {
        PipeConnector
    }

    fn run(serve: impl FnOnce() -> Result<(), RunError>) -> Result<(), WindowsError> {
        library::restrict();
        if std::env::args_os()
            .nth(1)
            .is_some_and(|argument| argument == attention::ARGUMENT)
        {
            attention::send_here();
            return Ok(());
        }
        Ok(host::run(serve)?)
    }
}
