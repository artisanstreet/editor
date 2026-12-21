use aqua::mailbox::{SendError, Sender};
use editor_core::store::Network;
use std::cell::Cell;
use std::rc::Rc;

#[cfg(target_os = "ios")]
#[expect(
    unsafe_code,
    reason = "Network.framework owns the path monitor and invokes its block on the main queue"
)]
mod ios;
#[cfg(target_arch = "wasm32")]
mod web;

#[cfg(target_os = "ios")]
use ios as platform;
#[cfg(target_arch = "wasm32")]
use web as platform;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Route {
    #[default]
    Initial,
    Offline(u64),
    Online(u64),
}

#[derive(Clone)]
struct Path {
    route: Rc<Cell<Route>>,
    wake: Sender<()>,
}

impl Path {
    fn update(&self, reachable: bool) {
        let current = self.route.get();
        let next = match (current, reachable) {
            (Route::Initial, true) => Route::Online(0),
            (Route::Online(revision) | Route::Offline(revision), true) => {
                Route::Online(revision + 1)
            }
            (Route::Initial, false) => Route::Offline(0),
            (Route::Online(revision), false) => Route::Offline(revision),
            (Route::Offline(_), false) => return,
        };
        self.route.set(next);
        match self.wake.send(()) {
            Ok(()) | Err(SendError::Full(())) => {}
            Err(SendError::Closed(())) => {
                tracing::debug!("Editor closed before the network changed");
            }
        }
    }
}

pub(super) struct Monitor {
    path: Path,
    hidden: bool,
    _listener: platform::Listener,
}

impl Monitor {
    pub(super) fn new(wake: Sender<()>) -> Self {
        let path = Path {
            route: Rc::default(),
            wake,
        };
        let listener = platform::Listener::new(path.clone());
        Self {
            path,
            hidden: platform::hidden(),
            _listener: listener,
        }
    }

    pub(super) fn cover(&mut self, hidden: bool) {
        self.hidden = hidden;
    }

    pub(super) fn network(&self) -> Network {
        if self.hidden {
            return Network::Background;
        }
        match self.path.route.get() {
            Route::Initial => Network::Online(0),
            Route::Offline(_) => Network::Offline,
            Route::Online(revision) => Network::Online(revision),
        }
    }
}
