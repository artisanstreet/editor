use super::{
    board::Board,
    course::{Course, Move, Phase, Refusal},
    grant::{Closing, GrantError, Granted, Keys, SharedDisplay, negotiate},
    hands::Hands,
    notify::{Notifier, Place},
    screen::{Screen, Seen},
    store::{RestoreToken, Store},
};
use crate::shared::{
    Action,
    platform::linux::compositor::{
        layout::{Layout, Output, Spot},
        wire::View,
    },
};
use artisan_api::desktop::shared::{DisplayId, InputFailure};
use ashpd::zbus::proxy::SignalStream;
use desktop_service::ipc::{ScreenSession, SessionScene};
use futures::StreamExt as _;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::Duration,
};
use tokio::{
    sync::{mpsc, oneshot, watch},
    task::{JoinError, JoinHandle},
    time::{Instant, sleep_until},
};

const MEND_WAIT: Duration = Duration::from_millis(500);

#[derive(Debug)]
pub enum Need {
    Viewers(usize),
    Use(oneshot::Sender<Option<Arc<Live>>>),
    Approve(oneshot::Sender<Answer>),
    Stop,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Allowed,
    Declined,
    Failed,
}

#[derive(Debug)]
enum Grip {
    Libei(Hands),
    Portal(Notifier),
    Refused,
}

#[derive(Debug)]
pub struct Live {
    screens: BTreeMap<DisplayId, Screen>,
    grip: Grip,
    pub board: Option<Board>,
    _closing: Closing,
}

impl Live {
    pub fn screen(&self, display: DisplayId) -> Option<&Screen> {
        self.screens.get(&display)
    }

    pub fn shows(&self, display: DisplayId) -> bool {
        self.screens
            .get(&display)
            .is_some_and(|screen| !screen.ended())
    }

    fn lost(&self, display: DisplayId) -> bool {
        self.screens.get(&display).is_some_and(Screen::ended)
    }

    fn is_outgrown(&self) -> bool {
        matches!(&self.grip, Grip::Libei(hands) if hands.is_outgrown())
    }

    async fn outgrow(&self) {
        match &self.grip {
            Grip::Libei(hands) => hands.outgrow().await,
            Grip::Portal(_) | Grip::Refused => std::future::pending().await,
        }
    }

    async fn torn(&self) {
        let ends = self.screens.values().map(|screen| Box::pin(screen.end()));
        let screen_ended = async {
            if self.screens.is_empty() {
                std::future::pending::<()>().await;
            }
            futures::future::select_all(ends).await;
        };
        tokio::select! {
            () = screen_ended => {}
            () = self.outgrow() => {}
        }
    }

    pub const fn controls(&self) -> bool {
        !matches!(self.grip, Grip::Refused)
    }

    pub fn display_of(&self, node: u32) -> Option<DisplayId> {
        self.screens
            .iter()
            .find(|(_, screen)| screen.node() == node)
            .map(|(display, _)| *display)
    }

    fn run(&self, active: bool) {
        for screen in self.screens.values() {
            screen.run(active);
        }
    }

    pub async fn act(
        &self,
        action: Action,
        aimed: Option<(Spot, &Output)>,
    ) -> Result<(), InputFailure> {
        match &self.grip {
            Grip::Libei(hands) => hands.act(action, aimed.map(|(spot, _)| spot)).await,
            Grip::Portal(notifier) => {
                let place = aimed.and_then(|(spot, output)| {
                    Some(Place {
                        node: self.screens.get(&output.id())?.node(),
                        x: spot.x - f64::from(output.logical.x),
                        y: spot.y - f64::from(output.logical.y),
                    })
                });
                notifier.act(action, place).await
            }
            Grip::Refused => Err(InputFailure::Unsupported),
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Front {
    pub phase: Phase,
    pub live: Option<Arc<Live>>,
    pub remembered: bool,
}

#[derive(Clone, Copy, Debug)]
enum Mend {
    Watching,
    Due(Instant),
    Tried,
}

impl Mend {
    async fn due(self, live: Option<&Arc<Live>>) -> Self {
        match (self, live) {
            (Self::Watching, Some(live)) => {
                live.torn().await;
                Self::Due(Instant::now() + MEND_WAIT)
            }
            (Self::Due(at), Some(_)) => {
                sleep_until(at).await;
                Self::Tried
            }
            (Self::Tried, _) | (Self::Watching | Self::Due(_), None) => {
                std::future::pending().await
            }
        }
    }
}

struct Assembled {
    live: Arc<Live>,
    closed: SignalStream<'static>,
    repeated: bool,
}

pub(crate) struct Desk {
    course: Course,
    store: Option<Store>,
    session: watch::Receiver<ScreenSession>,
    view: watch::Receiver<View>,
    needs: mpsc::UnboundedReceiver<Need>,
    front: watch::Sender<Front>,
    stops: watch::Sender<u64>,
    pointer: watch::Sender<Seen>,
    live: Option<Arc<Live>>,
    closed: Option<SignalStream<'static>>,
    asking: Option<JoinHandle<Result<Granted, GrantError>>>,
    widening: Option<JoinHandle<Result<Granted, GrantError>>>,
    mend: Mend,
    waiting: Vec<oneshot::Sender<Option<Arc<Live>>>>,
    invited: Vec<oneshot::Sender<Answer>>,
    unwanted: BTreeSet<DisplayId>,
    seen: Option<Layout>,
    own_clipboard: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Pairing<'a> {
    Shown(&'a Output),
    Repeated,
    Unknown,
}

pub(crate) fn pair<'a>(
    layout: &'a Layout,
    position: Option<(i32, i32)>,
    size: Option<(i32, i32)>,
    taken: &BTreeSet<DisplayId>,
) -> Pairing<'a> {
    let at_corner = position.and_then(|corner| {
        layout
            .outputs()
            .iter()
            .find(|output| (output.logical.x, output.logical.y) == corner)
    });
    if let Some(output) = at_corner {
        return if taken.contains(&output.id()) {
            Pairing::Repeated
        } else {
            Pairing::Shown(output)
        };
    }
    let free = || {
        layout
            .outputs()
            .iter()
            .filter(|output| !taken.contains(&output.id()))
    };
    let sized = |output: &&Output| {
        size.is_none_or(|(width, height)| {
            i64::from(width) == i64::from(output.logical.width)
                && i64::from(height) == i64::from(output.logical.height)
        })
    };
    let mut matching = free().filter(sized);
    matching
        .next()
        .filter(|_| matching.next().is_none())
        .or_else(|| {
            let mut left = free();
            left.next().filter(|_| left.next().is_none())
        })
        .map_or(Pairing::Unknown, Pairing::Shown)
}

async fn finished(
    task: &mut Option<JoinHandle<Result<Granted, GrantError>>>,
) -> Result<Result<Granted, GrantError>, JoinError> {
    let result = match task {
        Some(running) => running.await,
        None => std::future::pending().await,
    };
    *task = None;
    result
}

async fn ended(closed: &mut Option<SignalStream<'static>>) {
    match closed {
        Some(signal) => {
            if signal.next().await.is_none() {
                tracing::debug!("the desktop bus stopped reporting on screen sharing");
            }
        }
        None => std::future::pending().await,
    }
    *closed = None;
}

impl Desk {
    #[expect(
        clippy::too_many_arguments,
        reason = "the desk joins every channel of the portal backend once"
    )]
    pub(crate) fn new(
        store: Option<Store>,
        session: watch::Receiver<ScreenSession>,
        view: watch::Receiver<View>,
        needs: mpsc::UnboundedReceiver<Need>,
        front: watch::Sender<Front>,
        stops: watch::Sender<u64>,
        pointer: watch::Sender<Seen>,
        own_clipboard: bool,
    ) -> Self {
        let locked = matches!(session.borrow().scene, SessionScene::Locked { .. });
        Self {
            course: Course::new(locked),
            store,
            session,
            view,
            needs,
            front,
            stops,
            pointer,
            live: None,
            closed: None,
            asking: None,
            widening: None,
            mend: Mend::Watching,
            waiting: Vec::new(),
            invited: Vec::new(),
            unwanted: BTreeSet::new(),
            seen: None,
            own_clipboard,
        }
    }

    fn token(&self) -> Option<RestoreToken> {
        match self.store.as_ref()?.load() {
            Ok(token) => token,
            Err(error) => {
                tracing::warn!(error = %diagnostics::chain(&error), "remember screen sharing");
                None
            }
        }
    }

    fn publish(&self) {
        self.front.send_replace(Front {
            phase: self.course.phase(),
            live: self.live.clone(),
            remembered: self.live.is_some() || self.token().is_some(),
        });
    }

    fn answer(&mut self, live: Option<&Arc<Live>>, answer: Answer) {
        for waiting in self.waiting.drain(..) {
            if waiting.send(live.cloned()).is_err() {
                tracing::debug!("nobody waits for screen sharing any more");
            }
        }
        for invited in self.invited.drain(..) {
            if invited.send(answer).is_err() {
                tracing::debug!("the viewer left before screen sharing was approved");
            }
        }
    }

    fn abandon(&mut self) {
        for task in [self.asking.take(), self.widening.take()]
            .into_iter()
            .flatten()
        {
            task.abort();
        }
    }

    fn close(&mut self) {
        self.abandon();
        self.closed = None;
        self.live = None;
        self.pointer.send_replace(Seen::default());
    }

    fn carry_out(&mut self, step: Option<Move>) {
        match step {
            None => {}
            Some(Move::Ask) => {
                let token = self.token();
                self.asking = Some(tokio::spawn(negotiate(token, !self.own_clipboard)));
            }
            Some(Move::Abandon) => {
                self.abandon();
                self.answer(None, Answer::Declined);
            }
            Some(Move::Close | Move::HandOver) => {
                self.close();
                self.answer(None, Answer::Failed);
            }
            Some(Move::ReportStop) => {
                self.close();
                self.answer(None, Answer::Declined);
                self.stops.send_modify(|stops| *stops += 1);
            }
        }
        self.publish();
    }

    fn remember(&self, token: Option<&RestoreToken>) {
        let Some(store) = &self.store else { return };
        let result = match token {
            Some(token) => store.save(token),
            None => store.forget(),
        };
        if let Err(error) = result {
            tracing::warn!(error = %diagnostics::chain(&error), "remember screen sharing");
        }
    }

    fn assemble(&self, granted: Granted) -> Assembled {
        let layout = self.view.borrow().layout.clone().unwrap_or_default();
        let mut taken = BTreeSet::new();
        let mut screens = BTreeMap::new();
        let mut repeated = false;
        for SharedDisplay {
            node,
            position,
            size,
            pipe,
        } in granted.displays
        {
            let output = match pair(&layout, position, size, &taken) {
                Pairing::Shown(output) => output,
                Pairing::Repeated => {
                    tracing::info!(node, ?position, "the desktop shared one display twice");
                    repeated = true;
                    continue;
                }
                Pairing::Unknown => {
                    tracing::warn!(node, ?position, ?size, "a shared screen matches no display");
                    continue;
                }
            };
            taken.insert(output.id());
            screens.insert(output.id(), Screen::open(pipe, node, self.pointer.clone()));
        }
        let lease = Arc::clone(granted.closing.lease());
        let grip = match granted.keys {
            Keys::Libei(pipe) => match Hands::open(pipe) {
                Ok(hands) => Grip::Libei(hands),
                Err(error) => {
                    tracing::error!(error = %diagnostics::chain(&error), "open desktop input");
                    Grip::Refused
                }
            },
            Keys::Portal => Grip::Portal(Notifier {
                remote: granted.remote,
                lease: Arc::clone(&lease),
                wheel: std::sync::Mutex::default(),
            }),
            Keys::Refused => Grip::Refused,
        };
        let board = granted
            .clipboard
            .map(|clipping| Board::open(clipping, lease, granted.path));
        let live = Arc::new(Live {
            screens,
            grip,
            board,
            _closing: granted.closing,
        });
        Assembled {
            live,
            closed: granted.closed,
            repeated,
        }
    }

    fn settled(&mut self, result: Result<Result<Granted, GrantError>, JoinError>) {
        let now = Instant::now();
        match result {
            Ok(Ok(granted)) => {
                self.remember(granted.token.as_ref());
                let Assembled {
                    live,
                    closed,
                    repeated,
                } = self.assemble(granted);
                self.course.granted();
                self.mend = Mend::Watching;
                self.closed = Some(closed);
                self.answer(Some(&live), Answer::Allowed);
                self.live = Some(live);
                self.unwanted = if repeated {
                    BTreeSet::new()
                } else {
                    self.uncovered()
                };
                self.widen();
            }
            Ok(Err(error)) => {
                let declined = matches!(error, GrantError::Declined(_));
                tracing::warn!(error = %diagnostics::chain(&error), "share the screen");
                let (refusal, answer) = if declined {
                    (Refusal::Declined, Answer::Declined)
                } else {
                    (Refusal::Broken, Answer::Failed)
                };
                self.course.refused(now, refusal);
                self.answer(None, answer);
            }
            Err(error) if error.is_cancelled() => {}
            Err(error) => {
                tracing::error!(%error, "ask for screen sharing");
                self.course.refused(now, Refusal::Broken);
                self.answer(None, Answer::Failed);
            }
        }
        self.publish();
    }

    fn widened(&mut self, result: Result<Result<Granted, GrantError>, JoinError>) {
        match result {
            Ok(Ok(granted)) => {
                self.remember(granted.token.as_ref());
                let Assembled {
                    live,
                    closed,
                    repeated,
                } = self.assemble(granted);
                self.closed = Some(closed);
                self.live = Some(live);
                self.mend = Mend::Watching;
                self.publish();
                if repeated {
                    self.unwanted.clear();
                    self.widen();
                    return;
                }
            }
            Ok(Err(error)) => {
                tracing::info!(error = %diagnostics::chain(&error), "share a new display");
            }
            Err(error) => tracing::debug!(%error, "ask for a new display"),
        }
        self.unwanted = self.uncovered();
    }

    fn uncovered(&self) -> BTreeSet<DisplayId> {
        let Some(live) = &self.live else {
            return BTreeSet::new();
        };
        self.view
            .borrow()
            .layout
            .iter()
            .flat_map(Layout::outputs)
            .map(Output::id)
            .filter(|display| !live.shows(*display))
            .collect()
    }

    fn renew(&mut self) {
        if self.widening.is_none() && self.course.phase() == Phase::Live {
            let token = self.token();
            self.widening = Some(tokio::spawn(negotiate(token, !self.own_clipboard)));
        }
    }

    fn widen(&mut self) {
        let uncovered = self.uncovered();
        self.unwanted.retain(|display| uncovered.contains(display));
        if self.widening.is_none()
            && self.course.phase() == Phase::Live
            && uncovered
                .iter()
                .any(|display| !self.unwanted.contains(display))
        {
            let returning = self.live.as_ref().is_some_and(|live| {
                uncovered
                    .difference(&self.unwanted)
                    .all(|display| live.lost(*display))
            });
            let token = if returning { self.token() } else { None };
            self.widening = Some(tokio::spawn(negotiate(token, !self.own_clipboard)));
        }
    }

    fn rearranged(&mut self) {
        let layout = self.view.borrow_and_update().layout.clone();
        if layout == self.seen {
            return;
        }
        let first = self.seen.is_none();
        self.seen = layout;
        if !first {
            self.course.rearranged(Instant::now());
            self.widen();
            self.publish();
        }
    }

    fn need(&mut self, need: Need) {
        let now = Instant::now();
        let step = match need {
            Need::Viewers(viewers) => self.course.watched(now, viewers),
            Need::Use(reply) => {
                let step = self.course.used(now);
                match (&self.live, self.course.phase()) {
                    (None, Phase::Asking) => self.waiting.push(reply),
                    (live, _) => {
                        if reply.send(live.clone()).is_err() {
                            tracing::debug!("nobody waits for screen sharing any more");
                        }
                    }
                }
                if step.is_none() {
                    return;
                }
                step
            }
            Need::Approve(reply) => {
                let step = self.course.invited(now);
                match (&self.live, self.course.phase()) {
                    (None, Phase::Asking) => self.invited.push(reply),
                    (live, _) => {
                        let answer = if live.is_some() {
                            Answer::Allowed
                        } else {
                            Answer::Failed
                        };
                        if reply.send(answer).is_err() {
                            tracing::debug!("the viewer left before screen sharing was approved");
                        }
                    }
                }
                step
            }
            Need::Stop => self.course.stopped(now),
        };
        if let Some(live) = &self.live {
            live.run(true);
        }
        self.carry_out(step);
    }

    fn give_up_unattended_prompt(&mut self) {
        let left = !self.invited.is_empty() && self.invited.iter().all(oneshot::Sender::is_closed);
        self.invited.retain(|invited| !invited.is_closed());
        if left && self.waiting.is_empty() && self.course.phase() == Phase::Asking {
            let step = self.course.stopped(Instant::now());
            self.carry_out(step);
        }
    }

    pub(crate) async fn run(mut self) {
        self.publish();
        loop {
            let deadline = self.course.deadline(Instant::now());
            let prompted = self.invited.first_mut();
            tokio::select! {
                need = self.needs.recv() => match need {
                    Some(need) => self.need(need),
                    None => return,
                },
                result = finished(&mut self.asking) => self.settled(result),
                result = finished(&mut self.widening) => self.widened(result),
                mend = self.mend.due(self.live.as_ref()) => {
                    self.mend = mend;
                    if matches!(mend, Mend::Tried) {
                        if self.live.as_ref().is_some_and(|live| live.is_outgrown()) {
                            self.renew();
                        } else {
                            self.widen();
                        }
                        self.publish();
                    }
                }
                () = ended(&mut self.closed) => {
                    self.abandon();
                    self.live = None;
                    self.pointer.send_replace(Seen::default());
                    let step = self.course.closed(Instant::now());
                    self.carry_out(step);
                }
                changed = self.session.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    let locked =
                        matches!(self.session.borrow_and_update().scene, SessionScene::Locked { .. });
                    let step = self.course.lock(locked);
                    self.carry_out(step);
                }
                changed = self.view.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    self.rearranged();
                }
                () = async {
                    match prompted {
                        Some(invited) => invited.closed().await,
                        None => std::future::pending().await,
                    }
                } => self.give_up_unattended_prompt(),
                () = async {
                    match deadline {
                        Some(deadline) => sleep_until(deadline).await,
                        None => std::future::pending().await,
                    }
                } => {
                    let step = self.course.tick(Instant::now());
                    self.carry_out(step);
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "../../../../../tests/shared/platform/linux/portal/desk.rs"]
mod tests;
