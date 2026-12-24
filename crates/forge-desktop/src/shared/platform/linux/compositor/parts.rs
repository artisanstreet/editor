use super::{
    ipc::Ipc,
    wire::{Engine, Order, Picked, View, WireError},
};
use crate::shared::{
    Action, ClipboardItem,
    platform::{
        Capture, Clipboard, Consent, Decision, HelperContext, Image, Input, Observer, Parts, Sight,
        Source,
    },
};
use artisan_api::desktop::shared::{
    CaptureFailure, ClipboardFailure, Control, DisplayId, Displays, EntryFailure, InputFailure,
    KeyChange, Obstacle, Scene, Stage,
};
use desktop_service::ipc::{ScreenSession, SessionScene};
use std::time::Duration;
use tokio::{
    sync::{mpsc, oneshot, watch},
    time::Instant,
};

const GROUP_AGE: Duration = Duration::from_secs(1);
const LAYOUT_REST: Duration = Duration::from_millis(100);

#[derive(Debug)]
pub struct Watcher {
    session: watch::Receiver<ScreenSession>,
    view: watch::Receiver<View>,
    controls: bool,
    touches: u64,
    first: bool,
}

pub(crate) const fn scene(session: &SessionScene) -> Scene {
    match session {
        SessionScene::SignIn => Scene::SignIn,
        SessionScene::Active { .. } => Scene::Desktop,
        SessionScene::Locked { .. } => Scene::Locked,
    }
}

impl Watcher {
    fn sight(&mut self) -> Sight {
        let scene = scene(&self.session.borrow_and_update().scene);
        let view = self.view.borrow_and_update().clone();
        let touched = view.touches != self.touches;
        self.touches = view.touches;
        let stage = match (&view.layout, &view.displays) {
            (None, _) => Stage::Starting,
            (Some(_), None) => Stage::NoDisplay,
            (Some(_), Some(_)) => Stage::Showing {
                scene,
                control: if self.controls {
                    Control::Possible
                } else {
                    Control::Blocked(Obstacle::SystemForbids)
                },
            },
        };
        Sight {
            stage,
            displays: view.displays,
            pointer: view.pointer,
            touched,
        }
    }
}

impl Observer for Watcher {
    async fn next(&mut self) -> Result<Sight, CaptureFailure> {
        if std::mem::take(&mut self.first) {
            return Ok(self.sight());
        }
        let ended = |error: watch::error::RecvError| {
            tracing::warn!(%error, "the desktop is no longer watched");
            CaptureFailure::Failed
        };
        tokio::select! {
            changed = self.session.changed() => changed.map_err(ended)?,
            changed = self.view.changed() => changed.map_err(ended)?,
        }
        Ok(self.sight())
    }
}

#[derive(Debug)]
pub struct Hands {
    orders: mpsc::UnboundedSender<Order>,
}

pub(crate) fn unanswered(error: &oneshot::error::RecvError) {
    tracing::warn!(%error, "the compositor connection closed");
}

pub(crate) fn unsent(error: &mpsc::error::SendError<Order>) {
    tracing::warn!(%error, "the compositor connection is closed");
}

impl Capture for Hands {
    async fn grab(&mut self, display: DisplayId) -> Result<Image, CaptureFailure> {
        let (reply, answer) = oneshot::channel();
        self.orders
            .send(Order::Grab { display, reply })
            .map_err(|error| {
                unsent(&error);
                CaptureFailure::Failed
            })?;
        answer.await.map_err(|error| {
            unanswered(&error);
            CaptureFailure::Failed
        })?
    }
}

#[derive(Debug)]
pub struct Fingers {
    orders: mpsc::UnboundedSender<Order>,
    ipc: Ipc,
    group: Option<(Instant, u32)>,
}

impl Fingers {
    async fn pick_keyboard(
        &self,
        action: Action,
        group: Option<u32>,
    ) -> Result<Picked, InputFailure> {
        let (reply, answer) = oneshot::channel();
        self.orders
            .send(Order::PickKeyboard {
                action,
                group,
                reply,
            })
            .map_err(|error| {
                unsent(&error);
                InputFailure::Failed
            })?;
        answer.await.map_err(|error| {
            unanswered(&error);
            InputFailure::Failed
        })?
    }

    async fn group(&mut self) -> Option<u32> {
        if self
            .group
            .is_none_or(|(asked, _)| asked.elapsed() > GROUP_AGE)
        {
            match self.ipc.group().await {
                Ok(group) => self.group = group.map(|group| (Instant::now(), group)),
                Err(error) => {
                    tracing::warn!(error = %diagnostics::chain(&error), "ask for the keyboard layout");
                }
            }
        }
        self.group.map(|(_, group)| group)
    }
}

impl Input for Fingers {
    async fn apply(&mut self, action: Action, _displays: &Displays) -> Result<(), InputFailure> {
        let group = match &action {
            Action::Key {
                change: KeyChange::Down,
                ..
            }
            | Action::Text(_) => self.group().await,
            Action::Key { .. }
            | Action::Move { .. }
            | Action::MoveBy { .. }
            | Action::Button { .. }
            | Action::Wheel { .. }
            | Action::Touch { .. }
            | Action::Pen { .. } => None,
        };
        if matches!(
            action,
            Action::Text(_)
                | Action::Key {
                    change: KeyChange::Down,
                    ..
                }
        ) && self.pick_keyboard(action.clone(), group).await? == Picked::Another
        {
            tokio::time::sleep(LAYOUT_REST).await;
        }
        let (reply, answer) = oneshot::channel();
        self.orders
            .send(Order::Act {
                action,
                group,
                reply,
            })
            .map_err(|error| {
                unsent(&error);
                InputFailure::Failed
            })?;
        answer.await.map_err(|error| {
            unanswered(&error);
            InputFailure::Failed
        })?
    }
}

#[derive(Debug)]
pub struct Board {
    orders: mpsc::UnboundedSender<Order>,
}

impl Clipboard for Board {
    async fn read(&mut self) -> Result<ClipboardItem, ClipboardFailure> {
        let (reply, answer) = oneshot::channel();
        self.orders.send(Order::Read { reply }).map_err(|error| {
            unsent(&error);
            ClipboardFailure::Failed
        })?;
        answer.await.map_err(|error| {
            unanswered(&error);
            ClipboardFailure::Failed
        })?
    }

    async fn write(&mut self, item: ClipboardItem) -> Result<(), ClipboardFailure> {
        let (reply, answer) = oneshot::channel();
        self.orders
            .send(Order::Write { item, reply })
            .map_err(|error| {
                unsent(&error);
                ClipboardFailure::Failed
            })?;
        answer.await.map_err(|error| {
            unanswered(&error);
            ClipboardFailure::Failed
        })?
    }
}

#[derive(Debug)]
pub struct Doorkeeper {
    orders: mpsc::UnboundedSender<Order>,
    stops: watch::Receiver<u64>,
}

struct Question<'a>(&'a mpsc::UnboundedSender<Order>);

impl Drop for Question<'_> {
    fn drop(&mut self) {
        if let Err(error) = self.0.send(Order::Withdraw) {
            unsent(&error);
        }
    }
}

impl Board {
    pub(crate) fn new(engine: &Engine) -> Self {
        Self {
            orders: engine.orders.clone(),
        }
    }
}

impl Doorkeeper {
    pub fn new(engine: &Engine) -> Self {
        Self {
            orders: engine.orders.clone(),
            stops: engine.stops.clone(),
        }
    }
}

impl Consent for Doorkeeper {
    async fn ask(&mut self, name: &str) -> Result<Decision, EntryFailure> {
        let (reply, answer) = oneshot::channel();
        self.orders
            .send(Order::Ask {
                name: name.to_owned(),
                reply,
            })
            .map_err(|error| {
                unsent(&error);
                EntryFailure::HelperFailed
            })?;
        let question = Question(&self.orders);
        let decision = answer.await.map_err(|error| {
            unanswered(&error);
            EntryFailure::HelperFailed
        });
        drop(question);
        decision
    }

    fn show_sharing(&mut self, viewers: usize) -> impl Future<Output = ()> + Send {
        if let Err(error) = self.orders.send(Order::Share { viewers }) {
            unsent(&error);
        }
        std::future::ready(())
    }

    async fn stopped(&mut self) {
        if let Err(error) = self.stops.changed().await {
            tracing::debug!(%error, "nobody can stop sharing any more");
            std::future::pending::<()>().await;
        }
    }
}

pub(crate) fn entry(error: &WireError) -> EntryFailure {
    tracing::error!(error = %diagnostics::chain(error), "open the compositor");
    EntryFailure::HelperFailed
}

pub(crate) async fn open<S>(context: &HelperContext, ipc: Ipc) -> Result<Parts<S>, EntryFailure>
where
    S: Source<
            Observer = Watcher,
            Capture = Hands,
            Input = Fingers,
            Clipboard = Board,
            Consent = Doorkeeper,
        >,
{
    let engine = Engine::open().await.map_err(|error| entry(&error))?;
    Ok(attach(context, engine, ipc))
}

pub(crate) fn attach<S>(context: &HelperContext, engine: Engine, ipc: Ipc) -> Parts<S>
where
    S: Source<
            Observer = Watcher,
            Capture = Hands,
            Input = Fingers,
            Clipboard = Board,
            Consent = Doorkeeper,
        >,
{
    let consent = Doorkeeper::new(&engine);
    let Engine {
        orders,
        view,
        controls,
        ..
    } = engine;
    Parts {
        observer: Watcher {
            session: context.session.clone(),
            view,
            controls,
            touches: 0,
            first: true,
        },
        capture: Hands {
            orders: orders.clone(),
        },
        input: Fingers {
            orders: orders.clone(),
            ipc,
            group: None,
        },
        clipboard: Board { orders },
        consent,
    }
}
