use axum::{
    http::header,
    response::{Html, IntoResponse},
};

const HEADERS: [(header::HeaderName, &str); 3] = [
    (header::CACHE_CONTROL, "no-store"),
    (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
    (
        header::CONTENT_SECURITY_POLICY,
        "default-src 'none'; base-uri 'none'; frame-ancestors 'none'; script-src 'self'; form-action 'none'",
    ),
];

pub(super) async fn receive() -> impl IntoResponse {
    (HEADERS, Html(artisan_account::browser::PASSKEY_RETURN))
}

pub(super) async fn relay() -> impl IntoResponse {
    (
        HEADERS,
        [(header::CONTENT_TYPE, "text/javascript")],
        include_str!("passkeys/return.ts"),
    )
}
