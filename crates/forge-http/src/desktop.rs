pub(crate) mod computer;
pub(crate) mod place;
pub(crate) mod session;

use crate::core::RemoteDesktop;
use crate::routes::{App, TunnelAuth};
use artisan_api::desktop::{Failure, Reply, Request};
use axum::{Extension, Json, extract::State};
use place::Desktop;

#[derive(Clone, Copy)]
pub(crate) enum Access {
    Direct,
    Subscriber,
    Restricted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Entry {
    Allowed,
    PlanRequired,
}

impl Access {
    pub(crate) fn for_tunnel(hosted: bool, remote_desktop: RemoteDesktop) -> Self {
        match (hosted, remote_desktop) {
            (false, _) => Self::Direct,
            (true, RemoteDesktop::Included) => Self::Subscriber,
            (true, RemoteDesktop::Excluded) => Self::Restricted,
        }
    }

    const fn entry(
        tunnel: Option<&Extension<TunnelAuth>>,
        grant: Option<Extension<Self>>,
    ) -> Entry {
        match (tunnel, grant) {
            (None, _) | (Some(_), Some(Extension(Self::Direct | Self::Subscriber))) => {
                Entry::Allowed
            }
            (Some(_), None | Some(Extension(Self::Restricted))) => Entry::PlanRequired,
        }
    }
}

pub(crate) async fn handle(
    State(app): State<App>,
    Extension(device): Extension<artisan_api::DeviceId>,
    tunnel: Option<Extension<TunnelAuth>>,
    grant: Option<Extension<Access>>,
    Json(request): Json<Request>,
) -> Json<Reply> {
    Json(match Access::entry(tunnel.as_ref(), grant) {
        Entry::PlanRequired => Reply::Failed(Failure::PlusRequired),
        Entry::Allowed => match app.desktop.as_ref() {
            Desktop::Here(here) => here.serve_older(&device, request).await,
            Desktop::InWsl(_) => Reply::Failed(Failure::Unsupported),
        },
    })
}

#[cfg(test)]
#[path = "../tests/desktop.rs"]
mod tests;
