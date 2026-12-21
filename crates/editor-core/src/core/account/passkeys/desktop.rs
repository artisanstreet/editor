use super::{
    Assertion, BoxFuture, CreationChallenge, PromptError, PromptPasskeys, Registration,
    SignInChallenge,
};
use aqua::prelude::{OpenError, OpenTarget};
use artisan_account::network::passkeys::{Bytes, PasskeyUser};
use axum::{
    Router,
    extract::Request as HttpRequest,
    extract::{DefaultBodyLimit, Path, State},
    http::{HeaderMap, StatusCode, header},
    middleware::{self, Next},
    response::Response,
    response::{Html, IntoResponse, Redirect},
    routing::{get, post},
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use std::sync::Mutex;
use std::{io, net::Ipv4Addr, sync::Arc, time::Duration};
use tokio::{net::TcpListener, sync::oneshot};

const LIMIT: Duration = Duration::from_secs(180);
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
enum DesktopError {
    #[error("could not bind a loopback port for the passkey request")]
    Listen(#[source] io::Error),
    #[error("could not read the passkey listener address")]
    Address(#[source] io::Error),
    #[error("could not generate the passkey request state")]
    Random(#[source] getrandom::Error),
    #[error("could not encode the passkey challenge on port {port}")]
    Encode {
        port: u16,
        #[source]
        source: serde_json::Error,
    },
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

#[derive(Serialize)]
#[serde(tag = "_tag")]
enum Request<'a> {
    Sign {
        challenge: &'a Bytes,
        rp_id: &'a str,
    },
    Create {
        challenge: &'a Bytes,
        rp_id: &'a str,
        user: &'a PasskeyUser,
        exclude: &'a [Bytes],
    },
}

#[derive(Serialize)]
struct Offer<'a> {
    state: &'a str,
    port: u16,
    #[serde(flatten)]
    request: Request<'a>,
}

#[derive(Deserialize)]
#[serde(tag = "_tag", deny_unknown_fields)]
enum Reply {
    Signed {
        state: String,
        credential: Assertion,
    },
    Created {
        state: String,
        credential: Registration,
    },
    Dismissed {
        state: String,
    },
}

#[derive(Clone, Copy)]
enum Ceremony {
    Sign,
    Create,
}

struct Exchange {
    authority: String,
    destination: String,
    token: String,
    ceremony: Ceremony,
    sender: Mutex<Option<oneshot::Sender<Reply>>>,
}

impl Exchange {
    fn local(&self, headers: &HeaderMap) -> bool {
        headers
            .get(header::HOST)
            .is_some_and(|host| host == self.authority.as_str())
    }

    fn accepts(&self, answer: &Reply) -> bool {
        match (self.ceremony, answer) {
            (_, Reply::Dismissed { state })
            | (Ceremony::Sign, Reply::Signed { state, .. })
            | (Ceremony::Create, Reply::Created { state, .. }) => *state == self.token,
            (Ceremony::Create, Reply::Signed { .. }) | (Ceremony::Sign, Reply::Created { .. }) => {
                false
            }
        }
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
    if token != exchange.token {
        return Err(StatusCode::NOT_FOUND);
    }
    Ok((SECURITY, Redirect::to(&exchange.destination)))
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
    let bytes = match URL_SAFE_NO_PAD.decode(body) {
        Ok(bytes) => bytes,
        Err(error) => {
            tracing::debug!(%error, "invalid passkey reply encoding");
            return StatusCode::BAD_REQUEST;
        }
    };
    let reply: Reply = match serde_json::from_slice(&bytes) {
        Ok(value) => value,
        Err(error) => {
            tracing::debug!(
                line = error.line(),
                column = error.column(),
                "invalid passkey reply structure"
            );
            return StatusCode::BAD_REQUEST;
        }
    };
    if !exchange.accepts(&reply) {
        return StatusCode::FORBIDDEN;
    }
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

    async fn prompt(self, request: Request<'_>) -> Result<Reply, DesktopError> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .map_err(DesktopError::Listen)?;
        let port = listener.local_addr().map_err(DesktopError::Address)?.port();
        let mut random = [0u8; 32];
        getrandom::fill(&mut random).map_err(DesktopError::Random)?;
        let token = URL_SAFE_NO_PAD.encode(random);
        let ceremony = match request {
            Request::Sign { .. } => Ceremony::Sign,
            Request::Create { .. } => Ceremony::Create,
        };
        let offer = Offer {
            state: &token,
            port,
            request,
        };
        let encoded = URL_SAFE_NO_PAD.encode(
            serde_json::to_vec(&offer).map_err(|source| DesktopError::Encode { port, source })?,
        );
        let authority = format!("127.0.0.1:{port}");
        let local = format!("http://{authority}/passkey/start/{token}");
        let destination = format!("{}/desktop/passkey#{encoded}", crate::core::AUTH_ORIGIN);
        let (sender, receiver) = oneshot::channel();
        let exchange = Arc::new(Exchange {
            authority,
            destination,
            token,
            ceremony,
            sender: Mutex::new(Some(sender)),
        });
        let app = Router::new()
            .route("/passkey/start/{state}", get(start))
            .route(
                "/passkey/return",
                get(async || (SECURITY, Html(include_str!("desktop/return.html")))),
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
            .layer(DefaultBodyLimit::max(128 * 1024))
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

impl PromptPasskeys for Desktop {
    fn create(
        &self,
        challenge: &CreationChallenge,
    ) -> BoxFuture<'static, Result<Registration, PromptError>> {
        let this = self.clone();
        let challenge = challenge.clone();
        Box::pin(async move {
            let request = Request::Create {
                challenge: &challenge.challenge,
                rp_id: &challenge.rp_id,
                user: &challenge.user,
                exclude: &challenge.exclude,
            };
            match this.prompt(request).await? {
                Reply::Created { credential, .. } => Ok(credential),
                Reply::Dismissed { .. } => Err(PromptError::Dismissed),
                Reply::Signed { .. } => {
                    unreachable!("invariant: enrollment only accepts a registration")
                }
            }
        })
    }

    fn sign(
        &self,
        challenge: &SignInChallenge,
    ) -> BoxFuture<'static, Result<Assertion, PromptError>> {
        let this = self.clone();
        let challenge = challenge.clone();
        Box::pin(async move {
            let request = Request::Sign {
                challenge: &challenge.challenge,
                rp_id: &challenge.rp_id,
            };
            match this.prompt(request).await? {
                Reply::Signed { credential, .. } => Ok(credential),
                Reply::Dismissed { .. } => Err(PromptError::Dismissed),
                Reply::Created { .. } => {
                    unreachable!("invariant: sign-in only accepts an assertion")
                }
            }
        })
    }
}
