use std::ffi::OsString;
use std::num::NonZeroUsize;

use crate::core::Screen;
use crate::shell::host::Shell;
use aqua::AppCtx;
use aqua::mailbox::{Mailbox, SendError};
#[cfg(target_os = "linux")]
use aqua::platform::instance;
use aqua::platform::{
    AppId,
    instance::{Claim, ClaimError, FirstInstance, LaunchHandler, SecondLaunch},
};
use aqua::prelude::AquaWindowId;

pub(super) enum Launch {
    Forwarded,
    Open(Option<Receiver>),
}

pub(crate) struct Receiver {
    _owner: FirstInstance,
    inbox: Mailbox<Link>,
}

struct Link {
    screen: Screen,
    #[cfg(target_os = "linux")]
    launch: SecondLaunch,
}

fn incoming(launch: SecondLaunch) -> Option<Link> {
    let (_, screen) = super::first_link(launch.arguments())?;
    Some(Link {
        screen,
        #[cfg(target_os = "linux")]
        launch,
    })
}

pub(super) fn claim(
    url: Option<OsString>,
    acquire: impl FnOnce(&AppId, Option<OsString>, LaunchHandler) -> Result<Claim, ClaimError>,
) -> Launch {
    let id = AppId::new(super::ID).expect("invariant: the Editor has a valid app id");
    let inbox =
        Mailbox::new(NonZeroUsize::new(32).expect("invariant: the link queue has capacity"));
    let sender = inbox.sender();
    let receive = Box::new(move |launch| {
        if let Some(link) = incoming(launch) {
            match sender.send(link) {
                Ok(()) => {}
                Err(SendError::Full(_)) => tracing::warn!("the Editor link queue is full"),
                Err(SendError::Closed(_)) => {
                    tracing::warn!("the Editor closed during link delivery");
                }
            }
        }
    });
    let forwarding = url.is_some();
    match acquire(&id, url, receive) {
        Ok(Claim::First(owner)) => Launch::Open(Some(Receiver {
            _owner: owner,
            inbox,
        })),
        Ok(Claim::Done) if forwarding => Launch::Forwarded,
        Ok(Claim::Done) => Launch::Open(None),
        Err(error) => {
            tracing::warn!(app = id.as_str(), error = %::diagnostics::chain(&error), "link forwarding unavailable, opening this Editor independently");
            Launch::Open(None)
        }
    }
}

impl Receiver {
    pub(crate) fn bind(&self, ctx: &AppCtx<'_>, id: AquaWindowId) {
        ctx.bind_mailbox(id, &self.inbox);
    }

    pub(crate) fn deliver(
        &mut self,
        _ctx: &mut AppCtx<'_>,
        id: AquaWindowId,
        shell: &mut Shell,
    ) -> bool {
        let pending = self.inbox.drain();
        let changed = !pending.is_empty();
        for link in pending {
            shell.navigate(link.screen);
            #[cfg(target_os = "linux")]
            let activation = instance::activate(id, &link.launch);
            #[cfg(windows)]
            let activation = _ctx.request_window(aqua_protocol::WindowRequest::Activate(id));
            if let Err(error) = activation {
                tracing::warn!(window = ?id, error = %::diagnostics::chain(&error), "opened the link but could not activate the window");
            }
        }
        changed
    }
}

#[cfg(test)]
#[path = "../../tests/launch/instance.rs"]
mod tests;
