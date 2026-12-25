use super::notice::Notice;
use crate::shared::{
    ClipboardItem,
    platform::{
        Clipboard, Consent, Decision, HelperContext, Parts,
        linux::{
            compositor::{
                ipc::Ipc,
                layout::Layout,
                parts::{self, attach},
                wire::Engine,
            },
            x11::{self, X11},
        },
    },
};
use artisan_api::desktop::shared::{ClipboardFailure, EntryFailure};
use desktop_service::ipc::{ScreenSession, SessionScene};
use tokio::sync::watch;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Gnome,
    Kde,
    Wayland,
    X11,
    Text,
}

impl Kind {
    pub(super) fn of(variable: impl Fn(&str) -> Option<String>) -> Self {
        let named = |wanted: &str| {
            [
                "XDG_CURRENT_DESKTOP",
                "XDG_SESSION_DESKTOP",
                "DESKTOP_SESSION",
            ]
            .iter()
            .filter_map(|name| variable(name))
            .any(|names| {
                names
                    .split(':')
                    .any(|name| name.to_ascii_lowercase().starts_with(wanted))
            })
        };
        if variable("WAYLAND_DISPLAY").is_some() {
            if named("gnome") {
                Self::Gnome
            } else if named("kde") || named("plasma") {
                Self::Kde
            } else {
                Self::Wayland
            }
        } else if variable("DISPLAY").is_some() {
            Self::X11
        } else {
            Self::Text
        }
    }

    pub(super) const fn spans_touch(self) -> bool {
        match self {
            Self::X11 | Self::Text => true,
            Self::Gnome | Self::Kde | Self::Wayland => false,
        }
    }
}

#[derive(Debug)]
pub(super) struct Side {
    context: HelperContext,
    kind: Kind,
    engine: Option<Engine>,
}

async fn open_engine(kind: Kind) -> Option<Engine> {
    let opened: Result<Engine, Box<dyn std::error::Error + Send + Sync>> = match kind {
        Kind::Gnome | Kind::Kde | Kind::Wayland => Engine::open().await.map_err(Into::into),
        Kind::X11 => x11::open().await.map_err(Into::into),
        Kind::Text => return None,
    };
    match opened {
        Ok(engine) => Some(engine),
        Err(error) => {
            tracing::warn!(?kind, error = %diagnostics::chain(&*error), "share the screen without the help of its desktop");
            None
        }
    }
}

impl Side {
    pub(super) async fn open(context: &HelperContext) -> Self {
        let kind = Kind::of(|name| {
            std::env::var_os(name).map(|value| value.to_string_lossy().into_owned())
        });
        let engine = open_engine(kind).await;
        tracing::info!(
            ?kind,
            helped = engine.is_some(),
            "read the screen through the desktop service"
        );
        Self {
            context: context.clone(),
            kind,
            engine,
        }
    }

    pub(super) const fn kind(&self) -> Kind {
        self.kind
    }

    pub(super) fn layout(&self) -> watch::Receiver<Layout> {
        let (sender, receiver) = watch::channel(Layout::default());
        if let Some(engine) = &self.engine {
            let mut view = engine.view.clone();
            tokio::spawn(async move {
                loop {
                    let layout = view.borrow_and_update().layout.clone();
                    if let Some(layout) = layout {
                        sender.send_replace(layout);
                    }
                    if view.changed().await.is_err() || sender.is_closed() {
                        return;
                    }
                }
            });
        }
        receiver
    }

    fn parts(&self) -> Option<Parts<X11>> {
        self.engine
            .clone()
            .map(|engine| attach::<X11>(&self.context, engine, Ipc::Silent))
    }

    pub(super) fn board(&self) -> Board {
        Board {
            context: self.context.clone(),
            first: self.parts().map(|parts| parts.clipboard),
            bridge: Bridge::Closed,
        }
    }

    pub(super) fn doorkeeper(&self) -> Doorkeeper {
        let signed_in = !matches!(self.context.session.borrow().scene, SessionScene::SignIn);
        let sign = if !signed_in {
            Sign::Nowhere
        } else if self.kind == Kind::Gnome {
            Sign::Notice(Notice::new())
        } else {
            self.parts()
                .map_or(Sign::Nowhere, |parts| Sign::Window(parts.consent))
        };
        Doorkeeper {
            session: self.context.session.clone(),
            window: self.parts().map(|parts| parts.consent),
            sign,
        }
    }
}

#[derive(Debug)]
enum Bridge {
    Closed,
    Missing,
    Open(parts::Board),
}

#[derive(Debug)]
pub struct Board {
    context: HelperContext,
    first: Option<parts::Board>,
    bridge: Bridge,
}

impl Board {
    async fn bridge(&mut self) -> Option<&mut parts::Board> {
        if matches!(self.bridge, Bridge::Closed) {
            self.bridge = if std::env::var_os("DISPLAY").is_none() {
                Bridge::Missing
            } else {
                open_engine(Kind::X11)
                    .await
                    .map_or(Bridge::Missing, |engine| {
                        Bridge::Open(attach::<X11>(&self.context, engine, Ipc::Silent).clipboard)
                    })
            };
        }
        match &mut self.bridge {
            Bridge::Open(board) => Some(board),
            Bridge::Closed | Bridge::Missing => None,
        }
    }

    fn signed_in(&self) -> Result<(), ClipboardFailure> {
        match self.context.session.borrow().scene {
            SessionScene::Active { .. } => Ok(()),
            SessionScene::SignIn | SessionScene::Locked { .. } => {
                Err(ClipboardFailure::Unavailable)
            }
        }
    }
}

impl Clipboard for Board {
    async fn read(&mut self) -> Result<ClipboardItem, ClipboardFailure> {
        self.signed_in()?;
        if let Some(board) = &mut self.first {
            match board.read().await {
                Err(ClipboardFailure::Unavailable) => {}
                result => return result,
            }
        }
        match self.bridge().await {
            Some(board) => board.read().await,
            None => Err(ClipboardFailure::Unavailable),
        }
    }

    async fn write(&mut self, item: ClipboardItem) -> Result<(), ClipboardFailure> {
        self.signed_in()?;
        if let Some(board) = &mut self.first {
            match board.write(item.clone()).await {
                Err(ClipboardFailure::Unavailable) => {}
                result => return result,
            }
        }
        match self.bridge().await {
            Some(board) => board.write(item).await,
            None => Err(ClipboardFailure::Unavailable),
        }
    }
}

#[derive(Debug)]
enum Sign {
    Nowhere,
    Notice(Notice),
    Window(parts::Doorkeeper),
}

#[derive(Debug)]
pub struct Doorkeeper {
    session: watch::Receiver<ScreenSession>,
    window: Option<parts::Doorkeeper>,
    sign: Sign,
}

impl Consent for Doorkeeper {
    async fn ask(&mut self, name: &str) -> Result<Decision, EntryFailure> {
        let someone =
            |session: &ScreenSession| matches!(session.scene, SessionScene::Active { .. });
        if self.session.wait_for(someone).await.is_err() {
            return Err(EntryFailure::HelperFailed);
        }
        match &mut self.window {
            Some(window) => window.ask(name).await,
            None => std::future::pending().await,
        }
    }

    async fn show_sharing(&mut self, viewers: usize) {
        match &mut self.sign {
            Sign::Nowhere => {}
            Sign::Notice(notice) => notice.share(viewers),
            Sign::Window(window) => window.show_sharing(viewers).await,
        }
    }

    async fn stopped(&mut self) {
        match &mut self.sign {
            Sign::Nowhere => std::future::pending().await,
            Sign::Notice(notice) => notice.stopped().await,
            Sign::Window(window) => window.stopped().await,
        }
    }
}

#[cfg(test)]
#[path = "../../../../../tests/shared/platform/linux/drm/side.rs"]
mod tests;
