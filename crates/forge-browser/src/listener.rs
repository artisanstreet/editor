use crate::broker::{Admission, AdmitError, Admitted, Broker, Challenge, Issued};
use crate::keys::{OpenError, Session};
use crate::wire::{FrameError, FromBrowser, Introduction, ProveFrame, Refusal, ToBrowser};
use artisan_api::BrowserId;
use futures::{FutureExt as _, SinkExt as _, StreamExt as _, future::FusedFuture as _};
use std::time::Duration;
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::http::StatusCode;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::{Error as WsError, Message};
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

const INTRODUCE_WITHIN: Duration = Duration::from_secs(10);
const WRITE_WITHIN: Duration = Duration::from_secs(10);
const INTRODUCING_AT_ONCE: usize = 4;
const SILENT_AT_MOST: Duration = Duration::from_secs(60);
const BUSY_RETRY: Duration = Duration::from_secs(1);
const FAILED_RETRY: Duration = Duration::from_secs(10);
const RETRY_AT_MOST: Duration = Duration::from_secs(300);
const HANDOVER_WITHIN: Duration = Duration::from_secs(30);
const LARGEST_MESSAGE: usize = 64 << 20;
const EXTENSION_ORIGINS: [&str; 1] = ["chrome-extension://"];

#[derive(Clone, Debug)]
enum Party {
    Unadmitted(std::net::SocketAddr),
    Browser(BrowserId),
}

impl std::fmt::Display for Party {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unadmitted(peer) => write!(f, "unadmitted peer {peer}"),
            Self::Browser(browser) => write!(f, "browser {browser}"),
        }
    }
}

#[derive(Debug, thiserror::Error)]
enum ConnectionError {
    #[error("complete the WebSocket handshake with {peer}")]
    Handshake {
        peer: std::net::SocketAddr,
        #[source]
        source: WsError,
    },
    #[error("{peer} didn't finish the WebSocket handshake within {} s", INTRODUCE_WITHIN.as_secs())]
    SlowHandshake {
        peer: std::net::SocketAddr,
        #[source]
        source: tokio::time::error::Elapsed,
    },
    #[error("{party} didn't take a frame within {} s", WRITE_WITHIN.as_secs())]
    SlowWrite {
        party: Party,
        #[source]
        source: tokio::time::error::Elapsed,
    },
    #[error("read from {party}")]
    Read {
        party: Party,
        #[source]
        source: WsError,
    },
    #[error("write to {party}")]
    Write {
        party: Party,
        #[source]
        source: WsError,
    },
    #[error("admit the browser")]
    Admit(#[source] AdmitError),
    #[error("{party} sent a frame Forge couldn't open")]
    Open {
        party: Party,
        #[source]
        source: OpenError,
    },
    #[error("{party} sent an unsealed frame after the handshake")]
    Unsealed { party: Party },
}

pub async fn serve(broker: Broker, stop: CancellationToken, tasks: TaskTracker) {
    let open = stop.child_token();
    let _close_connections = open.clone().drop_guard();
    let _retire = Retire(broker.clone());
    let address = broker.address();
    let started = tokio::time::Instant::now();
    let mut backoff = FAILED_RETRY;
    let listener = loop {
        match TcpListener::bind(address).await {
            Ok(listener) => break listener,
            Err(error) => {
                let busy = error.kind() == std::io::ErrorKind::AddrInUse;
                tracing::warn!(%address, "listen for browsers: {error}");
                let handing_over = busy && started.elapsed() < HANDOVER_WITHIN;
                let pause = if handing_over {
                    BUSY_RETRY
                } else {
                    broker.unavailable(listen_problem(error.kind()));
                    let pause = backoff;
                    backoff = backoff.saturating_mul(2).min(RETRY_AT_MOST);
                    pause
                };
                tokio::select! {
                    () = tokio::time::sleep(pause) => {}
                    () = stop.cancelled() => return,
                }
            }
        }
    };
    let bound = listener
        .local_addr()
        .expect("invariant: a listener that just bound has a local address");
    tracing::info!(%bound, "listening for browsers");
    broker.listening(bound);
    let introducing = std::sync::Arc::new(tokio::sync::Semaphore::new(INTRODUCING_AT_ONCE));
    loop {
        tokio::select! {
            accepted = listener.accept() => match accepted {
                Ok((socket, peer)) => {
                    let Ok(introduction) = std::sync::Arc::clone(&introducing).try_acquire_owned() else {
                        tracing::info!(%peer, "turned a browser connection away: {INTRODUCING_AT_ONCE} are already introducing themselves");
                        drop(socket);
                        continue;
                    };
                    let broker = broker.clone();
                    let open = open.clone();
                    tasks.spawn(async move {
                        if let Err(error) = connection(&broker, socket, peer, introduction, &open).await {
                            tracing::info!(%peer, "browser connection ended: {}", diagnostics::chain(&error));
                        }
                    });
                }
                Err(error) => {
                    tracing::warn!(%address, "accept a browser connection: {error}");
                    tokio::time::sleep(BUSY_RETRY).await;
                }
            },
            () = stop.cancelled() => return,
        }
    }
}

#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "io::ErrorKind is non-exhaustive; every other kind is a failure the log explains"
)]
fn listen_problem(kind: std::io::ErrorKind) -> artisan_api::ListenProblem {
    match kind {
        std::io::ErrorKind::AddrInUse => artisan_api::ListenProblem::PortInUse,
        std::io::ErrorKind::PermissionDenied => artisan_api::ListenProblem::NotPermitted,
        std::io::ErrorKind::AddrNotAvailable => artisan_api::ListenProblem::AddressUnavailable,
        _ => artisan_api::ListenProblem::Failed,
    }
}

struct Retire(Broker);

impl Drop for Retire {
    fn drop(&mut self) {
        self.0.retired();
    }
}

#[expect(
    clippy::result_large_err,
    reason = "tungstenite's handshake callback returns its own response type"
)]
fn extension_only(request: &Request, response: Response) -> Result<Response, ErrorResponse> {
    let from_extension = request.headers().get("origin").is_some_and(|origin| {
        EXTENSION_ORIGINS
            .iter()
            .any(|prefix| origin.as_bytes().starts_with(prefix.as_bytes()))
    });
    if from_extension {
        Ok(response)
    } else {
        let mut refused = ErrorResponse::new(Some(
            "Only the Artisan browser extension connects here.".to_owned(),
        ));
        *refused.status_mut() = StatusCode::FORBIDDEN;
        Err(refused)
    }
}

async fn send(
    socket: &mut WebSocketStream<TcpStream>,
    party: &Party,
    message: Message,
) -> Result<(), ConnectionError> {
    tokio::time::timeout(WRITE_WITHIN, socket.send(message))
        .await
        .map_err(|source| ConnectionError::SlowWrite {
            party: party.clone(),
            source,
        })?
        .map_err(|source| ConnectionError::Write {
            party: party.clone(),
            source,
        })
}

async fn send_sealed(
    socket: &mut WebSocketStream<TcpStream>,
    party: &Party,
    keys: &mut Session,
    text: &str,
) -> Result<(), ConnectionError> {
    send(socket, party, Message::binary(keys.seal(text))).await
}

async fn close(
    socket: &mut WebSocketStream<TcpStream>,
    party: &Party,
) -> Result<(), ConnectionError> {
    socket
        .close(None)
        .await
        .map_err(|source| ConnectionError::Write {
            party: party.clone(),
            source,
        })
}

async fn refuse(
    socket: &mut WebSocketStream<TcpStream>,
    party: &Party,
    reason: Refusal,
    message: &str,
) -> Result<(), ConnectionError> {
    send(
        socket,
        party,
        Message::text(ToBrowser::Refused { reason, message }.encode()),
    )
    .await?;
    close(socket, party).await
}

const INTRODUCE_FIRST: &str = "Introduce the browser with pair or hello first.";
const ANSWER_WITH_PROVE: &str = "Answer the challenge with prove.";

async fn introduce(
    broker: &Broker,
    socket: &mut WebSocketStream<TcpStream>,
    peer: std::net::SocketAddr,
) -> Result<Option<Admitted>, ConnectionError> {
    let stranger = Party::Unadmitted(peer);
    let first = match tokio::time::timeout(INTRODUCE_WITHIN, socket.next()).await {
        Ok(Some(Ok(Message::Text(text)))) => Introduction::parse(&text),
        Ok(Some(Ok(_)) | None) | Err(_) => Introduction::Unreadable,
        Ok(Some(Err(source))) => {
            return Err(ConnectionError::Read {
                party: stranger,
                source,
            });
        }
    };
    let admission = match first {
        Introduction::OtherProtocol => Admission::Refused(
            Refusal::Outdated,
            "This extension speaks another protocol than this Forge. Update Artisan Editor for Browsers.",
        ),
        Introduction::Unreadable => Admission::Refused(Refusal::Malformed, INTRODUCE_FIRST),
        Introduction::Pair(request) => broker
            .admit_pair(request)
            .await
            .map_err(ConnectionError::Admit)?,
        Introduction::Hello(hello) => match broker
            .challenge(hello)
            .await
            .map_err(ConnectionError::Admit)?
        {
            Challenge::Refused(reason, message) => Admission::Refused(reason, message),
            Challenge::Issued(issued) => prove(broker, socket, &stranger, *issued).await?,
        },
    };
    match admission {
        Admission::Admitted(admitted) => Ok(Some(*admitted)),
        Admission::Refused(reason, message) => {
            refuse(socket, &stranger, reason, message).await?;
            Ok(None)
        }
    }
}

async fn prove(
    broker: &Broker,
    socket: &mut WebSocketStream<TcpStream>,
    stranger: &Party,
    issued: Issued,
) -> Result<Admission, ConnectionError> {
    send(socket, stranger, Message::text(issued.frame.clone())).await?;
    Ok(
        match tokio::time::timeout(INTRODUCE_WITHIN, socket.next()).await {
            Ok(Some(Ok(Message::Text(text)))) => match serde_json::from_str::<ProveFrame>(&text) {
                Ok(ProveFrame::Prove { signature }) => broker.admit_proven(issued, &signature),
                Err(error) => {
                    tracing::info!(
                        category = crate::wire::category(&error),
                        "unreadable answer to the challenge"
                    );
                    Admission::Refused(Refusal::Malformed, ANSWER_WITH_PROVE)
                }
            },
            Ok(Some(Err(source))) => {
                return Err(ConnectionError::Read {
                    party: stranger.clone(),
                    source,
                });
            }
            Ok(Some(Ok(_)) | None) | Err(_) => {
                Admission::Refused(Refusal::Malformed, ANSWER_WITH_PROVE)
            }
        },
    )
}

async fn identify(
    broker: &Broker,
    browser: &BrowserId,
    session: u64,
    peer: std::net::SocketAddr,
    local: std::io::Result<std::net::SocketAddr>,
) {
    match local {
        Ok(address) if peer.ip().is_loopback() && address.ip().is_loopback() => {
            let connection = crate::presentation::Connection {
                client: peer.port(),
                server: address.port(),
            };
            broker.identify(browser, session, connection).await;
        }
        Ok(_) => tracing::debug!(%browser, "browser connection is not loopback"),
        Err(error) => tracing::warn!(%browser, "read browser socket address: {error}"),
    }
}

async fn connection(
    broker: &Broker,
    stream: TcpStream,
    peer: std::net::SocketAddr,
    introduction: tokio::sync::OwnedSemaphorePermit,
    open: &CancellationToken,
) -> Result<(), ConnectionError> {
    let config = WebSocketConfig::default()
        .max_message_size(Some(LARGEST_MESSAGE))
        .max_frame_size(Some(LARGEST_MESSAGE));
    let upgraded = tokio::time::timeout(
        INTRODUCE_WITHIN,
        tokio_tungstenite::accept_hdr_async_with_config(stream, extension_only, Some(config)),
    )
    .await
    .map_err(|source| ConnectionError::SlowHandshake { peer, source })?;
    let mut socket = upgraded.map_err(|source| ConnectionError::Handshake { peer, source })?;
    let introduced = tokio::select! {
        introduced = introduce(broker, &mut socket, peer) => introduced,
        () = open.cancelled() => return close(&mut socket, &Party::Unadmitted(peer)).await,
    };
    drop(introduction);
    let Some(mut admitted) = introduced? else {
        return Ok(());
    };
    let browser = admitted.browser.clone();
    let party = Party::Browser(browser.clone());
    let session = admitted.session;
    let served = async {
        if let Some(text) = admitted.in_clear.take() {
            send(&mut socket, &party, Message::text(text)).await?;
        }
        let welcome = admitted.welcome.clone();
        send_sealed(&mut socket, &party, &mut admitted.keys, &welcome).await?;
        let identify = identify(broker, &browser, session, peer, socket.get_ref().local_addr()).fuse();
        tokio::pin!(identify);
        let silent_at = tokio::time::sleep(SILENT_AT_MOST);
        tokio::pin!(silent_at);
        loop {
            tokio::select! {
                biased;
                () = admitted.revoked.cancelled() => {
                    while let Ok(text) = admitted.outbox.try_recv() {
                        send_sealed(&mut socket, &party, &mut admitted.keys, &text).await?;
                    }
                    return close(&mut socket, &party).await;
                }
                () = &mut identify, if !identify.is_terminated() => {}
                incoming = socket.next() => match incoming {
                    Some(Ok(Message::Binary(sealed))) => {
                        silent_at.as_mut().reset(tokio::time::Instant::now() + SILENT_AT_MOST);
                        let text = match admitted.keys.open(sealed.to_vec()) {
                            Ok(text) => text,
                            Err(source) => {
                                close(&mut socket, &party).await?;
                                return Err(ConnectionError::Open { party: party.clone(), source });
                            }
                        };
                        match FromBrowser::parse(&text) {
                            Ok(FromBrowser::Ping) => {
                                let pong = ToBrowser::Pong.encode();
                                send_sealed(&mut socket, &party, &mut admitted.keys, &pong).await?;
                            }
                            Ok(FromBrowser::Answer { id, outcome }) => {
                                broker.answered(&browser, session, id, outcome);
                            }
                            Err(error) => {
                                tracing::warn!(%browser, call = ?error.call(), category = error.category(), "unreadable frame from the browser");
                                if let Some(id) = error.call() {
                                    broker.answered(&browser, session, id, FrameError::unreadable(id));
                                }
                            }
                        }
                    }
                    Some(Ok(Message::Text(_))) => {
                        close(&mut socket, &party).await?;
                        return Err(ConnectionError::Unsealed { party: party.clone() });
                    }
                    Some(Ok(Message::Close(_))) | None => return Ok(()),
                    Some(Ok(_)) => {}
                    Some(Err(source)) => {
                        return Err(ConnectionError::Read { party, source });
                    }
                },
                () = &mut silent_at => {
                    tracing::info!(%browser, "browser went silent for {} s", SILENT_AT_MOST.as_secs());
                    return Ok(());
                }
                outgoing = admitted.outbox.recv() => {
                    let Some(text) = outgoing else {
                        return close(&mut socket, &party).await;
                    };
                    send_sealed(&mut socket, &party, &mut admitted.keys, &text).await?;
                },
                () = open.cancelled() => return close(&mut socket, &party).await,
            }
        }
    }
    .await;
    broker.disconnected(&browser, session).await;
    served
}
