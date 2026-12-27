use crate::{Preview, header_value, no_store};
use axum::{
    extract::{
        Path, State,
        ws::{CloseFrame, Message as BrowserFrame, WebSocket, WebSocketUpgrade},
    },
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use futures::{SinkExt as _, StreamExt as _};
use std::{sync::Arc, time::Duration};
use tokio::net::TcpStream;
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, connect_async_tls_with_config,
    tungstenite::{self, Message as RelayFrame, protocol::WebSocketConfig},
};

const FRAME_LIMIT: usize = 256 * 1024 + 4;
const OPEN_TIMEOUT: Duration = Duration::from_secs(5);
const LOCAL_OPEN_TIMEOUT: Duration = Duration::from_secs(1);

type RelaySocket = WebSocketStream<MaybeTlsStream<TcpStream>>;

#[derive(Debug, thiserror::Error)]
pub(crate) enum BridgeError {
    #[error("connect to Forge from the Editor’s origin")]
    Origin,
    #[error("sign in to connect to Forge")]
    SignedOut,
    #[error("read the Editor session")]
    Session(#[source] crate::auth::AuthError),
    #[error("the requested Forge does not belong to this Editor session")]
    Route,
    #[error("the Editor has reached its Relay connection limit")]
    Capacity,
    #[error("Relay did not accept the connection within five seconds")]
    Timeout(#[source] tokio::time::error::Elapsed),
    #[error("open the Relay WebSocket")]
    Connect(#[source] Box<tungstenite::Error>),
}

impl IntoResponse for BridgeError {
    fn into_response(self) -> Response {
        let status = match self {
            Self::Origin | Self::Route => StatusCode::FORBIDDEN,
            Self::SignedOut => StatusCode::UNAUTHORIZED,
            Self::Capacity | Self::Session(_) => StatusCode::SERVICE_UNAVAILABLE,
            Self::Timeout(_) => StatusCode::GATEWAY_TIMEOUT,
            Self::Connect(_) => StatusCode::BAD_GATEWAY,
        };
        no_store((status, self.to_string()).into_response())
    }
}

fn valid_route(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._~-".contains(&byte))
}

enum Target {
    Fleet,
    Machine(String),
}

pub(crate) async fn fleet(
    State(preview): State<Preview>,
    Path(account): Path<String>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Result<Response, BridgeError> {
    bridge(preview, account, Target::Fleet, headers, upgrade).await
}

pub(crate) async fn route(
    State(preview): State<Preview>,
    Path((account, machine)): Path<(String, String)>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Result<Response, BridgeError> {
    if !valid_route(&machine) {
        return Err(BridgeError::Route);
    }
    bridge(preview, account, Target::Machine(machine), headers, upgrade).await
}

#[expect(
    clippy::print_stderr,
    reason = "the standalone preview writes background socket errors to its service journal"
)]
async fn bridge(
    preview: Preview,
    account: String,
    target: Target,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Result<Response, BridgeError> {
    if header_value(&headers, header::ORIGIN) != Some(&preview.0.origin) {
        return Err(BridgeError::Origin);
    }
    let session = preview
        .0
        .login
        .session(&headers)
        .map_err(BridgeError::Session)?
        .ok_or(BridgeError::SignedOut)?;
    if account != session.account || !valid_route(&account) {
        return Err(BridgeError::Route);
    }
    let permit = Arc::clone(&preview.0.sockets)
        .try_acquire_owned()
        .map_err(|_no_permit| BridgeError::Capacity)?;
    let relay = match target {
        Target::Fleet => open_hosted(format!("{}/v1/fleet/{account}", preview.0.relay)).await?,
        Target::Machine(machine) => {
            let hosted =
                || open_hosted(format!("{}/v1/route/{account}/{machine}", preview.0.relay));
            match open_local(&preview, &account, &machine).await {
                LocalRoute::Open(forge) => *forge,
                LocalRoute::OtherMachine => hosted().await?,
                LocalRoute::Unavailable(error) => {
                    eprintln!("{}", diagnostics::chain(&error));
                    hosted().await?
                }
            }
        }
    };
    Ok(upgrade
        .max_frame_size(FRAME_LIMIT)
        .max_message_size(FRAME_LIMIT)
        .on_upgrade(move |browser| async move {
            let _permit = permit;
            if let Err(error) = forward(browser, relay).await {
                eprintln!("{error}");
            }
        }))
}

fn socket_config() -> WebSocketConfig {
    WebSocketConfig::default()
        .max_message_size(Some(FRAME_LIMIT))
        .max_frame_size(Some(FRAME_LIMIT))
}

async fn open_hosted(url: String) -> Result<RelaySocket, BridgeError> {
    let (relay, _) = tokio::time::timeout(
        OPEN_TIMEOUT,
        connect_async_tls_with_config(
            url,
            Some(socket_config()),
            false,
            Some(artisan_account::relay_client::tls_connector()),
        ),
    )
    .await
    .map_err(BridgeError::Timeout)?
    .map_err(|source| BridgeError::Connect(Box::new(source)))?;
    Ok(relay)
}

#[derive(Debug, thiserror::Error)]
enum LocalError {
    #[error("the local Forge at {forge} did not answer within one second")]
    Timeout {
        forge: std::net::SocketAddr,
        #[source]
        source: tokio::time::error::Elapsed,
    },
    #[error("open a route to machine {machine} on the local Forge at {forge}")]
    Connect {
        forge: std::net::SocketAddr,
        machine: String,
        #[source]
        source: Box<tungstenite::Error>,
    },
}

enum LocalRoute {
    Open(Box<RelaySocket>),
    OtherMachine,
    Unavailable(LocalError),
}

async fn open_local(preview: &Preview, account: &str, machine: &str) -> LocalRoute {
    let forge = preview.0.forge.address;
    let url = format!("wss://{forge}/v1/route/{account}/{machine}");
    let opened = tokio::time::timeout(
        LOCAL_OPEN_TIMEOUT,
        connect_async_tls_with_config(
            url,
            Some(socket_config()),
            false,
            Some(preview.0.forge_tls.clone()),
        ),
    )
    .await;
    match opened {
        Ok(Ok((socket, _))) => LocalRoute::Open(Box::new(socket)),
        Ok(Err(tungstenite::Error::Http(response)))
            if response.status() == StatusCode::NOT_FOUND =>
        {
            LocalRoute::OtherMachine
        }
        Ok(Err(source)) => LocalRoute::Unavailable(LocalError::Connect {
            forge,
            machine: machine.to_owned(),
            source: Box::new(source),
        }),
        Err(source) => LocalRoute::Unavailable(LocalError::Timeout { forge, source }),
    }
}

#[derive(Debug, thiserror::Error)]
enum ForwardError {
    #[error("read the Editor WebSocket")]
    ReadBrowser(#[source] axum::Error),
    #[error("write the Editor WebSocket")]
    WriteBrowser(#[source] axum::Error),
    #[error("read the Relay WebSocket")]
    ReadRelay(#[source] Box<tungstenite::Error>),
    #[error("write the Relay WebSocket")]
    WriteRelay(#[source] Box<tungstenite::Error>),
}

enum End {
    Disconnected,
    Browser(Option<CloseFrame>),
    Relay(Option<tungstenite::protocol::CloseFrame>),
}

async fn forward(browser: WebSocket, relay: RelaySocket) -> Result<(), ForwardError> {
    let (mut to_browser, mut from_browser) = browser.split();
    let (mut to_relay, mut from_relay) = relay.split();
    let uplink = async {
        while let Some(frame) = from_browser.next().await {
            let frame = match frame.map_err(ForwardError::ReadBrowser)? {
                BrowserFrame::Text(text) => RelayFrame::Text(text.as_str().into()),
                BrowserFrame::Binary(bytes) => RelayFrame::Binary(bytes),
                BrowserFrame::Ping(_) | BrowserFrame::Pong(_) => continue,
                BrowserFrame::Close(close) => return Ok(End::Browser(close)),
            };
            to_relay
                .send(frame)
                .await
                .map_err(|source| ForwardError::WriteRelay(Box::new(source)))?;
        }
        Ok(End::Disconnected)
    };
    let downlink = async {
        while let Some(frame) = from_relay.next().await {
            let frame = match frame.map_err(|source| ForwardError::ReadRelay(Box::new(source)))? {
                RelayFrame::Text(text) => BrowserFrame::Text(text.as_str().into()),
                RelayFrame::Binary(bytes) => BrowserFrame::Binary(bytes),
                RelayFrame::Ping(_) | RelayFrame::Pong(_) | RelayFrame::Frame(_) => continue,
                RelayFrame::Close(close) => return Ok(End::Relay(close)),
            };
            to_browser
                .send(frame)
                .await
                .map_err(ForwardError::WriteBrowser)?;
        }
        Ok(End::Disconnected)
    };
    let end: Result<End, ForwardError> = tokio::select! {
        outcome = uplink => outcome,
        outcome = downlink => outcome,
    };
    match end? {
        End::Disconnected => Ok(()),
        End::Browser(close) => {
            let frame = close.map(|close| tungstenite::protocol::CloseFrame {
                code: close.code.into(),
                reason: close.reason.as_str().into(),
            });
            to_browser
                .flush()
                .await
                .map_err(ForwardError::WriteBrowser)?;
            to_relay
                .send(RelayFrame::Close(frame))
                .await
                .map_err(|source| ForwardError::WriteRelay(Box::new(source)))
        }
        End::Relay(close) => {
            let frame = close.map(|close| CloseFrame {
                code: close.code.into(),
                reason: close.reason.as_str().into(),
            });
            to_browser
                .send(BrowserFrame::Close(frame))
                .await
                .map_err(ForwardError::WriteBrowser)?;
            to_relay
                .flush()
                .await
                .map_err(|source| ForwardError::WriteRelay(Box::new(source)))
        }
    }
}
