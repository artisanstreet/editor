use crate::{Preview, editor_request, header_value, no_store};
use artisan_account::{MachineAccount, network::SessionToken};
use axum::{
    body::{Body, BodyDataStream, Bytes},
    extract::{OriginalUri, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    response::{IntoResponse, Response},
};
use futures::TryStreamExt as _;
use tokio::time::{Duration, Instant, timeout_at};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Access {
    Public,
    Finalize,
    Session,
    EndSession,
}

fn revocable(path: &str) -> bool {
    let Some(subject) = path.strip_suffix("/revoke") else {
        return false;
    };
    let Some(id) = [
        "/v1/machines/",
        "/v1/account/passkeys/pky_",
        "/v1/sessions/sess_",
    ]
    .iter()
    .find_map(|prefix| subject.strip_prefix(prefix)) else {
        return false;
    };
    !id.is_empty()
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

fn access(method: &Method, path: &str) -> Option<Access> {
    match (method, path) {
        (
            &Method::GET,
            "/v1/me"
            | "/v1/machines"
            | "/v1/account/profile"
            | "/v1/account/passkeys"
            | "/v1/account/sign-in-methods"
            | "/v1/config/fleet"
            | "/v1/account/deletion"
            | "/v1/sessions"
            | "/v1/relay/quota",
        )
        | (
            &Method::POST,
            "/v1/machines/enrollments/claim"
            | "/v1/account/profile/name"
            | "/v1/account/profile/username"
            | "/v1/account/profile/phone"
            | "/v1/account/profile/avatar"
            | "/v1/account/sign-in-methods/email"
            | "/v1/account/sign-in-methods/email/remove"
            | "/v1/account/sign-in-methods/google/remove"
            | "/v1/account/sign-in-methods/github/remove"
            | "/v1/account/deletion/request"
            | "/v1/account/deletion/cancel"
            | "/v1/auth/totp/enroll"
            | "/v1/auth/totp/verify"
            | "/v1/auth/totp/disable"
            | "/v1/relay/ticket"
            | "/v1/config/fleet"
            | "/v1/account/passkeys"
            | "/v1/account/passkeys/options",
        ) => Some(Access::Session),
        (
            &Method::POST,
            "/v1/sessions/current/revoke" | "/v1/sessions/revoke-all" | "/v1/account/disable",
        ) => Some(Access::EndSession),
        (
            &Method::POST,
            "/v1/auth/magic/request"
            | "/v1/auth/magic/status"
            | "/v1/auth/phone"
            | "/v1/auth/passkey/options",
        ) => Some(Access::Public),
        (&Method::POST, "/v1/auth/magic/finalize" | "/v1/auth/passkey/finish") => {
            Some(Access::Finalize)
        }
        (&Method::POST, path) if revocable(path) => Some(Access::Session),
        _ => None,
    }
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum Rejection {
    #[error("send account requests from the Editor")]
    CrossOrigin,
    #[error("this account route is unavailable in the Editor")]
    Route,
    #[error("the account request exceeds {limit} bytes")]
    TooLarge { limit: usize },
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum GatewayError {
    #[error(transparent)]
    Rejected(Rejection),
    #[error("{reason}")]
    DiscardTimeout {
        reason: Rejection,
        #[source]
        source: tokio::time::error::Elapsed,
    },
    #[error("{reason}")]
    DiscardRead {
        reason: Rejection,
        #[source]
        source: axum::Error,
    },
    #[error("sign in to use this account route")]
    SignedOut,
    #[error("read the Editor's account request")]
    Upload(#[source] axum::Error),
    #[error("Core refused the account request connection")]
    Send(#[source] reqwest::Error),
    #[error("read Core's account response")]
    Read(#[source] reqwest::Error),
    #[error("Core returned an invalid session cookie")]
    Cookie(#[source] header::ToStrError),
    #[error("Core did not open an account session")]
    NoSession,
    #[error("read the Core account identifier")]
    Account(#[source] serde_json::Error),
    #[error("open the Editor session")]
    Session(#[source] crate::auth::AuthError),
}

impl IntoResponse for GatewayError {
    fn into_response(self) -> Response {
        let (status, code) = match self {
            Self::Rejected(ref reason)
            | Self::DiscardRead { ref reason, .. }
            | Self::DiscardTimeout { ref reason, .. } => match reason {
                Rejection::CrossOrigin => (StatusCode::FORBIDDEN, "forbidden"),
                Rejection::Route => (StatusCode::NOT_FOUND, "not_found"),
                Rejection::TooLarge { .. } => (StatusCode::PAYLOAD_TOO_LARGE, "payload_too_large"),
            },
            Self::SignedOut => (StatusCode::UNAUTHORIZED, "unauthorized"),
            Self::Upload(_) => (StatusCode::BAD_REQUEST, "bad_request"),
            Self::Send(_)
            | Self::Read(_)
            | Self::Cookie(_)
            | Self::NoSession
            | Self::Account(_) => (StatusCode::BAD_GATEWAY, "unavailable"),
            Self::Session(_) => (StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
        };
        no_store(
            (
                status,
                axum::Json(serde_json::json!({"error": {
                    "code": code,
                    "message": self.to_string(),
                    "request_id": "editor-preview"
                }})),
            )
                .into_response(),
        )
    }
}

fn issued_session(response: &reqwest::Response) -> Result<SessionToken, GatewayError> {
    for value in response.headers().get_all(header::SET_COOKIE) {
        let cookie = value.to_str().map_err(GatewayError::Cookie)?;
        let pair = cookie.split_once(';').map_or(cookie, |(pair, _)| pair);
        if let Some(token) = pair
            .trim()
            .strip_prefix("ast_session=")
            .filter(|token| !token.is_empty())
        {
            return Ok(SessionToken::new(token.to_owned()));
        }
    }
    Err(GatewayError::NoSession)
}

async fn reject(reason: Rejection, mut stream: BodyDataStream) -> GatewayError {
    let deadline = Instant::now() + Duration::from_secs(1);
    let mut remaining = 1_usize << 20;
    while remaining > 0 {
        match timeout_at(deadline, stream.try_next()).await {
            Ok(Ok(Some(bytes))) => remaining = remaining.saturating_sub(bytes.len()),
            Ok(Ok(None)) => break,
            Ok(Err(source)) => return GatewayError::DiscardRead { reason, source },
            Err(source) => return GatewayError::DiscardTimeout { reason, source },
        }
    }
    GatewayError::Rejected(reason)
}

async fn upload(path: &str, body: Body) -> Result<Bytes, GatewayError> {
    let limit = match path {
        "/v1/config/fleet" => 1 << 20,
        "/v1/account/profile/avatar" => 384 * 1024,
        _ => 64 * 1024,
    };
    let mut stream = body.into_data_stream();
    let mut content = Vec::new();
    while let Some(bytes) = stream.try_next().await.map_err(GatewayError::Upload)? {
        if bytes.len() > limit - content.len() {
            return Err(reject(Rejection::TooLarge { limit }, stream).await);
        }
        content.extend_from_slice(&bytes);
    }
    Ok(Bytes::from(content))
}

#[derive(Debug, thiserror::Error)]
enum EnrollmentError {
    #[error("read the local Forge enrollment at {path}")]
    Read {
        path: std::path::PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("decode the local Forge enrollment at {path}")]
    Decode {
        path: std::path::PathBuf,
        #[source]
        source: artisan_account::MachineFileError,
    },
    #[error("encode the local Forge identifier from {path}")]
    Identifier {
        path: std::path::PathBuf,
        #[source]
        source: header::InvalidHeaderValue,
    },
}

async fn local_forge(
    path: &std::path::Path,
    account: &str,
) -> Result<Option<HeaderValue>, EnrollmentError> {
    let bytes = match tokio::fs::read(path).await {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(source) => {
            return Err(EnrollmentError::Read {
                path: path.to_owned(),
                source,
            });
        }
    };
    let enrollment = MachineAccount::decode(&bytes).map_err(|source| EnrollmentError::Decode {
        path: path.to_owned(),
        source,
    })?;
    match enrollment {
        MachineAccount::Enrolled {
            account_id,
            machine_id,
            ..
        } if account_id == account => {
            HeaderValue::from_str(&machine_id)
                .map(Some)
                .map_err(|source| EnrollmentError::Identifier {
                    path: path.to_owned(),
                    source,
                })
        }
        MachineAccount::Enrolled { .. }
        | MachineAccount::Unkeyed
        | MachineAccount::Keyed { .. }
        | MachineAccount::Pending { .. } => Ok(None),
    }
}

#[expect(
    clippy::print_stderr,
    reason = "the preview reports local Forge discovery failures to its service journal"
)]
async fn advertise_bridge(preview: &Preview, account: &str, headers: &mut HeaderMap) {
    headers.insert("x-artisan-fleet", HeaderValue::from_static("1"));
    match local_forge(&preview.0.forge.enrollment, account).await {
        Ok(Some(id)) => {
            headers.insert("x-artisan-local-machine", id);
        }
        Ok(None) => {}
        Err(error) => eprintln!("{}", diagnostics::chain(&error)),
    }
}

pub(crate) async fn send(
    State(preview): State<Preview>,
    OriginalUri(uri): OriginalUri,
    method: Method,
    headers: HeaderMap,
    body: Body,
) -> Result<Response, GatewayError> {
    if !editor_request(&headers)
        || (method == Method::POST
            && header_value(&headers, header::ORIGIN) != Some(&preview.0.origin))
    {
        return Err(reject(Rejection::CrossOrigin, body.into_data_stream()).await);
    }
    let path = uri.path();
    let Some(access) = access(&method, path) else {
        return Err(reject(Rejection::Route, body.into_data_stream()).await);
    };
    let body = upload(path, body).await?;
    let mut request = preview
        .0
        .http
        .request(method.clone(), format!("{}{path}", preview.0.core));
    if method == Method::POST {
        request = request
            .header(header::CONTENT_TYPE, "application/json")
            .body(body);
    }
    let account = if matches!(access, Access::Session | Access::EndSession) {
        let token = preview
            .0
            .login
            .session(&headers)
            .map_err(GatewayError::Session)?
            .ok_or(GatewayError::SignedOut)?;
        request = request.bearer_auth(token.token.as_str());
        Some(token.account)
    } else {
        None
    };
    let upstream = request.send().await.map_err(GatewayError::Send)?;
    let status = upstream.status();
    let opened = (access == Access::Finalize && status.is_success())
        .then(|| issued_session(&upstream))
        .transpose()?;
    let bytes = upstream.bytes().await.map_err(GatewayError::Read)?;
    let opened = opened
        .map(|token| {
            #[derive(serde::Deserialize)]
            struct OpenedAccount {
                account_id: String,
            }
            serde_json::from_slice::<OpenedAccount>(&bytes)
                .map(|account| crate::auth::Session {
                    account: account.account_id,
                    token,
                })
                .map_err(GatewayError::Account)
        })
        .transpose()?;
    let mut response = Response::new(Body::from(bytes));
    *response.status_mut() = status;
    if status.is_success()
        && path == "/v1/me"
        && let Some(account) = account
    {
        advertise_bridge(&preview, &account, response.headers_mut()).await;
    }
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    if let Some(session) = opened {
        preview
            .0
            .login
            .open(&headers, &mut response, session)
            .map_err(GatewayError::Session)?;
    }
    if access == Access::EndSession && status.is_success() {
        preview
            .0
            .login
            .end(&headers, &mut response)
            .map_err(GatewayError::Session)?;
    }
    Ok(no_store(response))
}
