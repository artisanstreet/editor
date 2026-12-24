use crate::ipc::{
    Account, DeviceAccess, Endpoint, HelperRole, Program, ScreenSession, Seat, SessionId,
};
use std::{collections::BTreeMap, error::Error, path::PathBuf};
use tokio::io::{AsyncRead, AsyncWrite};

#[cfg(all(feature = "service", target_os = "linux"))]
pub mod linux;
#[cfg(all(feature = "service", target_os = "macos"))]
#[expect(
    unsafe_code,
    reason = "the macOS service identifies peers and follows sessions through system APIs"
)]
pub mod macos;
#[cfg(all(feature = "service", windows))]
#[expect(
    unsafe_code,
    reason = "the Windows service follows sessions through the Win32 session APIs"
)]
mod windows;

#[cfg(all(feature = "service", target_os = "linux"))]
pub use linux::Linux as Current;
#[cfg(all(feature = "service", target_os = "macos"))]
pub use macos::Macos as Current;
#[cfg(all(feature = "service", windows))]
pub use windows::Windows as Current;

pub trait Failure: Error + Send + Sync + 'static {}
impl<T: Error + Send + Sync + 'static> Failure for T {}

pub trait Stream: AsyncRead + AsyncWrite + Send + Unpin + 'static {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin + 'static> Stream for T {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Peer {
    pub process: u32,
    pub account: Account,
    pub session: Option<SessionId>,
    pub program: Program,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Launched {
    Process(u32),
    Session(SessionId),
}

impl Launched {
    #[must_use]
    pub fn is(&self, peer: &Peer) -> bool {
        peer.program == Program::Helper
            && match self {
                Self::Process(process) => peer.process == *process,
                Self::Session(session) => peer.session.as_ref() == Some(session),
            }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ServiceStatus {
    Missing,
    Stopped { version: String },
    Running { version: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Installation {
    pub owner: Account,
    pub files: PathBuf,
    pub digests: BTreeMap<PathBuf, [u8; 32]>,
    pub version: String,
}

pub trait Listener: Send + 'static {
    type Stream: Stream;
    type Error: Failure;

    fn accept(&mut self) -> impl Future<Output = Result<(Self::Stream, Peer), Self::Error>> + Send;
}

pub trait Sessions: Send + 'static {
    type Error: Failure;

    fn next(&mut self) -> impl Future<Output = Result<Seat, Self::Error>> + Send;
}

pub trait Launcher: Send + 'static {
    type Error: Failure;

    fn launch(
        &mut self,
        role: HelperRole,
        session: &ScreenSession,
    ) -> Result<Launched, Self::Error>;
    fn devices(
        &mut self,
        role: HelperRole,
        session: &ScreenSession,
        helper: &Peer,
    ) -> Result<DeviceAccess, Self::Error>;
    fn stop(&mut self, helper: &Launched) -> Result<(), Self::Error>;
}

pub trait Attention: Send + 'static {
    type Error: Failure;

    fn send(&mut self, session: &ScreenSession) -> Result<(), Self::Error>;
}

pub trait Service {
    type Error: Failure;

    fn program(&self) -> PathBuf;
    fn status(&self) -> Result<ServiceStatus, Self::Error>;
    fn install(&self, installation: &Installation) -> Result<(), Self::Error>;
    fn start(&self) -> Result<(), Self::Error>;
    fn stop(&self) -> Result<(), Self::Error>;
    fn remove(&self) -> Result<(), Self::Error>;
}

pub trait Connector: Send + Sync + 'static {
    type Stream: Stream;
    type Error: Failure;

    fn connect(&self) -> impl Future<Output = Result<Self::Stream, Self::Error>> + Send;
    fn link(
        &self,
        endpoint: &Endpoint,
    ) -> impl Future<Output = Result<Self::Stream, Self::Error>> + Send;
}

pub trait Platform: Sized + 'static {
    type Listener: Listener;
    type Sessions: Sessions;
    type Launcher: Launcher;
    type Attention: Attention;
    type Service: Service;
    type Connector: Connector;
    type Error: Failure;

    fn account() -> Result<Account, Self::Error>;
    fn settings() -> PathBuf;
    fn listener() -> Result<Self::Listener, Self::Error>;
    fn helper_listener(forge: &Account) -> Result<(Endpoint, Self::Listener), Self::Error>;
    fn sessions() -> Result<Self::Sessions, Self::Error>;
    fn launcher() -> Result<Self::Launcher, Self::Error>;
    fn attention() -> Self::Attention;
    fn service() -> Self::Service;
    fn connector() -> Self::Connector;
    fn run(serve: impl FnOnce() -> Result<(), crate::broker::RunError>) -> Result<(), Self::Error>;
}
