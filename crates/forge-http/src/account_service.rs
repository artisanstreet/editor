use crate::endpoints::{DIRECT_PORT, DirectPort, FALLBACK_DIRECT_PORT, Stack};
use artisan_account::relay_client::{Redial, RelayClose};
use std::path::PathBuf;
use std::time::Duration;

const CONFIG_SYNC_INTERVAL: Duration = Duration::from_mins(5);
const KEY_REGISTRATION_RETRY: Duration = Duration::from_secs(600);
const RELAY_BACKOFF_MIN: Duration = Duration::from_secs(1);
const RELAY_BACKOFF_MAX: Duration = Duration::from_secs(60);
const RELAY_HEALTHY_AFTER: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RelayPace {
    backoff: Duration,
}

impl RelayPace {
    pub(crate) const START: Self = Self {
        backoff: RELAY_BACKOFF_MIN,
    };

    pub(crate) fn after_turn(
        self,
        lasted: Duration,
        close: Option<RelayClose>,
    ) -> (Option<Duration>, Self) {
        let backoff = if lasted >= RELAY_HEALTHY_AFTER {
            RELAY_BACKOFF_MIN
        } else {
            self.backoff
        };
        (
            Redial::after(close).delay(backoff),
            Self {
                backoff: (backoff * 2).min(RELAY_BACKOFF_MAX),
            },
        )
    }
}

const DEFAULT_RELAY_URL: &str = "wss://relay.editor.artisan.st";

fn relay_url() -> Option<String> {
    std::env::var("AST_RELAY_URL").map_or_else(
        |_| Some(DEFAULT_RELAY_URL.to_owned()),
        |url| Some(url.trim().to_owned()).filter(|url| !url.is_empty()),
    )
}

pub(crate) fn start_machine_services(
    data_dir: &std::path::Path,
    store: &forge_store::Store,
    shutdown: &tokio_util::sync::CancellationToken,
    tasks: &tokio_util::task::TaskTracker,
) -> forge_mcp::machines::Machines {
    let identity = match crate::sync::load_machine_identity(data_dir) {
        Ok(Some(identity)) => identity,
        Ok(None) => return forge_mcp::machines::Machines::Unenrolled,
        Err(error) => {
            tracing::warn!(
                error = diagnostics::chain(&error),
                "device notifications are off and agents can reach only this machine"
            );
            return forge_mcp::machines::Machines::Unenrolled;
        }
    };
    let machine = identity.machine_id.clone();
    match artisan_account::CoreMachineClient::new(
        &crate::core::core_base_url(None),
        artisan_account::MachineCredential::new(
            identity.account_id,
            identity.machine_id,
            identity.secret,
        ),
    ) {
        Ok(core) => {
            crate::push::start(store, core.clone(), shutdown, tasks);
            match relay_url() {
                Some(relay) => forge_mcp::machines::Machines::enrolled(core, relay),
                None => forge_mcp::machines::Machines::Unenrolled,
            }
        }
        Err(error) => {
            tracing::warn!(
                machine = %machine,
                error = diagnostics::chain(&error),
                "device notifications are off and agents can reach only this machine"
            );
            forge_mcp::machines::Machines::Unenrolled
        }
    }
}

pub(crate) async fn run(
    data_dir: PathBuf,
    app: crate::routes::App,
    shutdown: tokio_util::sync::CancellationToken,
    tasks: tokio_util::task::TaskTracker,
    direct_port: tokio::sync::watch::Sender<Option<DirectPort>>,
) {
    let identity = match crate::sync::load_machine_identity(&data_dir) {
        Ok(Some(identity)) => identity,
        Ok(None) => {
            crate::credentials::apply(&data_dir, app.hub.engines(), None).await;
            return;
        }
        Err(error) => {
            tracing::warn!(error = diagnostics::chain(&error), "account services off");
            return;
        }
    };
    let account_id = identity.account_id.clone();
    tracing::info!(machine = %identity.machine_id, "account services starting");
    tasks.spawn(crate::credentials::run(
        data_dir.clone(),
        app.hub.engines().clone(),
        shutdown.clone(),
    ));
    tasks.spawn(crate::sync::run_config_loop(
        data_dir,
        app.hub.clone(),
        identity.clone(),
        shutdown.clone(),
        CONFIG_SYNC_INTERVAL,
    ));
    tasks.spawn(crate::settings::run(
        identity.clone(),
        app.hub.clone(),
        shutdown.clone(),
    ));
    tasks.spawn(register_ml_dsa_key(identity.clone(), shutdown.clone()));
    spawn_direct(&identity, &app, &shutdown, &tasks, direct_port).await;
    let Some(url) = relay_url() else {
        tracing::info!("AST_RELAY_URL is empty; the Relay connector stays off");
        return;
    };
    if let Err(error) = relay_loop(
        &url,
        &identity.machine_id,
        &account_id,
        &identity.secret,
        app,
        &shutdown,
    )
    .await
    {
        tracing::warn!(
            machine = %identity.machine_id,
            error = diagnostics::chain(&error),
            "Relay connector off"
        );
    }
}

async fn register_ml_dsa_key(
    identity: crate::sync::MachineIdentity,
    shutdown: tokio_util::sync::CancellationToken,
) {
    let core = match crate::core::CoreClient::new(&crate::core::core_base_url(None)) {
        Ok(core) => core,
        Err(error) => {
            tracing::warn!(machine = %identity.machine_id, error = diagnostics::chain(&error), "this machine's ML-DSA-65 key stays unregistered");
            return;
        }
    };
    loop {
        match core
            .register_ml_dsa_key(&identity.machine_id, &identity.secret)
            .await
        {
            Ok(()) => {
                tracing::info!(machine = %identity.machine_id, "registered this machine's ML-DSA-65 key");
                return;
            }
            Err(error) => {
                tracing::warn!(machine = %identity.machine_id, error = diagnostics::chain(&error), "couldn't register this machine's ML-DSA-65 key; trying again later");
            }
        }
        tokio::select! {
            () = shutdown.cancelled() => return,
            () = tokio::time::sleep(KEY_REGISTRATION_RETRY) => {}
        }
    }
}

#[derive(Debug, thiserror::Error)]
enum DirectListenError {
    #[error(transparent)]
    Core(#[from] crate::core::BuildCoreClientError),
    #[error("listen for direct connections on port {port}")]
    Bind {
        port: u16,
        #[source]
        source: std::io::Error,
    },
}

fn bind_dual_stack(port: u16) -> std::io::Result<std::net::TcpListener> {
    let socket = socket2::Socket::new(
        socket2::Domain::IPV6,
        socket2::Type::STREAM,
        Some(socket2::Protocol::TCP),
    )?;
    socket.set_only_v6(false)?;
    #[cfg(unix)]
    socket.set_reuse_address(true)?;
    socket.bind(&std::net::SocketAddr::from((std::net::Ipv6Addr::UNSPECIFIED, port)).into())?;
    socket.listen(1024)?;
    socket.set_nonblocking(true)?;
    Ok(socket.into())
}

async fn bind_direct(port: u16) -> Result<(tokio::net::TcpListener, Stack), DirectListenError> {
    let dual = bind_dual_stack(port).and_then(tokio::net::TcpListener::from_std);
    match dual {
        Ok(listener) => Ok((listener, Stack::Dual)),
        Err(dual) => {
            tracing::debug!(error = %dual, port, "no dual-stack listener; listening on IPv4 only");
            let address = std::net::SocketAddr::from((std::net::Ipv4Addr::UNSPECIFIED, port));
            let listener = tokio::net::TcpListener::bind(address)
                .await
                .map_err(|source| DirectListenError::Bind { port, source })?;
            Ok((listener, Stack::V4))
        }
    }
}

struct DirectListener {
    listener: tokio::net::TcpListener,
    stack: Stack,
    selection: DirectPort,
}

async fn bind_first_free(
    preferred: u16,
    fallback: u16,
) -> Result<DirectListener, DirectListenError> {
    let (selection, (listener, stack)) = match bind_direct(preferred).await {
        Ok(bound) => (DirectPort::Primary, bound),
        Err(error) => {
            tracing::info!(
                error = diagnostics::chain(&error),
                fallback,
                "trying the fallback port for direct connections"
            );
            (DirectPort::Fallback, bind_direct(fallback).await?)
        }
    };
    Ok(DirectListener {
        listener,
        stack,
        selection,
    })
}

async fn spawn_direct(
    identity: &crate::sync::MachineIdentity,
    app: &crate::routes::App,
    shutdown: &tokio_util::sync::CancellationToken,
    tasks: &tokio_util::task::TaskTracker,
    direct_port: tokio::sync::watch::Sender<Option<DirectPort>>,
) {
    let bound = async {
        let core = crate::core::CoreClient::new(&crate::core::core_base_url(None))?;
        let direct = bind_first_free(DIRECT_PORT, FALLBACK_DIRECT_PORT).await?;
        Ok::<_, DirectListenError>((core, direct))
    };
    let (core, direct) = match bound.await {
        Ok(bound) => bound,
        Err(error) => {
            tracing::warn!(
                machine = %identity.machine_id,
                error = diagnostics::chain(&error),
                "direct connections off"
            );
            return;
        }
    };
    let peer = crate::relay::Peer {
        machine_secret: identity.secret,
        account: identity.account_id.clone(),
        machine: identity.machine_id.clone(),
        core,
        app: app.clone(),
        stun_server: artisan_account::stun::CLOUDFLARE_STUN.to_owned(),
    };
    direct.start(peer, shutdown, tasks, direct_port);
}

impl DirectListener {
    fn start(
        self,
        peer: crate::relay::Peer,
        shutdown: &tokio_util::sync::CancellationToken,
        tasks: &tokio_util::task::TaskTracker,
        direct_port: tokio::sync::watch::Sender<Option<DirectPort>>,
    ) {
        let Self {
            listener,
            stack,
            selection,
        } = self;
        let port = selection.number();
        direct_port.send_modify(|active| *active = Some(selection));
        tracing::info!(machine = %peer.machine, port, ?stack, "listening for direct connections");
        let publisher = crate::endpoints::Publisher {
            core: peer.core.clone(),
            machine: peer.machine.clone(),
            secret: peer.machine_secret,
            stack,
            port,
        };
        let shutdown = shutdown.clone();
        tasks.spawn(async move {
            let result = tokio::select! {
                result = crate::relay::serve_direct(listener, peer, shutdown) => result,
                never = publisher.run() => never,
            };
            if let Err(error) = result {
                tracing::warn!(machine = %publisher.machine, error = diagnostics::chain(&error), "direct connections stopped");
            }
            direct_port.send_modify(|active| *active = None);
        });
    }
}

#[derive(Debug, thiserror::Error)]
enum RelayLoopError {
    #[error(transparent)]
    Core(#[from] crate::core::BuildCoreClientError),
}

#[derive(Debug, thiserror::Error)]
enum RelayTurnError {
    #[error("issue a Relay ticket for machine {machine}")]
    Ticket {
        machine: String,
        #[source]
        source: crate::core::CoreCallError,
    },
    #[error(transparent)]
    Serve(#[from] crate::relay::ServeChannelError),
}

impl RelayTurnError {
    fn relay_close(&self) -> Option<RelayClose> {
        match self {
            Self::Serve(error) => error.relay_close(),
            Self::Ticket { source, .. } => match source {
                crate::core::CoreCallError::Refused { status, .. }
                    if *status == reqwest::StatusCode::TOO_MANY_REQUESTS =>
                {
                    Some(RelayClose::OverQuota)
                }
                crate::core::CoreCallError::Refused { .. }
                | crate::core::CoreCallError::Proof { .. }
                | crate::core::CoreCallError::Encode { .. }
                | crate::core::CoreCallError::Reach { .. }
                | crate::core::CoreCallError::Decode { .. } => None,
            },
        }
    }
}

async fn relay_loop(
    relay_base_url: &str,
    machine_id: &str,
    account_id: &str,
    secret: &[u8; 32],
    app: crate::routes::App,
    shutdown: &tokio_util::sync::CancellationToken,
) -> Result<(), RelayLoopError> {
    let core_base_url = crate::core::core_base_url(None);
    let client = crate::core::CoreClient::new(&core_base_url)?;
    let ws_url = format!(
        "{}/v1/route/{account_id}/{machine_id}",
        relay_base_url.trim_end_matches('/')
    )
    .replacen("https://", "wss://", 1)
    .replacen("http://", "ws://", 1);
    let mut pace = RelayPace::START;
    let mut failing = false;
    while !shutdown.is_cancelled() {
        let started = tokio::time::Instant::now();
        let turn = relay_turn(&client, &ws_url, machine_id, account_id, secret, &app);
        let result = tokio::select! {
            result = turn => result,
            () = shutdown.cancelled() => return Ok(()),
        };
        let lasted = started.elapsed();
        if lasted >= RELAY_HEALTHY_AFTER {
            failing = false;
        }
        let close = match &result {
            Ok(()) => None,
            Err(error) => error.relay_close(),
        };
        let (wait, next) = pace.after_turn(lasted, close);
        pace = next;
        let Some(wait) = wait else {
            tracing::warn!(
                machine = machine_id,
                close = close.as_ref().map(tracing::field::display),
                "the Relay turned this machine away for good; the Relay connector stays off until Forge restarts"
            );
            return Ok(());
        };
        match (close, result) {
            (Some(close), _) => tracing::warn!(
                machine = machine_id,
                %close,
                wait_secs = wait.as_secs(),
                "the Relay turned this machine away"
            ),
            (None, Err(error)) if failing => tracing::debug!(
                machine = machine_id,
                error = diagnostics::chain(&error),
                "Relay connection ended"
            ),
            (None, Err(error)) => {
                tracing::warn!(
                    machine = machine_id,
                    error = diagnostics::chain(&error),
                    "Relay connection ended"
                );
                failing = true;
            }
            (None, Ok(())) => {}
        }
        tokio::select! {
            () = shutdown.cancelled() => return Ok(()),
            () = tokio::time::sleep(wait) => {},
        }
    }
    Ok(())
}

async fn relay_turn(
    client: &crate::core::CoreClient,
    ws_url: &str,
    machine_id: &str,
    account_id: &str,
    secret: &[u8; 32],
    app: &crate::routes::App,
) -> Result<(), RelayTurnError> {
    let issued = client
        .issue_relay_ticket(machine_id, secret)
        .await
        .map_err(|source| RelayTurnError::Ticket {
            machine: machine_id.to_owned(),
            source,
        })?;
    crate::relay::serve_channel(crate::relay::Tunnel {
        ws_url: ws_url.to_owned(),
        ticket: issued.ticket,
        peer: crate::relay::Peer {
            machine_secret: *secret,
            account: account_id.to_owned(),
            machine: machine_id.to_owned(),
            core: client.clone(),
            app: app.clone(),
            stun_server: artisan_account::stun::CLOUDFLARE_STUN.to_owned(),
        },
    })
    .await?;
    Ok(())
}

#[cfg(test)]
#[path = "../tests/account_service/relay.rs"]
mod relay_tests;

#[cfg(test)]
#[path = "../tests/account_service/unit.rs"]
mod tests;
