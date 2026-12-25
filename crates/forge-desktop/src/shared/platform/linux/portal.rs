mod board;
mod course;
mod desk;
mod grant;
mod hands;
mod idle;
mod name;
mod notify;
#[expect(
    unsafe_code,
    reason = "screens arrive through a small C bridge that loads PipeWire at runtime"
)]
mod screen;
mod store;

use super::compositor::{
    layout::{Layout, Output, Spot},
    parts::{self, Doorkeeper, entry, scene},
    wire::{Engine, Order, View},
};
use crate::shared::{
    Action, ClipboardItem,
    platform::{
        Capture, Clipboard, Consent, Decision, HelperContext, Image, Input, Observer, Parts,
        Pointer, Sight, Source,
    },
};
use artisan_api::desktop::shared::{
    At, CaptureFailure, ClipboardFailure, Control, DisplayId, Displays, EntryFailure, InputFailure,
    Obstacle, Permission, Scene, Stage,
};
use course::Phase;
use desk::{Answer, Desk, Front, Live, Need};
use desktop_service::ipc::ScreenSession;
use screen::Seen;
use std::sync::Arc;
use store::Store;
use tokio::sync::{mpsc, oneshot, watch};

const UNSHARED: Obstacle = Obstacle::Permission(Permission::DesktopPortal);

#[derive(Debug)]
pub struct Portal;

type Needs = mpsc::UnboundedSender<Need>;

async fn live(needs: &Needs) -> Option<Arc<Live>> {
    let (reply, answer) = oneshot::channel();
    if needs.send(Need::Use(reply)).is_err() {
        return None;
    }
    match answer.await {
        Ok(live) => live,
        Err(error) => {
            tracing::debug!(%error, "the desk closed");
            None
        }
    }
}

#[derive(Debug)]
pub struct Watcher {
    session: watch::Receiver<ScreenSession>,
    view: watch::Receiver<View>,
    front: watch::Receiver<Front>,
    pointer: watch::Receiver<Seen>,
    orders: mpsc::UnboundedSender<Order>,
    touches: u64,
    pointed: Option<Spot>,
    served: bool,
    first: bool,
}

fn stage(scene: Scene, view: &View, front: &Front) -> Stage {
    let Some(layout) = &view.layout else {
        return Stage::Starting;
    };
    if layout.outputs().is_empty() {
        return Stage::NoDisplay;
    }
    match (&front.live, front.phase) {
        (Some(live), _) => Stage::Showing {
            scene,
            control: if live.controls() {
                Control::Possible
            } else {
                Control::Blocked(UNSHARED)
            },
        },
        (None, Phase::Idle) => Stage::Showing {
            scene,
            control: Control::Possible,
        },
        (None, Phase::Asking) if front.remembered => Stage::Starting,
        (None, Phase::Lost { .. } | Phase::Live) => Stage::Starting,
        (None, Phase::Asking | Phase::Refused { .. }) => Stage::Hidden {
            scene,
            obstacle: UNSHARED,
        },
        (None, Phase::Shut) => Stage::Hidden {
            scene,
            obstacle: Obstacle::SystemForbids,
        },
    }
}

fn shared(view: &View, front: &Front) -> Option<Displays> {
    let displays = view.displays.clone()?;
    let Some(live) = &front.live else {
        return Some(displays);
    };
    let shown: Vec<_> = displays
        .all()
        .iter()
        .filter(|display| live.shows(display.id))
        .cloned()
        .collect();
    let primary = if live.shows(displays.primary().id) {
        displays.primary().id
    } else {
        shown.first()?.id
    };
    Some(
        Displays::new(primary, shown)
            .expect("invariant: the shared displays are some of the known displays"),
    )
}

impl Watcher {
    fn point(&mut self, layout: &Layout, live: &Live) -> Pointer {
        let seen = self.pointer.borrow().clone();
        let Some(((x, y), shape)) = seen.place.zip(seen.shape.as_ref()) else {
            return Pointer::Hidden;
        };
        let Some(output) = live.display_of(seen.node).and_then(|id| layout.find(id)) else {
            return Pointer::Hidden;
        };
        let pixels = output.pixels();
        let (Ok(x), Ok(y)) = (u32::try_from(x), u32::try_from(y)) else {
            return Pointer::Hidden;
        };
        if x >= pixels.width || y >= pixels.height {
            return Pointer::Hidden;
        }
        let spot = output.spot(x, y);
        if self.pointed.replace(spot) != Some(spot)
            && self.orders.send(Order::Pointed { spot }).is_err()
        {
            tracing::debug!("the compositor connection is closed");
        }
        Pointer::Shown {
            at: At {
                display: output.id(),
                x,
                y,
            },
            shape: Arc::clone(shape),
        }
    }

    fn sight(&mut self) -> Result<Sight, CaptureFailure> {
        let scene = scene(&self.session.borrow_and_update().scene);
        let view = self.view.borrow_and_update().clone();
        let front = self.front.borrow_and_update().clone();
        self.pointer.mark_unchanged();
        let shut = front.phase == Phase::Shut;
        if shut && self.served {
            tracing::info!("the desktop stopped sharing because it is locked");
            return Err(CaptureFailure::Blocked(Obstacle::SystemForbids));
        }
        self.served |= front.live.is_some();
        let touched = view.touches != self.touches;
        self.touches = view.touches;
        let pointer = match (&view.layout, &front.live) {
            (Some(layout), Some(live)) => self.point(layout, live),
            (Some(_) | None, None) | (None, Some(_)) => Pointer::Hidden,
        };
        Ok(Sight {
            stage: stage(scene, &view, &front),
            displays: shared(&view, &front),
            pointer,
            touched,
        })
    }
}

impl Observer for Watcher {
    async fn next(&mut self) -> Result<Sight, CaptureFailure> {
        if std::mem::take(&mut self.first) {
            return self.sight();
        }
        let ended = |error: watch::error::RecvError| {
            tracing::warn!(%error, "the desktop is no longer watched");
            CaptureFailure::Failed
        };
        tokio::select! {
            changed = self.session.changed() => changed.map_err(ended)?,
            changed = self.view.changed() => changed.map_err(ended)?,
            changed = self.front.changed() => changed.map_err(ended)?,
            changed = self.pointer.changed() => changed.map_err(ended)?,
        }
        self.sight()
    }
}

#[derive(Debug)]
pub struct Eyes {
    needs: Needs,
}

impl Capture for Eyes {
    async fn grab(&mut self, display: DisplayId) -> Result<Image, CaptureFailure> {
        let live = live(&self.needs)
            .await
            .ok_or(CaptureFailure::Blocked(UNSHARED))?;
        live.screen(display)
            .ok_or(CaptureFailure::DisplayGone { display })?
            .grab()
            .await
    }
}

#[derive(Debug)]
pub struct Fingers {
    needs: Needs,
    orders: mpsc::UnboundedSender<Order>,
    view: watch::Receiver<View>,
}

const fn target(action: &Action) -> Option<At> {
    match action {
        Action::Move { at }
        | Action::Button { at, .. }
        | Action::Wheel { at, .. }
        | Action::Touch { at, .. }
        | Action::Pen { at, .. } => Some(*at),
        Action::Key { .. } | Action::Text(_) | Action::MoveBy { .. } => None,
    }
}

impl Input for Fingers {
    async fn apply(&mut self, action: Action, _displays: &Displays) -> Result<(), InputFailure> {
        let live = live(&self.needs)
            .await
            .ok_or(InputFailure::Blocked(UNSHARED))?;
        let layout = self.view.borrow().layout.clone();
        let aimed: Option<(Spot, &Output)> = target(&action).and_then(|at| {
            let output = layout.as_ref()?.find(at.display)?;
            Some((output.spot(at.x, at.y), output))
        });
        let order = Order::Injected {
            aimed: aimed.map(|(spot, _)| spot),
        };
        if self.orders.send(order).is_err() {
            tracing::debug!("the compositor connection is closed");
        }
        live.act(action, aimed).await
    }
}

#[derive(Debug)]
pub enum Board {
    Compositor(parts::Board),
    Portal(Needs),
}

impl Clipboard for Board {
    async fn read(&mut self) -> Result<ClipboardItem, ClipboardFailure> {
        match self {
            Self::Compositor(board) => board.read().await,
            Self::Portal(needs) => {
                let live = live(needs).await.ok_or(ClipboardFailure::Unavailable)?;
                let board = live.board.as_ref().ok_or(ClipboardFailure::Denied)?;
                board.read().await
            }
        }
    }

    async fn write(&mut self, item: ClipboardItem) -> Result<(), ClipboardFailure> {
        match self {
            Self::Compositor(board) => board.write(item).await,
            Self::Portal(needs) => {
                let live = live(needs).await.ok_or(ClipboardFailure::Unavailable)?;
                let board = live.board.as_ref().ok_or(ClipboardFailure::Denied)?;
                board.write(item).await
            }
        }
    }
}

#[derive(Debug)]
pub struct Porter {
    own: Doorkeeper,
    needs: Needs,
    front: watch::Receiver<Front>,
    stops: watch::Receiver<u64>,
}

impl Consent for Porter {
    async fn ask(&mut self, name: &str) -> Result<Decision, EntryFailure> {
        if self.front.borrow().remembered {
            return self.own.ask(name).await;
        }
        let (reply, answer) = oneshot::channel();
        if self.needs.send(Need::Approve(reply)).is_err() {
            return Err(EntryFailure::HelperFailed);
        }
        match answer.await {
            Ok(Answer::Allowed) => Ok(Decision::Allow),
            Ok(Answer::Declined) => Ok(Decision::Decline),
            Ok(Answer::Failed) => Err(EntryFailure::HelperFailed),
            Err(error) => {
                tracing::debug!(%error, "the desk closed");
                Err(EntryFailure::HelperFailed)
            }
        }
    }

    async fn show_sharing(&mut self, viewers: usize) {
        self.own.show_sharing(viewers).await;
        if self.needs.send(Need::Viewers(viewers)).is_err() {
            tracing::debug!("the desk is closed");
        }
    }

    async fn stopped(&mut self) {
        tokio::select! {
            () = self.own.stopped() => {
                if self.needs.send(Need::Stop).is_err() {
                    tracing::debug!("the desk is closed");
                }
            }
            changed = self.stops.changed() => {
                if let Err(error) = changed {
                    tracing::debug!(%error, "the desk closed");
                    std::future::pending::<()>().await;
                }
                self.own.show_sharing(0).await;
            }
        }
    }
}

impl Source for Portal {
    type Observer = Watcher;
    type Capture = Eyes;
    type Input = Fingers;
    type Clipboard = Board;
    type Consent = Porter;

    async fn open(context: &HelperContext) -> Result<Parts<Self>, EntryFailure> {
        let engine = Engine::open().await.map_err(|error| entry(&error))?;
        let (needs, inbox) = mpsc::unbounded_channel();
        let (front, fronts) = watch::channel(Front {
            phase: Phase::Idle,
            live: None,
            remembered: false,
        });
        let (stops, stopped) = watch::channel(0);
        let (pointer, seen) = watch::channel(Seen::default());
        let desk = Desk::new(
            Store::for_account(),
            context.session.clone(),
            engine.view.clone(),
            inbox,
            front,
            stops,
            pointer,
            engine.clipboard,
        );
        tokio::spawn(desk.run());
        if !engine.idle {
            let orders = engine.orders.clone();
            tokio::spawn(async move {
                if let Err(error) = idle::follow(orders).await {
                    tracing::warn!(error = %diagnostics::chain(&error), "notice the person at the computer");
                }
            });
        }
        Ok(Parts {
            observer: Watcher {
                session: context.session.clone(),
                view: engine.view.clone(),
                front: fronts.clone(),
                pointer: seen,
                orders: engine.orders.clone(),
                touches: 0,
                pointed: None,
                served: false,
                first: true,
            },
            capture: Eyes {
                needs: needs.clone(),
            },
            input: Fingers {
                needs: needs.clone(),
                orders: engine.orders.clone(),
                view: engine.view.clone(),
            },
            clipboard: if engine.clipboard {
                Board::Compositor(parts::Board::new(&engine))
            } else {
                Board::Portal(needs.clone())
            },
            consent: Porter {
                own: Doorkeeper::new(&engine),
                needs,
                front: fronts,
                stops: stopped,
            },
        })
    }
}
