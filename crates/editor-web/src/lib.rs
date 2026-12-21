mod auth;
mod gateway;
mod passkeys;
mod relay;
mod sessions;

pub use sessions::LoadSessionsError;

use axum::{
    Router,
    body::{Body, HttpBody as _},
    extract::{DefaultBodyLimit, OriginalUri, Request, State},
    http::{HeaderMap, StatusCode, Version, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
};
use std::{net::SocketAddr, path::PathBuf, sync::Arc, time::Duration};

#[derive(Clone)]
struct Preview(Arc<Configuration>);

#[derive(Debug)]
pub struct LocalForge {
    pub address: SocketAddr,
    pub enrollment: PathBuf,
}

struct Configuration {
    authority: String,
    origin: String,
    port: u16,
    core: String,
    auth: String,
    relay: String,
    forge: LocalForge,
    forge_tls: tokio_tungstenite::Connector,
    sockets: Arc<tokio::sync::Semaphore>,
    assets: PathBuf,
    http: reqwest::Client,
    login: auth::Logins,
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("use a preview port from 1024 through 65535")]
    Port,
    #[error("initialize the preview HTTP client")]
    Client(#[source] reqwest::Error),
    #[error("restore the browser sessions")]
    Sessions(#[source] LoadSessionsError),
    #[error("make the certificate the preview shows the local Forge")]
    ForgeIdentity(#[source] artisan_api::tls::GenerateIdentityError),
    #[error("configure TLS to the local Forge")]
    ForgeTls(#[source] artisan_api::tls::TlsConfigError),
}

pub fn router(
    port: u16,
    assets: PathBuf,
    core: String,
    auth: String,
    relay: String,
    forge: LocalForge,
    sessions: PathBuf,
) -> Result<Router, ConfigError> {
    if port < 1024 {
        return Err(ConfigError::Port);
    }
    let identity =
        artisan_api::tls::Identity::generate("editor-web").map_err(ConfigError::ForgeIdentity)?;
    let forge_tls =
        artisan_api::tls::relay_carrier_config(&identity).map_err(ConfigError::ForgeTls)?;
    let authority = format!("127.0.0.1:{port}");
    let origin = format!("http://{authority}");
    let preview = Preview(Arc::new(Configuration {
        authority,
        origin,
        port,
        core,
        auth,
        relay,
        forge,
        forge_tls: tokio_tungstenite::Connector::Rustls(Arc::new(forge_tls)),
        sockets: Arc::new(tokio::sync::Semaphore::new(64)),
        assets,
        http: reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(20))
            .build()
            .map_err(ConfigError::Client)?,
        login: auth::Logins::load(sessions).map_err(ConfigError::Sessions)?,
    }));
    Ok(Router::new()
        .route("/oauth/start/{provider}", get(auth::start))
        .route("/callback", get(auth::complete))
        .route("/passkey/return", get(passkeys::receive))
        .route("/passkey/return.ts", get(passkeys::relay))
        .route("/v1/route/{account}/{machine}", get(relay::route))
        .route("/v1/fleet/{account}", get(relay::fleet))
        .route("/v1/config/fleet", get(gateway::send).post(gateway::send))
        .route(
            "/v1/account/profile/avatar",
            axum::routing::post(gateway::send),
        )
        .route("/v1/{*path}", axum::routing::any(gateway::send))
        .route("/", get(asset))
        .route("/editor_aqua.js", get(asset))
        .route("/editor_aqua_bg.wasm", get(asset))
        .route("/spline-sans-400.ttf", get(startup_font))
        .route("/favicon.ico", get(favicon))
        .layer(DefaultBodyLimit::max(64 * 1024))
        .layer(middleware::from_fn_with_state(preview.clone(), local_host))
        .with_state(preview))
}

async fn local_host(State(preview): State<Preview>, request: Request, next: Next) -> Response {
    let version = request.version();
    let uploading = !request.body().is_end_stream();
    let mut response =
        if header_value(request.headers(), header::HOST) == Some(&preview.0.authority) {
            next.run(request).await
        } else {
            StatusCode::MISDIRECTED_REQUEST.into_response()
        };
    let status = response.status();
    if matches!(version, Version::HTTP_10 | Version::HTTP_11)
        && (status == StatusCode::PAYLOAD_TOO_LARGE || (uploading && status.is_client_error()))
    {
        response.headers_mut().insert(
            header::CONNECTION,
            header::HeaderValue::from_static("close"),
        );
    }
    response.headers_mut().insert(
        header::REFERRER_POLICY,
        header::HeaderValue::from_static("no-referrer"),
    );
    response
}

fn header_value(headers: &HeaderMap, name: header::HeaderName) -> Option<&str> {
    headers.get(name).and_then(|value| value.to_str().ok())
}

fn editor_request(headers: &HeaderMap) -> bool {
    header_value(headers, header::HeaderName::from_static("sec-fetch-site")) == Some("same-origin")
}

fn no_store(mut response: Response<Body>) -> Response<Body> {
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    response
}

async fn startup_font() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "font/ttf")],
        include_bytes!("../../editor-assets/fonts/spline-sans-400.ttf").as_slice(),
    )
}

async fn favicon() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "image/x-icon")],
        include_bytes!("../../editor-assets/app/artisan-editor.ico").as_slice(),
    )
}

#[derive(Debug, thiserror::Error)]
enum AssetError {
    #[error("open the Editor asset {file}")]
    Open {
        file: &'static str,
        #[source]
        source: std::io::Error,
    },
}

impl IntoResponse for AssetError {
    fn into_response(self) -> Response {
        let status = match &self {
            Self::Open { source, .. } if source.kind() == std::io::ErrorKind::NotFound => {
                StatusCode::NOT_FOUND
            }
            Self::Open { .. } => StatusCode::INTERNAL_SERVER_ERROR,
        };
        (status, self.to_string()).into_response()
    }
}

async fn asset(
    State(preview): State<Preview>,
    OriginalUri(uri): OriginalUri,
) -> Result<Response, AssetError> {
    let (file, kind) = match uri.path() {
        "/" => ("index.html", "text/html; charset=utf-8"),
        "/editor_aqua.js" => ("editor_aqua.js", "text/javascript; charset=utf-8"),
        "/editor_aqua_bg.wasm" => ("editor_aqua_bg.wasm", "application/wasm"),
        _ => unreachable!("invariant: assets are served through explicit routes"),
    };
    let read = tokio::fs::File::open(preview.0.assets.join(file))
        .await
        .map_err(|source| AssetError::Open { file, source })?;
    let stream = tokio_util::io::ReaderStream::new(read);
    let mut response = Response::new(Body::from_stream(stream));
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, header::HeaderValue::from_static(kind));
    Ok(no_store(response))
}
