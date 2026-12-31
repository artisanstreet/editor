use super::{ForgeClient, ForgeName, InitialState, RelayClientError, Transport};
use artisan_account::endpoint::Endpoint;
use artisan_account::network::{CoreSessionClient, MachineEntry, SessionToken};
use artisan_account::relay_client::{Carrier, Fleet, RelayClient, TicketIssuer};
use std::sync::{Arc, Mutex};
#[cfg(not(target_arch = "wasm32"))]
use std::time::Duration;

#[cfg(not(target_arch = "wasm32"))]
use crate::core::runtime::{AbortOnDropHandle, runtime};

#[derive(Debug)]
pub(super) struct Routes {
    #[cfg(not(target_arch = "wasm32"))]
    endpoints: Mutex<Option<Arc<[Endpoint]>>>,
    #[cfg(not(target_arch = "wasm32"))]
    losses: std::sync::atomic::AtomicU32,
    path: Mutex<Path>,
}

#[cfg(not(target_arch = "wasm32"))]
const FIRST_RETURN: Duration = Duration::from_secs(15);
#[cfg(not(target_arch = "wasm32"))]
const SLOWEST_RETURN: Duration = Duration::from_mins(16);

#[cfg(not(target_arch = "wasm32"))]
fn return_after(losses: u32) -> Duration {
    FIRST_RETURN
        .saturating_mul(2_u32.saturating_pow(losses))
        .min(SLOWEST_RETURN)
}

#[derive(Debug)]
enum Path {
    Paused(Arc<RelayClient>),
    Hosted(Arc<RelayClient>),
    #[cfg(not(target_arch = "wasm32"))]
    Probing {
        hosted: Arc<RelayClient>,
        attempt: Arc<()>,
        _probe: AbortOnDropHandle<()>,
    },
    #[cfg(not(target_arch = "wasm32"))]
    Direct {
        hosted: Arc<RelayClient>,
        direct: Arc<RelayClient>,
    },
}

impl Path {
    fn base(&self) -> &Arc<RelayClient> {
        match self {
            Self::Paused(hosted) | Self::Hosted(hosted) => hosted,
            #[cfg(not(target_arch = "wasm32"))]
            Self::Probing { hosted, .. } | Self::Direct { hosted, .. } => hosted,
        }
    }
}

impl Routes {
    pub(super) fn new(client: Arc<RelayClient>, endpoints: Option<Arc<[Endpoint]>>) -> Self {
        #[cfg(target_arch = "wasm32")]
        drop(endpoints);
        Self {
            #[cfg(not(target_arch = "wasm32"))]
            endpoints: Mutex::new(endpoints),
            #[cfg(not(target_arch = "wasm32"))]
            losses: std::sync::atomic::AtomicU32::new(0),
            path: Mutex::new(Path::Hosted(client)),
        }
    }

    fn path(&self) -> std::sync::MutexGuard<'_, Path> {
        self.path
            .lock()
            .expect("invariant: changing Forge paths never panics")
    }

    pub(super) fn current(&self) -> Arc<RelayClient> {
        let path = self.path();
        #[cfg(not(target_arch = "wasm32"))]
        if let Path::Direct { direct, .. } = &*path {
            return Arc::clone(direct);
        }
        Arc::clone(path.base())
    }

    pub(super) fn pause(&self) {
        let mut path = self.path();
        #[cfg(not(target_arch = "wasm32"))]
        if let Path::Direct { direct, .. } = &*path {
            direct.close_all();
        }
        path.base().close_all();
        *path = Path::Paused(Arc::clone(path.base()));
    }

    fn resume(&self) {
        let mut path = self.path();
        if let Path::Paused(base) = &*path {
            *path = Path::Hosted(Arc::new(base.fresh(base.carrier())));
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn known(&self) -> std::sync::MutexGuard<'_, Option<Arc<[Endpoint]>>> {
        self.endpoints
            .lock()
            .expect("invariant: learning endpoints never panics")
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn learn(&self, endpoints: &[Endpoint]) -> bool {
        let mut known = self.known();
        let news = known.as_deref().is_some_and(|known| known != endpoints);
        if news {
            *known = Some(endpoints.into());
            self.losses.store(0, std::sync::atomic::Ordering::Relaxed);
        }
        news
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn prefer_direct(self: &Arc<Self>, retry: Arc<tokio::sync::Notify>, after: Duration) {
        let Some(endpoints) = self.known().clone() else {
            return;
        };
        let mut path = self.path();
        let Path::Hosted(base) = &*path else { return };
        let hosted = Arc::clone(base);
        let source = Arc::clone(base);
        let routes = Arc::downgrade(self);
        let attempt = Arc::new(());
        let id = Arc::clone(&attempt);
        let task = runtime().spawn(async move {
            tokio::time::sleep(after).await;
            let direct = connect_direct(&source, &endpoints).await;
            if let Some(routes) = routes.upgrade() {
                let mut path = routes.path();
                if matches!(&*path, Path::Probing { attempt, .. } if Arc::ptr_eq(attempt, &id)) {
                    match direct {
                        Some(direct) => {
                            *path = Path::Direct {
                                hosted: source,
                                direct: Arc::new(direct),
                            };
                            retry.notify_one();
                        }
                        None => *path = Path::Hosted(source),
                    }
                }
            }
        });
        *path = Path::Probing {
            hosted,
            attempt,
            _probe: AbortOnDropHandle::new(task),
        };
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn use_hosted(&self, failed: Option<&Arc<RelayClient>>) -> bool {
        let mut path = self.path();
        match &*path {
            Path::Direct { direct, hosted }
                if failed.is_none_or(|client| Arc::ptr_eq(direct, client)) =>
            {
                *path = Path::Hosted(Arc::clone(hosted));
                true
            }
            Path::Probing { hosted, .. } if failed.is_none() => {
                *path = Path::Hosted(Arc::clone(hosted));
                false
            }
            Path::Paused(_) | Path::Hosted(_) | Path::Probing { .. } | Path::Direct { .. } => false,
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
async fn connect_direct(source: &RelayClient, endpoints: &[Endpoint]) -> Option<RelayClient> {
    use artisan_account::connector::{self, Unreached};
    use artisan_account::relay_client::InitialTicket;
    if !endpoints.is_empty() {
        let attempts = connector::ladder(endpoints, None);
        let race = connector::race(attempts, |carrier| {
            let mut direct = source.fresh(carrier);
            async move {
                direct.establish(InitialTicket::Request).await?;
                Ok::<_, artisan_account::relay_client::ConnectRelayError>(direct)
            }
        });
        match tokio::time::timeout(Duration::from_secs(3), race).await {
            Ok(Ok((carrier, direct))) => {
                tracing::debug!(%carrier, "active Forge reached directly");
                return Some(direct);
            }
            Ok(Err(failures)) => {
                let error = Unreached {
                    machine: source.machine_id().to_owned(),
                    failures,
                };
                tracing::debug!(error = %error, "no advertised path to the active Forge");
            }
            Err(error) => {
                tracing::debug!(%error, machine = source.machine_id(), "direct probe timed out");
            }
        }
    }
    let direct = source.fresh(source.carrier());
    match direct.punch(artisan_account::stun::CLOUDFLARE_STUN).await {
        Ok(forge) => {
            tracing::debug!(%forge, machine = source.machine_id(), "active Forge reached over QUIC");
            Some(direct)
        }
        Err(error) => {
            tracing::debug!(machine = source.machine_id(), error = %diagnostics::chain(&error), "remaining on the shared Relay");
            None
        }
    }
}

impl ForgeClient {
    pub(crate) fn hosted(
        base_url: &str,
        fleet: &Fleet,
        core: CoreSessionClient,
        session: SessionToken,
        account: &str,
        machine: &MachineEntry,
    ) -> Result<Self, RelayClientError> {
        let base = RelayClient::prepare(
            Carrier::Relay {
                base_url: base_url.to_owned(),
            },
            account,
            &machine.id,
            &machine.public_key.x,
            TicketIssuer::Editor {
                core,
                session,
                fleet: fleet.clone(),
            },
        )
        .map_err(RelayClientError::Prepare)?;
        let routes = Routes::new(Arc::new(base), Some(machine.endpoints.clone().into()));
        Ok(Self {
            name: Arc::new(std::sync::RwLock::new(ForgeName::on(&machine.label))),
            http: reqwest::Client::new(),
            transport: Transport::Relay(Arc::new(routes)),
            initial_state: Arc::new(Mutex::new(InitialState::Empty)),
            lane: None,
        })
    }

    fn routes(&self) -> Option<&Arc<Routes>> {
        match &self.transport {
            Transport::Relay(routes) => Some(routes),
            #[cfg(not(target_arch = "wasm32"))]
            Transport::Direct(_) => None,
        }
    }

    pub(crate) fn route_demand(&self, active: bool, retry: Arc<tokio::sync::Notify>) {
        if let Some(routes) = self.routes() {
            routes.resume();
            #[cfg(not(target_arch = "wasm32"))]
            if active {
                routes.prefer_direct(retry, Duration::ZERO);
            } else {
                routes.use_hosted(None);
            }
            #[cfg(target_arch = "wasm32")]
            drop((active, retry));
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn reachable_at(
        &self,
        endpoints: &[Endpoint],
        active: bool,
        retry: Arc<tokio::sync::Notify>,
    ) {
        if let Some(routes) = self.routes()
            && routes.learn(endpoints)
            && active
        {
            routes.use_hosted(None);
            routes.prefer_direct(retry, Duration::ZERO);
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn fallback(
        &self,
        failed: Option<&Arc<RelayClient>>,
        retry: &Arc<tokio::sync::Notify>,
    ) -> bool {
        let Some(routes) = self.routes() else {
            return false;
        };
        let lost = failed.is_some() && routes.use_hosted(failed);
        if lost {
            let losses = routes
                .losses
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            routes.prefer_direct(Arc::clone(retry), return_after(losses));
        }
        lost
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) const fn fallback(
        &self,
        _failed: Option<&Arc<RelayClient>>,
        _retry: &Arc<tokio::sync::Notify>,
    ) -> bool {
        false
    }
}
