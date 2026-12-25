use super::{
    PromptError,
    bridge::{Bridge, BuildError, DecodeError, LIMIT, MAX_REPLY, Reply, Request},
};
use aqua::prelude::{OpenError, OpenTarget};
use axum::{
    Router,
    extract::{DefaultBodyLimit, Path, Request as HttpRequest, State},
    http::{HeaderMap, StatusCode, header},
    middleware::{self, Next},
    response::{Html, IntoResponse, Redirect, Response},
    routing::{get, post},
};
use std::sync::Mutex;
use std::{io, net::Ipv4Addr, sync::Arc, time::Duration};
use tokio::{net::TcpListener, sync::oneshot};

const SECURITY: [(header::HeaderName, &str); 4] = [
    (header::CACHE_CONTROL, "no-store"),
    (header::REFERRER_POLICY, "no-referrer"),
    (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
    (
        header::CONTENT_SECURITY_POLICY,
        "default-src 'none'; base-uri 'none'; frame-ancestors 'none'; connect-src 'self'; script-src 'self'; form-action 'none'",
    ),
];

#[derive(Debug, thiserror::Error)]
pub(super) enum DesktopError {
    #[error("could not bind a loopback port for the passkey request")]
    Listen(#[source] io::Error),
    #[error("could not read the passkey listener address")]
    Address(#[source] io::Error),
    #[error("could not prepare the desktop passkey request")]
    Prepare(#[from] BuildError),
    #[error("could not open the passkey prompt on port {port}")]
    Open {
        port: u16,
        #[source]
        source: OpenError,
    },
    #[error("the browser launch task on port {port} stopped")]
    Launch {
        port: u16,
        #[source]
        source: tokio::task::JoinError,
    },
    #[error("the passkey callback on port {port} failed")]
    Serve {
        port: u16,
        #[source]
        source: io::Error,
    },
    #[error("no reply to the passkey prompt on port {port} within {limit:?}")]
    TimedOut { port: u16, limit: Duration },
}

impl From<DesktopError> for PromptError {
    fn from(error: DesktopError) -> Self {
        Self::System(Box::new(error))
    }
}

struct Exchange {
    authority: String,
    bridge: Bridge,
    sender: Mutex<Option<oneshot::Sender<Reply>>>,
}

impl Exchange {
    fn local(&self, headers: &HeaderMap) -> bool {
        headers
            .get(header::HOST)
            .is_some_and(|host| host == self.authority.as_str())
    }
}

async fn verify_host(
    State(exchange): State<Arc<Exchange>>,
    request: HttpRequest,
    next: Next,
) -> Response {
    if !exchange.local(request.headers()) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let mut response = next.run(request).await;
    response.headers_mut().insert(
        header::CONNECTION,
        header::HeaderValue::from_static("close"),
    );
    response
}

async fn start(
    State(exchange): State<Arc<Exchange>>,
    Path(token): Path<String>,
) -> Result<impl IntoResponse, StatusCode> {
    if token != exchange.bridge.token() {
        return Err(StatusCode::NOT_FOUND);
    }
    Ok((SECURITY, Redirect::to(exchange.bridge.destination())))
}

async fn finish(
    State(exchange): State<Arc<Exchange>>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> StatusCode {
    let origin = format!("http://{}", exchange.authority);
    if headers
        .get(header::ORIGIN)
        .is_none_or(|value| value != origin.as_str())
    {
        return StatusCode::FORBIDDEN;
    }
    let reply = match exchange.bridge.decode(&body) {
        Ok(reply) => reply,
        Err(DecodeError::Mismatched) => return StatusCode::FORBIDDEN,
        Err(DecodeError::TooLong) => return StatusCode::PAYLOAD_TOO_LARGE,
        Err(DecodeError::Encoding(_) | DecodeError::Json(_)) => return StatusCode::BAD_REQUEST,
    };
    let mut guard = exchange
        .sender
        .lock()
        .expect("invariant: consuming the passkey prompt cannot panic");
    match guard.take() {
        None => StatusCode::GONE,
        Some(sender) => match sender.send(reply) {
            Ok(()) => StatusCode::NO_CONTENT,
            Err(_closed) => StatusCode::GONE,
        },
    }
}

type Open = dyn Fn(&str) -> Result<(), OpenError> + Send + Sync;

#[derive(Clone)]
pub struct Desktop {
    open: Arc<Open>,
}

impl std::fmt::Debug for Desktop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Desktop").finish_non_exhaustive()
    }
}

impl Desktop {
    pub fn new(open: impl Fn(&str) -> Result<(), OpenError> + Send + Sync + 'static) -> Self {
        Self {
            open: Arc::new(open),
        }
    }

    pub(super) fn system() -> Self {
        Self::new(|url| OpenTarget::url(url)?.execute())
    }

    pub(super) async fn prompt(self, request: Request<'_>) -> Result<Reply, DesktopError> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .map_err(DesktopError::Listen)?;
        let port = listener.local_addr().map_err(DesktopError::Address)?.port();
        let bridge = Bridge::new(port, request)?;
        let authority = format!("127.0.0.1:{port}");
        let local = format!("http://{authority}/passkey/start/{}", bridge.token());
        let (sender, receiver) = oneshot::channel();
        let exchange = Arc::new(Exchange {
            authority,
            bridge,
            sender: Mutex::new(Some(sender)),
        });
        let app = Router::new()
            .route("/passkey/start/{state}", get(start))
            .route(
                "/passkey/return",
                get(async || (SECURITY, Html(artisan_account::browser::PASSKEY_RETURN))),
            )
            .route(
                "/passkey/return.ts",
                get(async || {
                    (
                        SECURITY,
                        [(header::CONTENT_TYPE, "text/javascript")],
                        include_str!("desktop/return.ts"),
                    )
                }),
            )
            .route("/passkey/finish", post(finish))
            .layer(DefaultBodyLimit::max(MAX_REPLY))
            .layer(middleware::from_fn_with_state(
                Arc::clone(&exchange),
                verify_host,
            ))
            .with_state(exchange);
        let receive = async {
            tokio::task::spawn_blocking(move || (self.open)(&local))
                .await
                .map_err(|source| DesktopError::Launch { port, source })?
                .map_err(|source| DesktopError::Open { port, source })?;
            Ok(receiver
                .await
                .expect("invariant: the running passkey server holds a sender"))
        };
        tokio::select! {
            result = receive => result,
            result = axum::serve(listener, app).into_future() => match result {
                Ok(()) => unreachable!("invariant: passkey server on port {port} ended without shutdown"),
                Err(source) => Err(DesktopError::Serve { port, source }),
            },
            () = tokio::time::sleep(LIMIT) => Err(DesktopError::TimedOut { port, limit: LIMIT }),
        }
    }
}
