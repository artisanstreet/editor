use super::place::{Desktop, WindowsComputer};
use crate::routes::{App, Client};
use artisan_api::DeviceId;
use axum::{Extension, Json, Router, extract::State, routing::post};
use desktop_service::platform::Connector;
use forge_computer::{
    CALLS_PATH, Computers, Desk, Held, NamesWindows, PeerAnswer, PeerCall, Service, WAIT_PATH,
    WITHDRAW_PATH,
};
use forge_mcp::machines::Machines;
use forge_store::{DeviceCertificate, Store};
use futures::future::BoxFuture;
use std::{sync::Arc, time::Duration};

const RECHECK: Duration = Duration::from_secs(2);

impl NamesWindows for WindowsComputer {
    fn name(&self) -> BoxFuture<'_, String> {
        Box::pin(self.computer_name())
    }
}

pub(crate) fn computers(
    desktop: &Desktop,
    connector: impl Connector,
    machines: Machines,
) -> Computers {
    match desktop {
        Desktop::Here(here) => Computers::desk(
            Desk::new(Arc::clone(&here.hub), here.facts(), Service(connector)),
            machines,
        ),
        Desktop::InWsl(windows) => {
            let windows: Arc<dyn NamesWindows> = Arc::<WindowsComputer>::clone(windows);
            Computers::in_wsl(windows, machines)
        }
    }
}

pub(crate) fn routes() -> Router<App> {
    Router::new()
        .route(CALLS_PATH, post(start))
        .route(WAIT_PATH, post(wait))
        .route(WITHDRAW_PATH, post(withdraw))
}

async fn removed(store: Store, certificate: DeviceCertificate) {
    loop {
        tokio::time::sleep(RECHECK).await;
        match store.is_authorized(&certificate).await {
            Ok(Some(_)) => {}
            Ok(None) => return,
            Err(error) => {
                tracing::warn!(error = %diagnostics::chain(&error), "stop a computer call whose client can't be checked");
                return;
            }
        }
    }
}

async fn start(
    State(app): State<App>,
    Extension(device): Extension<DeviceId>,
    client: Option<Extension<Client>>,
    Json(call): Json<PeerCall>,
) -> Json<PeerAnswer> {
    let answer = match client {
        Some(Extension(client)) => {
            let gone = removed(app.hub.store().clone(), client.certificate);
            app.computers.start_for_peer(&device, call, gone).await
        }
        None => {
            app.computers
                .start_for_peer(&device, call, std::future::pending())
                .await
        }
    };
    Json(answer)
}

async fn wait(State(app): State<App>, Json(call): Json<Held>) -> Json<PeerAnswer> {
    Json(app.computers.wait_for_peer(&call).await)
}

async fn withdraw(State(app): State<App>, Json(call): Json<Held>) -> Json<PeerAnswer> {
    Json(app.computers.withdraw_for_peer(&call))
}

#[cfg(test)]
#[path = "../../tests/desktop/computer.rs"]
pub(crate) mod tests;
