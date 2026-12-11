use std::path::PathBuf;
use std::time::Duration;

const CONFIG_SYNC_INTERVAL: Duration = Duration::from_mins(5);
const RELAY_BACKOFF_MIN: Duration = Duration::from_secs(1);
const RELAY_BACKOFF_MAX: Duration = Duration::from_secs(60);
const RELAY_HEALTHY_AFTER: Duration = Duration::from_secs(60);

const DEFAULT_RELAY_URL: &str = "wss://relay.editor.artisan.st";

fn relay_url() -> Option<String> {
    std::env::var("AST_RELAY_URL").map_or_else(
        |_| Some(DEFAULT_RELAY_URL.to_owned()),
        |url| Some(url.trim().to_owned()).filter(|url| !url.is_empty()),
    )
}

pub(crate) fn machines(data_dir: &std::path::Path) -> forge_mcp::machines::Machines {
    let identity = match crate::sync::load_machine_identity(data_dir) {
        Ok(Some(identity)) => identity,
        Ok(None) => return forge_mcp::machines::Machines::Unenrolled,
        Err(error) => {
            tracing::warn!(
                error = diagnostics::chain(&error),
                "agents can reach only this machine"
            );
            return forge_mcp::machines::Machines::Unenrolled;
        }
    };
    let Some(relay) = relay_url() else {
        return forge_mcp::machines::Machines::Unenrolled;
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
        Ok(core) => forge_mcp::machines::Machines::enrolled(core, relay),
        Err(error) => {
            tracing::warn!(
                machine = %machine,
                error = diagnostics::chain(&error),
                "agents can reach only this machine"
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
) {
    let identity = match crate::sync::load_machine_identity(&data_dir) {
        Ok(Some(identity)) => identity,
        Ok(None) => return,
        Err(error) => {
            tracing::warn!(error = diagnostics::chain(&error), "account services off");
            return;
        }
    };
    let account_id = identity.account_id.clone();
    tracing::info!(machine = %identity.machine_id, "account services starting");
    tasks.spawn(crate::sync::run_config_loop(
        data_dir,
        app.hub.clone(),
        identity.clone(),
        shutdown.clone(),
        CONFIG_SYNC_INTERVAL,
    ));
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
    let mut backoff = RELAY_BACKOFF_MIN;
    let mut failing = false;
    while !shutdown.is_cancelled() {
        let started = tokio::time::Instant::now();
        let turn = relay_turn(&client, &ws_url, machine_id, account_id, secret, &app);
        let result = tokio::select! {
            result = turn => result,
            () = shutdown.cancelled() => return Ok(()),
        };
        if started.elapsed() >= RELAY_HEALTHY_AFTER {
            backoff = RELAY_BACKOFF_MIN;
            failing = false;
        }
        if let Err(error) = result {
            if failing {
                tracing::debug!(
                    machine = machine_id,
                    error = diagnostics::chain(&error),
                    "Relay connection ended"
                );
            } else {
                tracing::warn!(
                    machine = machine_id,
                    error = diagnostics::chain(&error),
                    "Relay connection ended"
                );
                failing = true;
            }
        }
        tokio::select! {
            () = shutdown.cancelled() => return Ok(()),
            () = tokio::time::sleep(backoff) => {},
        }
        backoff = (backoff * 2).min(RELAY_BACKOFF_MAX);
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
        machine_secret: *secret,
        account: account_id.to_owned(),
        machine: machine_id.to_owned(),
        core: client.clone(),
        app: app.clone(),
    })
    .await?;
    Ok(())
}
