use artisan_api::ThreadId;
use editor_core::{HostId, Screen};

const THREAD: &str = "thread";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Route {
    Workspace,
    Thread { host: HostId, thread: ThreadId },
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub(super) enum ParseRouteError {
    #[error("the address names thread {value:?}, which is not <host>/<thread>")]
    Shape { value: String },
    #[error("the address names thread {value:?} with characters ids never use")]
    Characters { value: String },
}

impl Route {
    pub(super) fn of(screen: &Screen) -> Self {
        match screen {
            Screen::Thread { host, thread } => Self::Thread {
                host: host.clone(),
                thread: thread.clone(),
            },
            Screen::Home
            | Screen::NewThread { .. }
            | Screen::Settings(_)
            | Screen::Marketplace
            | Screen::Computers
            | Screen::RemoteDesktop { .. }
            | Screen::Usage => Self::Workspace,
        }
    }

    pub(super) fn parse(search: &str) -> Result<Self, ParseRouteError> {
        parameters(search)
            .find_map(|parameter| parameter.strip_prefix("thread="))
            .map_or(Ok(Self::Workspace), Self::thread)
    }

    fn thread(value: &str) -> Result<Self, ParseRouteError> {
        let (host, thread) = value
            .split_once('/')
            .filter(|(host, thread)| !host.is_empty() && !thread.is_empty())
            .ok_or_else(|| ParseRouteError::Shape {
                value: value.to_owned(),
            })?;
        let id_bytes = |id: &str| {
            id.bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
        };
        if !id_bytes(host) || !id_bytes(thread) {
            return Err(ParseRouteError::Characters {
                value: value.to_owned(),
            });
        }
        Ok(Self::Thread {
            host: HostId(host.to_owned()),
            thread: ThreadId(thread.to_owned()),
        })
    }

    pub(super) fn opening(self) -> Option<Screen> {
        match self {
            Self::Workspace => None,
            Self::Thread { host, thread } => Some(Screen::Thread { host, thread }),
        }
    }

    pub(super) fn screen(self) -> Screen {
        match self {
            Self::Workspace => Screen::Home,
            Self::Thread { host, thread } => Screen::Thread { host, thread },
        }
    }

    pub(super) fn href(&self, path: &str, search: &str, hash: &str) -> String {
        let own = match self {
            Self::Workspace => None,
            Self::Thread { host, thread } => Some(format!("{THREAD}={host}/{thread}")),
        };
        let query: Vec<String> = parameters(search)
            .filter(|parameter| {
                parameter.split_once('=').map_or(*parameter, |(key, _)| key) != THREAD
            })
            .map(str::to_owned)
            .chain(own)
            .collect();
        if query.is_empty() {
            format!("{path}{hash}")
        } else {
            format!("{path}?{}{hash}", query.join("&"))
        }
    }
}

fn parameters(search: &str) -> impl Iterator<Item = &str> {
    search
        .trim_start_matches('?')
        .split('&')
        .filter(|parameter| !parameter.is_empty())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Address {
    Awaiting(Route),
    Showing(Route),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Write {
    Keep,
    Push(Route),
    Replace(Route),
}

impl Address {
    pub(super) fn observe(&self, current: Route, settled: bool) -> (Self, Write) {
        match self {
            Self::Showing(shown) if *shown == current => (Self::Showing(current), Write::Keep),
            Self::Showing(_) => (Self::Showing(current.clone()), Write::Push(current)),
            Self::Awaiting(wanted) if *wanted == current => (Self::Showing(current), Write::Keep),
            Self::Awaiting(wanted) if !settled => (Self::Awaiting(wanted.clone()), Write::Keep),
            Self::Awaiting(_) => (Self::Showing(current.clone()), Write::Replace(current)),
        }
    }
}

#[cfg(target_arch = "wasm32")]
pub(super) use browser::BrowserHistory;

#[cfg(target_arch = "wasm32")]
mod browser {
    use super::super::browser_input::Listener;
    use super::{Address, Route, Write};
    use aqua::mailbox::{Mailbox, SendError};
    use editor_core::{Core, EntryGate, Screen};
    use std::num::NonZeroUsize;
    use wasm_bindgen::{JsCast, JsValue, prelude::wasm_bindgen};
    use web_sys::js_sys;

    #[wasm_bindgen]
    extern "C" {
        #[wasm_bindgen(js_name = History)]
        type SessionHistory;

        #[wasm_bindgen(method, catch, js_name = pushState)]
        fn push_state(
            this: &SessionHistory,
            state: &JsValue,
            unused: &str,
            url: &str,
        ) -> Result<(), JsValue>;

        #[wasm_bindgen(method, catch, js_name = replaceState)]
        fn replace_state(
            this: &SessionHistory,
            state: &JsValue,
            unused: &str,
            url: &str,
        ) -> Result<(), JsValue>;
    }

    #[derive(Debug, thiserror::Error)]
    enum ReadError {
        #[error("read the page address: {0:?}")]
        Location(JsValue),
        #[error(transparent)]
        Route(#[from] super::ParseRouteError),
    }

    #[derive(Debug, thiserror::Error)]
    enum WriteError {
        #[error("read the page address: {0:?}")]
        Location(JsValue),
        #[error("reach the session history: {0:?}")]
        History(JsValue),
        #[error("record {href} in the session history: {cause:?}")]
        Record { href: String, cause: JsValue },
    }

    pub(crate) struct BrowserHistory {
        window: web_sys::Window,
        address: Address,
        popped: Mailbox<Route>,
        _listener: Listener,
    }

    impl BrowserHistory {
        pub(crate) fn install() -> Result<(Self, Option<Screen>), JsValue> {
            let window = web_sys::window()
                .ok_or_else(|| JsValue::from_str("the Editor page has no window"))?;
            let popped = Mailbox::new(
                NonZeroUsize::new(16).expect("invariant: popstate queue capacity is nonzero"),
            );
            let sender = popped.sender();
            let listener = Listener::install(window.unchecked_ref(), "popstate", {
                let window = window.clone();
                move |_| match sender.send(requested(&window)) {
                    Ok(()) | Err(SendError::Closed(_)) => {}
                    Err(SendError::Full(_)) => tracing::warn!("browser history queue is full"),
                }
            })?;
            let route = requested(&window);
            Ok((
                Self {
                    window,
                    address: Address::Awaiting(route.clone()),
                    popped,
                    _listener: listener,
                },
                route.opening(),
            ))
        }

        pub(crate) fn bind(&self, ctx: &aqua::AppCtx<'_>, id: aqua::prelude::AquaWindowId) {
            ctx.bind_mailbox(id, &self.popped);
        }

        pub(crate) fn popped(&mut self) -> Option<Screen> {
            self.popped.drain().pop().map(|route| {
                self.address = Address::Awaiting(route.clone());
                route.screen()
            })
        }

        pub(crate) fn sync(&mut self, core: &Core) {
            let current = Route::of(core.workspace_screen());
            let settled = matches!(core.entry_gate(), EntryGate::Ready { .. });
            let (address, write) = self.address.observe(current, settled);
            self.address = address;
            let written = match write {
                Write::Keep => Ok(()),
                Write::Push(route) => self.write(&route, SessionHistory::push_state),
                Write::Replace(route) => self.write(&route, SessionHistory::replace_state),
            };
            if let Err(error) = written {
                tracing::warn!(error = %diagnostics::chain(&error), "could not update the page address");
            }
        }

        fn write(
            &self,
            route: &Route,
            record: fn(&SessionHistory, &JsValue, &str, &str) -> Result<(), JsValue>,
        ) -> Result<(), WriteError> {
            let location = self.window.location();
            let href = route.href(
                &location.pathname().map_err(WriteError::Location)?,
                &location.search().map_err(WriteError::Location)?,
                &location.hash().map_err(WriteError::Location)?,
            );
            let history: SessionHistory =
                js_sys::Reflect::get(&self.window, &JsValue::from_str("history"))
                    .map_err(WriteError::History)?
                    .unchecked_into();
            record(&history, &JsValue::NULL, "", &href)
                .map_err(|cause| WriteError::Record { href, cause })
        }
    }

    fn requested(window: &web_sys::Window) -> Route {
        let read = window
            .location()
            .search()
            .map_err(ReadError::Location)
            .and_then(|search| Ok(Route::parse(&search)?));
        read.unwrap_or_else(|error| {
            tracing::warn!(error = %diagnostics::chain(&error), "ignored the thread in the page address");
            Route::Workspace
        })
    }
}
