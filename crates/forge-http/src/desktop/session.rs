use super::{Access, Entry, place::Desktop};
use crate::routes::{App, TunnelAuth};
use artisan_api::{
    DeviceId,
    desktop::shared::{EncodeError, EntryFailure, IMAGE_LIMIT, Refusal},
};
use axum::{
    Extension,
    body::Bytes,
    extract::State,
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use forge_desktop::shared::refuse;

pub(crate) const CONTENT_TYPE: &str = "application/vnd.artisan.desktop";
pub(crate) const BODY_LIMIT: usize = IMAGE_LIMIT + 4 * 1024 * 1024;

const _: () = assert!(
    BODY_LIMIT <= artisan_api::TUNNEL_BODY_MAX_BYTES,
    "a desktop request must fit through a tunnel"
);

pub(crate) async fn handle(
    State(app): State<App>,
    Extension(device): Extension<DeviceId>,
    tunnel: Option<Extension<TunnelAuth>>,
    grant: Option<Extension<Access>>,
    body: Bytes,
) -> Response {
    let answered = match (Access::entry(tunnel.as_ref(), grant), app.desktop.as_ref()) {
        (Entry::PlanRequired, _) => refuse(Refusal::Entry(EntryFailure::PlanRequired)),
        (Entry::Allowed, Desktop::InWsl(windows)) => {
            refuse(Refusal::Entry(windows.refusal().await))
        }
        (Entry::Allowed, Desktop::Here(here)) => here.serve(device, body.into()).await,
    };
    reply(answered)
}

fn reply(answered: Result<Vec<u8>, EncodeError>) -> Response {
    match answered {
        Ok(bytes) => (
            [
                (header::CONTENT_TYPE, CONTENT_TYPE),
                (header::CACHE_CONTROL, "no-store"),
            ],
            bytes,
        )
            .into_response(),
        Err(error) => {
            tracing::error!(error = %diagnostics::chain(&error), "answer a remote desktop request");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

#[cfg(test)]
#[path = "../../tests/desktop/session.rs"]
mod tests;
