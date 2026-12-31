use artisan_api::ThreadId;
use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use forge_browser::{Broker, BrowserMcp, Peers};
use forge_computer::{ComputerMcp, Computers};
use forge_mcp::{ArtisanMcp, ToolSet};
use forge_runs::Hub;
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;
use tracing::Instrument as _;

#[derive(Debug, thiserror::Error)]
pub enum StartGatewayError {
    #[error("listen for the MCP gateway on loopback")]
    Bind(#[source] std::io::Error),
    #[error("read the MCP gateway's address")]
    Address(#[source] std::io::Error),
}

pub(crate) async fn start(
    hub: &Hub,
    machines: forge_mcp::machines::Machines,
    browsers: &Broker,
    computers: Computers,
    shutdown: CancellationToken,
    tasks: &TaskTracker,
) -> Result<(), StartGatewayError> {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(StartGatewayError::Bind)?;
    let address = listener.local_addr().map_err(StartGatewayError::Address)?;
    hub.set_gateway(format!("http://{address}/mcp/"));
    machines.follow_all(hub).await;
    let peers = Peers::new(machines.clone(), browsers.clone());
    tasks.spawn(peers.clone().keep_looking(shutdown.clone()));
    tasks.spawn(
        computers
            .clone()
            .keep_offering(hub.clone(), shutdown.clone()),
    );
    let artisan = Served {
        hub: hub.clone(),
        set: ArtisanMcp::new(hub.clone(), machines),
    };
    let mut app = Router::new()
        .route(
            "/mcp/artisan/{token}",
            post(serve::<ArtisanMcp>).get(no_stream).delete(no_stream),
        )
        .with_state(artisan);
    app = app.merge(
        Router::new()
            .route(
                &format!("/mcp/{}/{{token}}", forge_engines::BROWSER_MCP),
                post(serve::<BrowserMcp>).get(no_stream).delete(no_stream),
            )
            .with_state(Served {
                hub: hub.clone(),
                set: BrowserMcp::new(hub.clone(), peers),
            }),
    );
    app = app.merge(
        Router::new()
            .route(
                &format!("/mcp/{}/{{token}}", forge_engines::COMPUTER_MCP),
                post(serve::<ComputerMcp>).get(no_stream).delete(no_stream),
            )
            .with_state(Served {
                hub: hub.clone(),
                set: ComputerMcp::new(hub.clone(), computers),
            }),
    );
    tasks.spawn(async move {
        if let Err(error) = axum::serve(listener, app)
            .with_graceful_shutdown(shutdown.cancelled_owned())
            .await
        {
            tracing::error!(%address, "MCP gateway stopped: {error}");
        }
    });
    tracing::info!(%address, "MCP gateway is serving");
    Ok(())
}

#[derive(Clone)]
struct Served<T> {
    hub: Hub,
    set: T,
}

async fn serve<T: ToolSet<Caller = ThreadId> + Clone + 'static>(
    State(served): State<Served<T>>,
    Path(token): Path<String>,
    body: Bytes,
) -> Response {
    let admitted = served.hub.gateway_caller(&token);
    if matches!(admitted, Err(forge_runs::GatewayRefusal::Unknown)) {
        return (StatusCode::NOT_FOUND, "This MCP address is not valid.").into_response();
    }
    let body: Value = match serde_json::from_slice(&body) {
        Ok(body) => body,
        Err(error) => {
            let reply = json!({
                "jsonrpc": "2.0",
                "id": null,
                "error": { "code": -32700, "message": format!("That isn't JSON: {error}") },
            });
            return (StatusCode::BAD_REQUEST, axum::Json(reply)).into_response();
        }
    };
    let reply = match admitted {
        Ok(caller) => {
            let span = tracing::info_span!(
                "gateway",
                server = served.set.name(),
                thread = %caller.thread,
                run = tracing::field::Empty
            );
            if let Some(run) = served.hub.live_run(&caller.thread) {
                span.record("run", tracing::field::display(run));
            }
            forge_mcp::server::handle(&served.set, &caller, body)
                .instrument(span)
                .await
        }
        Err(refusal) => forge_mcp::server::refuse(&refusal, &body),
    };
    reply.map_or_else(
        || StatusCode::ACCEPTED.into_response(),
        |reply| axum::Json(reply).into_response(),
    )
}

async fn no_stream() -> StatusCode {
    StatusCode::METHOD_NOT_ALLOWED
}
