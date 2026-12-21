use artisan_account::network::{CoreSessionClient, SessionToken};

use crate::core::account::passkeys::PasskeyPrompt;
use crate::core::ae::{Ae, InstalledAe};
use crate::core::client::{ForgeClient, RelayClientError};
use crate::core::clock::Clock;
use crate::core::runtime::BoxFuture;
use crate::core::runtime::run_http;
use crate::core::telemetry::Reporting;
use crate::core::wsl::{InstalledWsl, Wsl};
use artisan_account::network::MachineEntry as AccountMachine;
use std::sync::Arc;

const RELAY_URL_DEFAULT: &str = "wss://relay.editor.artisan.st";

#[derive(Debug, Clone)]
pub struct Services {
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) vault: crate::core::account::vault::Vault,
    pub(crate) core_url: Option<String>,
    pub(crate) ae: Ae,
    pub(crate) relay: RelayRoute,
    pub(super) background: super::connection::BackgroundStarts,
    pub(crate) clock: Clock,
    pub(crate) wsl: Wsl,
    pub(crate) passkeys: PasskeyPrompt,
    pub(crate) reporting: Reporting,
}

pub trait DialRelay: Send + Sync {
    fn fleet(&self) -> Option<(&str, &artisan_account::relay_client::Fleet)> {
        None
    }

    fn dial(
        &self,
        request: RelayDialRequest,
        core: CoreSessionClient,
        session: SessionToken,
    ) -> BoxFuture<'static, Result<ForgeClient, RelayClientError>>;
}

#[derive(Debug, Clone)]
pub struct HostedRelay {
    fleet: artisan_account::relay_client::Fleet,
    url: String,
}

impl DialRelay for HostedRelay {
    fn fleet(&self) -> Option<(&str, &artisan_account::relay_client::Fleet)> {
        Some((&self.url, &self.fleet))
    }

    fn dial(
        &self,
        request: RelayDialRequest,
        core: CoreSessionClient,
        session: SessionToken,
    ) -> BoxFuture<'static, Result<ForgeClient, RelayClientError>> {
        let context = artisan_account::relay_client::RelayDialContext {
            relay_base_url: self.url.clone(),
            core,
            session,
        };
        Box::pin(async move { ForgeClient::via_relay(request, &context).await })
    }
}

#[derive(Clone)]
pub enum RelayRoute {
    Dial(Arc<dyn DialRelay>),
    Off,
}

impl RelayRoute {
    pub fn dial(relay: impl DialRelay + 'static) -> Self {
        Self::Dial(Arc::new(relay))
    }
}

impl Services {
    #[must_use]
    pub(crate) fn installed() -> Self {
        #[cfg(target_arch = "wasm32")]
        let relay = RelayRoute::dial(HostedRelay {
            fleet: artisan_account::relay_client::Fleet::default(),
            url: crate::core::account::loopback_origin()
                .unwrap_or_else(|| RELAY_URL_DEFAULT.to_owned()),
        });
        #[cfg(not(target_arch = "wasm32"))]
        let relay = match std::env::var("AST_RELAY_URL") {
            Ok(url) if url.trim().is_empty() => RelayRoute::Off,
            Ok(url) => RelayRoute::dial(HostedRelay {
                fleet: artisan_account::relay_client::Fleet::default(),
                url: url.trim().to_owned(),
            }),
            Err(_) => RelayRoute::dial(HostedRelay {
                fleet: artisan_account::relay_client::Fleet::default(),
                url: RELAY_URL_DEFAULT.to_owned(),
            }),
        };
        Self {
            #[cfg(not(target_arch = "wasm32"))]
            vault: crate::core::account::vault::Vault::System,
            core_url: None,
            ae: Ae::new(InstalledAe),
            relay,
            background: super::connection::BackgroundStarts::default(),
            clock: Clock::system(),
            wsl: Wsl::new(InstalledWsl),
            passkeys: PasskeyPrompt::installed(),
            reporting: Reporting::installed(),
        }
    }

    #[must_use]
    pub fn new(core_url: &str, ae: Ae, relay: RelayRoute, clock: Clock, wsl: Wsl) -> Self {
        Self {
            #[cfg(not(target_arch = "wasm32"))]
            vault: crate::core::account::vault::Vault::Isolated(Arc::new(
                keyring::Entry::new_with_credential(Box::<keyring::mock::MockCredential>::default()),
            )),
            core_url: Some(core_url.to_owned()),
            ae,
            relay,
            background: super::connection::BackgroundStarts::default(),
            clock,
            wsl,
            passkeys: PasskeyPrompt::Unsupported,
            reporting: Reporting::Off,
        }
    }

    #[must_use]
    pub const fn with_reporting(mut self, reporting: Reporting) -> Self {
        self.reporting = reporting;
        self
    }

    #[must_use]
    pub fn with_passkeys(mut self, passkeys: PasskeyPrompt) -> Self {
        self.passkeys = passkeys;
        self
    }
}

pub struct RelayDialRequest {
    pub(crate) account_id: String,
    pub(crate) machine_id: String,
    pub(crate) forge_ed25519_b64u: String,
    pub(crate) ticket: String,
    pub(crate) cnf_secret: [u8; 32],
    pub(crate) endpoints: Vec<artisan_account::endpoint::Endpoint>,
}

impl RelayDialRequest {
    #[must_use]
    pub fn machine_id(&self) -> &str {
        &self.machine_id
    }
}

impl Drop for RelayDialRequest {
    fn drop(&mut self) {
        self.cnf_secret.fill(0);
    }
}

#[derive(Debug, thiserror::Error)]
pub enum OpenRelayError {
    #[error("the Relay is turned off (AST_RELAY_URL is empty), so {machine} cannot be reached")]
    Off { machine: String },
    #[error("make a connection key for {machine}")]
    Key {
        machine: String,
        #[source]
        source: artisan_account::MachineKeyError,
    },
    #[error("ask the account service for a Relay ticket to {machine}")]
    Ticket {
        machine: String,
        #[source]
        source: artisan_account::network::NetworkError,
    },
    #[error("dial {machine} through the Relay")]
    Dial {
        machine: String,
        #[source]
        source: Box<RelayClientError>,
    },
}

impl OpenRelayError {
    pub(crate) fn relay_close(&self) -> Option<artisan_account::relay_client::RelayClose> {
        match self {
            Self::Ticket { source, .. } => {
                artisan_account::relay_client::RelayClose::of_ticket_refusal(source)
            }
            Self::Dial { source, .. } => source.relay_close(),
            Self::Off { .. } | Self::Key { .. } => None,
        }
    }
}

pub(crate) async fn open_relay(
    route: RelayRoute,
    core: CoreSessionClient,
    session: SessionToken,
    account_id: String,
    machine: AccountMachine,
) -> Result<ForgeClient, OpenRelayError> {
    let machine_id = machine.id.clone();
    if matches!(route, RelayRoute::Off) {
        return Err(OpenRelayError::Off {
            machine: machine_id,
        });
    }
    #[cfg(target_arch = "wasm32")]
    let shared = crate::core::account::loopback_origin().is_none()
        || machine.preview == artisan_account::network::PreviewRoute::Shared;
    #[cfg(not(target_arch = "wasm32"))]
    let shared = true;
    if shared
        && let RelayRoute::Dial(dial) = &route
        && let Some((url, fleet)) = dial.fleet()
    {
        return ForgeClient::hosted(url, fleet, core, session, &account_id, &machine).map_err(
            |source| OpenRelayError::Dial {
                machine: machine_id,
                source: Box::new(source),
            },
        );
    }
    let keypair =
        artisan_account::MachineKeypair::generate().map_err(|source| OpenRelayError::Key {
            machine: machine_id.clone(),
            source,
        })?;
    let public = keypair.public_b64u();
    let ticket = run_http({
        let (core, session, machine_id) = (core.clone(), session.clone(), machine.id.clone());
        async move {
            core.issue_relay_ticket(&session, &machine_id, &public)
                .await
        }
    })
    .await
    .map_err(|source| OpenRelayError::Ticket {
        machine: machine_id.clone(),
        source,
    })?;
    let request = RelayDialRequest {
        account_id,
        machine_id: machine.id,
        forge_ed25519_b64u: machine.public_key.x,
        ticket: ticket.ticket,
        cnf_secret: *keypair.secret(),
        endpoints: machine.endpoints,
    };
    let dialed = match route {
        RelayRoute::Dial(relay) => relay.dial(request, core, session).await,
        RelayRoute::Off => unreachable!("invariant: a Relay that is off was refused above"),
    };
    dialed.map_err(|source| OpenRelayError::Dial {
        machine: machine_id,
        source: Box::new(source),
    })
}

impl std::fmt::Debug for RelayRoute {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Dial(_) => f.write_str("Dial"),
            Self::Off => f.write_str("Off"),
        }
    }
}

impl std::fmt::Debug for RelayDialRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RelayDialRequest")
            .field("account_id", &self.account_id)
            .field("machine_id", &self.machine_id)
            .finish_non_exhaustive()
    }
}
