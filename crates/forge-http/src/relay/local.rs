use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use hyper_util::rt::TokioIo;
use std::path::PathBuf;
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
use tokio_tungstenite::tungstenite::protocol::{Role, WebSocketConfig};

const MESSAGE_LIMIT: usize = 256 * 1024;

#[derive(Clone)]
struct Local {
    app: crate::routes::App,
    data_dir: PathBuf,
    core: crate::core::CoreClient,
}

#[derive(Debug, thiserror::Error)]
enum Refusal {
    #[error("read this Forge's account enrollment")]
    Identity(#[source] crate::sync::MachineIdentityError),
    #[error("this Forge is not enrolled in an account")]
    NotEnrolled,
    #[error("this Forge is machine {machine} of account {account}, not the requested route")]
    OtherMachine { account: String, machine: String },
    #[error("the request is not a WebSocket upgrade")]
    NotWebSocket,
    #[error("the connection cannot be upgraded")]
    NotUpgradable,
}

impl IntoResponse for Refusal {
    fn into_response(self) -> Response {
        let status = match self {
            Self::Identity(_) => StatusCode::INTERNAL_SERVER_ERROR,
            Self::NotEnrolled | Self::OtherMachine { .. } => StatusCode::NOT_FOUND,
            Self::NotWebSocket => StatusCode::BAD_REQUEST,
            Self::NotUpgradable => StatusCode::UPGRADE_REQUIRED,
        };
        (status, self.to_string()).into_response()
    }
}

pub(crate) fn router(
    app: crate::routes::App,
    data_dir: PathBuf,
    core: crate::core::CoreClient,
) -> axum::Router {
    axum::Router::new()
        .route("/v1/route/{account}/{machine}", axum::routing::get(open))
        .with_state(Local {
            app,
            data_dir,
            core,
        })
}

fn header_is(headers: &HeaderMap, name: header::HeaderName, expected: &str) -> bool {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| {
            value
                .split(',')
                .any(|token| token.trim().eq_ignore_ascii_case(expected))
        })
}

async fn open(
    State(local): State<Local>,
    Path((account, machine)): Path<(String, String)>,
    mut request: Request,
) -> Result<Response, Refusal> {
    let identity = crate::sync::load_machine_identity(&local.data_dir)
        .map_err(Refusal::Identity)?
        .ok_or(Refusal::NotEnrolled)?;
    if identity.account_id != account || identity.machine_id != machine {
        return Err(Refusal::OtherMachine {
            account: identity.account_id,
            machine: identity.machine_id,
        });
    }
    let headers = request.headers();
    if !header_is(headers, header::UPGRADE, "websocket")
        || !header_is(headers, header::CONNECTION, "upgrade")
        || !header_is(headers, header::SEC_WEBSOCKET_VERSION, "13")
    {
        return Err(Refusal::NotWebSocket);
    }
    let accept = headers
        .get(header::SEC_WEBSOCKET_KEY)
        .map(|key| derive_accept_key(key.as_bytes()))
        .ok_or(Refusal::NotWebSocket)?;
    if request
        .extensions()
        .get::<hyper::upgrade::OnUpgrade>()
        .is_none()
    {
        return Err(Refusal::NotUpgradable);
    }
    let upgrading = hyper::upgrade::on(&mut request);
    let peer = super::Peer {
        machine_secret: identity.secret,
        account: identity.account_id,
        machine: identity.machine_id,
        core: local.core,
        app: local.app.clone(),
        stun_server: artisan_account::stun::CLOUDFLARE_STUN.to_owned(),
    };
    let shutdown = local.app.shutdown.clone();
    local.app.tasks.spawn(async move {
        let upgraded = match upgrading.await {
            Ok(upgraded) => upgraded,
            Err(error) => {
                tracing::debug!(machine = %peer.machine, %error, "the local Relay client left during the upgrade");
                return;
            }
        };
        let machine = peer.machine.clone();
        let config = WebSocketConfig::default()
            .max_message_size(Some(MESSAGE_LIMIT))
            .max_frame_size(Some(MESSAGE_LIMIT));
        let socket = tokio_tungstenite::WebSocketStream::from_raw_socket(
            TokioIo::new(upgraded),
            Role::Server,
            Some(config),
        )
        .await;
        tokio::select! {
            () = shutdown.cancelled() => {}
            served = super::serve_local(socket, peer) => {
                if let Err(error) = served {
                    tracing::debug!(%machine, error = diagnostics::chain(&error), "local Relay client failed");
                }
            }
        }
    });
    Ok((
        StatusCode::SWITCHING_PROTOCOLS,
        [
            (header::UPGRADE, "websocket".to_owned()),
            (header::CONNECTION, "Upgrade".to_owned()),
            (header::SEC_WEBSOCKET_ACCEPT, accept),
        ],
    )
        .into_response())
}

#[cfg(test)]
#[path = "../../tests/relay/local.rs"]
mod tests;
