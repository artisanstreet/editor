use artisan_api::{
    DeviceId,
    desktop::{
        Reply, Request, Support,
        shared::{Capability, EncodeError, EntryFailure, Host, HostPlatform, Place, Setup, Upkeep},
    },
};
use desktop_service::platform::{Connector, Current, Platform as _};
use forge_desktop::shared::{Backend as _, Facts, Hub, Interest, Legacy, Link, Viewer};
use std::{process::Stdio, sync::Arc, time::Duration};
use tokio::{
    sync::{OnceCell, watch},
    time::timeout,
};

const NAME_DEADLINE: Duration = Duration::from_secs(5);

#[derive(Debug)]
pub(crate) enum Desktop {
    Here(Here),
    InWsl(Arc<WindowsComputer>),
}

pub(crate) struct Here {
    pub(super) hub: Arc<Hub<Link>>,
    older: Legacy<Link>,
    facts: watch::Receiver<Facts>,
    interest: Interest,
}

impl std::fmt::Debug for Here {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Here").finish_non_exhaustive()
    }
}

#[derive(Debug, Default)]
pub(crate) struct WindowsComputer {
    name: OnceCell<String>,
}

#[derive(Debug, thiserror::Error)]
enum NameError {
    #[error("run hostname.exe")]
    Run(#[source] std::io::Error),
    #[error("hostname.exe did not answer in time")]
    Late(#[source] tokio::time::error::Elapsed),
    #[error("hostname.exe stopped with {status}")]
    Failed { status: std::process::ExitStatus },
    #[error("hostname.exe printed no name")]
    Empty,
}

async fn ask_windows() -> Result<String, NameError> {
    let output = tokio::process::Command::new("hostname.exe")
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output();
    let output = timeout(NAME_DEADLINE, output)
        .await
        .map_err(NameError::Late)?
        .map_err(NameError::Run)?;
    if !output.status.success() {
        return Err(NameError::Failed {
            status: output.status,
        });
    }
    let name = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if name.is_empty() {
        Err(NameError::Empty)
    } else {
        Ok(name)
    }
}

impl WindowsComputer {
    #[cfg(test)]
    pub(crate) fn named(name: &str) -> Self {
        Self {
            name: OnceCell::new_with(Some(name.to_owned())),
        }
    }

    pub(super) async fn computer_name(&self) -> String {
        self.name
            .get_or_init(|| async {
                match ask_windows().await {
                    Ok(name) => name,
                    Err(error) => {
                        tracing::info!(error = %diagnostics::chain(&error), "use the name WSL took from the Windows computer");
                        gethostname::gethostname().to_string_lossy().into_owned()
                    }
                }
            })
            .await
            .clone()
    }

    pub(super) async fn refusal(&self) -> EntryFailure {
        EntryFailure::OnWindows {
            computer: self.computer_name().await,
        }
    }
}

const fn platform() -> HostPlatform {
    if cfg!(windows) {
        HostPlatform::Windows
    } else if cfg!(target_os = "macos") {
        HostPlatform::Macos
    } else {
        HostPlatform::Linux
    }
}

fn capabilities(platform: HostPlatform) -> Vec<Capability> {
    let everywhere = [
        Capability::LockScreen,
        Capability::SignInScreen,
        Capability::ClipboardText,
        Capability::ClipboardImages,
    ];
    let own: &[Capability] = match platform {
        HostPlatform::Windows => &[
            Capability::ProtectedPrompts,
            Capability::SecureAttention,
            Capability::Touch,
            Capability::Pen,
        ],
        HostPlatform::Macos | HostPlatform::Linux => &[],
    };
    everywhere.iter().chain(own).copied().collect()
}

impl Here {
    pub(crate) fn start(connector: impl Connector, platform: HostPlatform) -> Self {
        let link = Link::start(
            connector,
            Host {
                platform,
                setup: Setup::ServiceMissing,
                upkeep: Upkeep::Current,
                capabilities: capabilities(platform),
            },
        );
        let facts = link.facts();
        let interest = link.interest();
        let hub = Hub::start(link);
        let older = Legacy::new(Arc::clone(&hub));
        Self {
            hub,
            older,
            facts,
            interest,
        }
    }

    pub(super) fn facts(&self) -> watch::Receiver<Facts> {
        self.facts.clone()
    }

    pub(super) async fn serve(
        &self,
        device: DeviceId,
        request: Vec<u8>,
    ) -> Result<Vec<u8>, EncodeError> {
        self.interest.show();
        self.hub.serve(Viewer { device }, request).await
    }

    fn host(&self) -> Host {
        self.interest.show();
        self.facts.borrow().host.clone()
    }

    pub(super) async fn serve_older(&self, device: &DeviceId, request: Request) -> Reply {
        match self.host().setup {
            Setup::Ready { .. } | Setup::PermissionsMissing(_) => {
                self.older.serve(device, request).await
            }
            Setup::ServiceMissing | Setup::ServiceOutdated => {
                forge_desktop::serve(device, request).await
            }
        }
    }

    async fn older_support(&self) -> Support {
        let host = self.host();
        match (host.setup, host.platform) {
            (Setup::Ready { .. }, HostPlatform::Windows) => Support::Windows,
            (Setup::Ready { .. }, HostPlatform::Macos) => Support::Mac,
            (Setup::Ready { .. }, HostPlatform::Linux) => Support::Wayland,
            (Setup::PermissionsMissing(_), HostPlatform::Macos) => Support::MacSetupRequired,
            (Setup::PermissionsMissing(_) | Setup::ServiceMissing | Setup::ServiceOutdated, _) => {
                forge_desktop::support().await
            }
        }
    }
}

impl Desktop {
    pub(crate) fn start() -> Self {
        match forge_engines::wsl::Host::current() {
            forge_engines::wsl::Host::Wsl => Self::InWsl(Arc::default()),
            forge_engines::wsl::Host::Native => {
                Self::Here(Here::start(Current::connector(), platform()))
            }
        }
    }

    pub(crate) async fn support(&self) -> Support {
        match self {
            Self::Here(here) => here.older_support().await,
            Self::InWsl(_) => Support::Unsupported,
        }
    }

    pub(crate) async fn place(&self) -> Place {
        match self {
            Self::Here(here) => Place::Here(here.host()),
            Self::InWsl(windows) => Place::OnWindows {
                computer: windows.computer_name().await,
            },
        }
    }
}
