use crate::sessions::{LoadSessionsError, OpenSessionError, SaveSessionsError, Sessions};
use crate::{Preview, editor_request, no_store};
use artisan_account::browser::{Arrival, Callback, Handoff, Provider, arrival};
use axum::{
    extract::{OriginalUri, Path, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Redirect, Response},
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::Mutex,
    time::{Duration, Instant},
};

pub(crate) use crate::sessions::Session;

const PENDING: &str = "artisan_editor_pending";
const SESSION: &str = "artisan_editor_session";
const CAPACITY: usize = 64;
const OAUTH_TTL: Duration = Duration::from_mins(10);
const SESSION_IDLE: Duration = Duration::from_hours(24 * 30);
const COOKIE_LIFETIME: Duration = Duration::from_hours(24 * 400);

type Entries<T> = Mutex<HashMap<String, (Instant, T)>>;

pub(crate) struct Logins {
    pending: Entries<Handoff>,
    sessions: Sessions,
}

fn insert<T>(entries: &Entries<T>, key: String, value: T, ttl: Duration) -> Result<(), AuthError> {
    let mut entries = entries
        .lock()
        .expect("invariant: login entries are never poisoned");
    let now = Instant::now();
    entries.retain(|_, (expires, _)| *expires > now);
    if entries.len() >= CAPACITY {
        return Err(AuthError::Capacity);
    }
    entries.insert(key, (now + ttl, value));
    Ok(())
}

fn cookie<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|header| header.to_str().ok())
        .flat_map(|cookies| cookies.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find_map(|(key, value)| (key == name).then_some(value))
}

fn set_cookie(response: &mut Response, name: &str, value: &str, ttl: Duration) {
    let cookie = format!(
        "{name}={value}; Path=/; HttpOnly; SameSite=Lax; Max-Age={}",
        ttl.as_secs()
    );
    response.headers_mut().append(
        header::SET_COOKIE,
        cookie
            .parse()
            .expect("invariant: preview cookies are URL-safe"),
    );
}

impl Logins {
    pub(crate) fn load(sessions: PathBuf) -> Result<Self, LoadSessionsError> {
        Ok(Self {
            pending: Entries::default(),
            sessions: Sessions::load(sessions, CAPACITY)?,
        })
    }

    pub(crate) fn session(&self, headers: &HeaderMap) -> Result<Option<Session>, AuthError> {
        let Some(key) = cookie(headers, SESSION) else {
            return Ok(None);
        };
        self.sessions
            .renew(key, SESSION_IDLE)
            .map_err(AuthError::Renew)
    }

    pub(crate) fn end(
        &self,
        headers: &HeaderMap,
        response: &mut Response,
    ) -> Result<(), AuthError> {
        if let Some(key) = cookie(headers, SESSION) {
            self.sessions.remove(key).map_err(AuthError::Forget)?;
        }
        set_cookie(response, SESSION, "", Duration::ZERO);
        Ok(())
    }

    pub(crate) fn open(
        &self,
        headers: &HeaderMap,
        response: &mut Response,
        session: Session,
    ) -> Result<(), AuthError> {
        let mut bytes = [0; 32];
        getrandom::fill(&mut bytes).map_err(AuthError::Random)?;
        let key = URL_SAFE_NO_PAD.encode(bytes);
        if cookie(headers, SESSION).is_some() {
            self.end(headers, response)?;
        }
        self.sessions
            .insert(key.clone(), session, SESSION_IDLE)
            .map_err(AuthError::Open)?;
        set_cookie(response, SESSION, &key, COOKIE_LIFETIME);
        Ok(())
    }
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum AuthError {
    #[error("start sign-in from the Editor")]
    CrossOrigin,
    #[error("select GitHub or Google")]
    Provider,
    #[error("start sign-in again")]
    Expired,
    #[error("create a sign-in secret")]
    Random(#[source] getrandom::Error),
    #[error("the Editor has reached its local sign-in limit")]
    Capacity,
    #[error("connect to the account service")]
    Client(#[source] artisan_account::network::NetworkError),
    #[error("open the browser session")]
    Open(#[source] OpenSessionError),
    #[error("forget the browser session")]
    Forget(#[source] SaveSessionsError),
    #[error("extend the browser session")]
    Renew(#[source] SaveSessionsError),
}

impl IntoResponse for AuthError {
    fn into_response(self) -> Response {
        let status = match self {
            Self::CrossOrigin => StatusCode::FORBIDDEN,
            Self::Provider | Self::Expired => StatusCode::BAD_REQUEST,
            Self::Random(_) | Self::Capacity | Self::Open(_) | Self::Forget(_) | Self::Renew(_) => {
                StatusCode::SERVICE_UNAVAILABLE
            }
            Self::Client(_) => StatusCode::BAD_GATEWAY,
        };
        no_store((status, self.to_string()).into_response())
    }
}

pub(crate) async fn start(
    State(preview): State<Preview>,
    Path(provider): Path<String>,
    headers: HeaderMap,
) -> Result<Response, AuthError> {
    if !editor_request(&headers) {
        return Err(AuthError::CrossOrigin);
    }
    let provider = match provider.as_str() {
        "google" => Provider::Google,
        "github" => Provider::GitHub,
        _ => return Err(AuthError::Provider),
    };
    let handoff = Handoff::generate().map_err(AuthError::Random)?;
    let url = handoff.start_url(&preview.0.auth, provider, preview.0.port);
    let state = handoff.state().to_owned();
    insert(&preview.0.login.pending, state.clone(), handoff, OAUTH_TTL)?;
    let mut response = Redirect::to(&url).into_response();
    set_cookie(&mut response, PENDING, &state, OAUTH_TTL);
    Ok(no_store(response))
}

#[expect(
    clippy::print_stderr,
    reason = "the standalone preview writes failed sign-ins to its service journal"
)]
pub(crate) async fn complete(
    State(preview): State<Preview>,
    OriginalUri(uri): OriginalUri,
    headers: HeaderMap,
) -> Result<Response, AuthError> {
    let state = cookie(&headers, PENDING).ok_or(AuthError::Expired)?;
    let target = uri.path_and_query().ok_or(AuthError::Expired)?.as_str();
    let Arrival::Callback(callback) = arrival(target, state) else {
        return Err(AuthError::Expired);
    };
    let (expires, handoff) = preview
        .0
        .login
        .pending
        .lock()
        .expect("invariant: pending logins are never poisoned")
        .remove(state)
        .ok_or(AuthError::Expired)?;
    if expires <= Instant::now() {
        return Err(AuthError::Expired);
    }

    let mut response = match callback {
        Callback::Problem(_) => Redirect::to("/?oauth=cancelled").into_response(),
        Callback::Code(code) => {
            let client = artisan_account::network::CoreSessionClient::new(&preview.0.core)
                .map_err(AuthError::Client)?;
            match client.desktop_redeem(&code, handoff.verifier()).await {
                Ok((finalized, token)) => {
                    let mut response = Redirect::to("/").into_response();
                    preview.0.login.open(
                        &headers,
                        &mut response,
                        Session {
                            account: finalized.account_id,
                            token,
                        },
                    )?;
                    response
                }
                Err(error) => {
                    eprintln!("redeem the browser sign-in: {}", diagnostics::chain(&error));
                    Redirect::to("/?oauth=failed").into_response()
                }
            }
        }
    };
    set_cookie(&mut response, PENDING, "", Duration::ZERO);
    Ok(no_store(response))
}
