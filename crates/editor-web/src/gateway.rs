use crate::{Preview, editor_request, header_value, no_store};
use artisan_account::network::SessionToken;
use axum::{
    body::{Body, Bytes},
    extract::{OriginalUri, State},
    http::{HeaderMap, Method, StatusCode, header},
    response::{IntoResponse, Response},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Access {
    Public,
    Finalize,
    Session,
    EndSession,
}

fn access(method: &Method, path: &str) -> Option<Access> {
    match (method, path) {
        (&Method::GET, "/v1/me" | "/v1/account/profile" | "/v1/relay/quota")
        | (&Method::POST, "/v1/machines/enrollments/claim" | "/v1/relay/ticket") => {
            Some(Access::Session)
        }
        (&Method::POST, "/v1/sessions/current/revoke" | "/v1/sessions/revoke-all") => {
            Some(Access::EndSession)
        }
        (&Method::POST, "/v1/auth/magic/request" | "/v1/auth/magic/status") => Some(Access::Public),
        (&Method::POST, "/v1/auth/magic/finalize") => Some(Access::Finalize),
        (&Method::POST, path) => {
            let machine = path
                .strip_prefix("/v1/machines/")?
                .strip_suffix("/revoke")?;
            (!machine.is_empty()
                && machine
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_'))
            .then_some(Access::Session)
        }
        _ => None,
    }
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum GatewayError {
    #[error("send account requests from the Editor")]
    CrossOrigin,
    #[error("this account route is unavailable in the Editor")]
    Route,
    #[error("sign in to use this account route")]
    SignedOut,
    #[error("Core refused the account request connection")]
    Send(#[source] reqwest::Error),
    #[error("read Core's account response")]
    Read(#[source] reqwest::Error),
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
            Self::CrossOrigin => (StatusCode::FORBIDDEN, "forbidden"),
            Self::Route => (StatusCode::NOT_FOUND, "not_found"),
            Self::SignedOut => (StatusCode::UNAUTHORIZED, "unauthorized"),
            Self::Send(_) | Self::Read(_) | Self::NoSession | Self::Account(_) => {
                (StatusCode::BAD_GATEWAY, "unavailable")
            }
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

fn issued_session(response: &reqwest::Response) -> Option<SessionToken> {
    response
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|cookie| cookie.to_str().ok())
        .filter_map(|cookie| cookie.split(';').next())
        .find_map(|pair| pair.trim().strip_prefix("ast_session="))
        .filter(|token| !token.is_empty())
        .map(|token| SessionToken::new(token.to_owned()))
}

pub(crate) async fn send(
    State(preview): State<Preview>,
    OriginalUri(uri): OriginalUri,
    method: Method,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, GatewayError> {
    if !editor_request(&headers)
        || (method == Method::POST
            && header_value(&headers, header::ORIGIN) != Some(&preview.0.origin))
    {
        return Err(GatewayError::CrossOrigin);
    }
    let path = uri.path();
    let access = access(&method, path).ok_or(GatewayError::Route)?;
    let mut request = preview
        .0
        .http
        .request(method.clone(), format!("{}{path}", preview.0.core));
    if method == Method::POST {
        request = request
            .header(header::CONTENT_TYPE, "application/json")
            .body(body);
    }
    if matches!(access, Access::Session | Access::EndSession) {
        let token = preview
            .0
            .login
            .session(&headers)
            .map_err(GatewayError::Session)?
            .ok_or(GatewayError::SignedOut)?;
        request = request.bearer_auth(token.token.as_str());
    }
    let upstream = request.send().await.map_err(GatewayError::Send)?;
    let status = upstream.status();
    let opened = (access == Access::Finalize && status.is_success())
        .then(|| issued_session(&upstream).ok_or(GatewayError::NoSession))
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
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        header::HeaderValue::from_static("application/json"),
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
