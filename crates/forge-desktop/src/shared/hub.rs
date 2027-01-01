use super::{
    clipboard::ClipboardItem,
    computer::{Computer, Done, Ground, Manner, TaskFailure},
    floor::{Entrant, Floor},
    held::Action,
    link::{Admission, Approval, Backend, Clip, Facts, Session, View, Viewed},
};
use artisan_api::{
    DeviceId, ThreadId,
    desktop::shared::{
        Access, ClipboardCommand, ClipboardContent, ClipboardFailure, Command, ControlCommand,
        ControlFailure, Cursor, DecodeError, EncodeError, EntryFailure, Envelope, Event, Holder,
        InputFailure, Notice, PROTOCOL, ParticipantId, PictureId, Refusal, Reply, Request, Roster,
        SessionToken, Setup, ShapeId, Start, Update, Watch,
    },
};
use std::{collections::BTreeMap, sync::Arc, time::Duration};
use tokio::{
    sync::{Mutex, OwnedMutexGuard, oneshot, watch},
    time::Instant,
};

const IDLE: Duration = Duration::from_secs(15);
const SILENCE: Duration = Duration::from_secs(2);
const TICK: Duration = Duration::from_millis(250);
const APPROVAL: Duration = Duration::from_secs(120);
const PROBE: Duration = Duration::from_millis(350);
const HOLD: Duration = Duration::from_secs(5);
const OVERTAKEN: Duration = Duration::from_secs(2);

enum Entry {
    Asking {
        answer: oneshot::Receiver<Result<Admission, EntryFailure>>,
        until: Instant,
    },
    Inside(Inside),
    Ended(Refusal),
}

struct Inside {
    participant: ParticipantId,
    approval: Approval,
    shape: Option<ShapeId>,
}

#[derive(Clone, Copy, Default)]
struct Reel {
    turn: u64,
    sent: Option<PictureId>,
}

struct Viewing {
    reel: watch::Sender<Reel>,
    device: DeviceId,
    name: String,
    stops: u64,
    order: watch::Sender<u64>,
    seen: Instant,
    entry: Entry,
}

#[derive(Default)]
struct State {
    floor: Floor,
    viewers: BTreeMap<String, Viewing>,
}

pub struct Hub<B> {
    backend: B,
    state: Mutex<State>,
    agents: Arc<Mutex<()>>,
}

impl<B> std::fmt::Debug for Hub<B> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Hub").finish_non_exhaustive()
    }
}

#[derive(Clone, Debug)]
pub struct Viewer {
    pub device: DeviceId,
}

pub fn refuse(refusal: Refusal) -> Result<Vec<u8>, EncodeError> {
    Envelope::new(Reply::Refused(refusal)).encode()
}

struct Abandoned<B: Backend> {
    hub: Arc<Hub<B>>,
    session: Option<String>,
}

impl<B: Backend> Abandoned<B> {
    fn answered(mut self) {
        self.session = None;
    }
}

impl<B: Backend> Drop for Abandoned<B> {
    fn drop(&mut self) {
        if let Some(session) = self.session.take() {
            let hub = Arc::clone(&self.hub);
            tokio::spawn(async move { hub.let_go(&session).await });
        }
    }
}

fn key(session: &SessionToken) -> String {
    serde_json::to_string(session).expect("invariant: a desktop session token serializes")
}

enum Standing {
    Waiting {
        left: Duration,
    },
    Inside {
        participant: ParticipantId,
        shape: Option<ShapeId>,
        replay: bool,
    },
}

enum Decided {
    Waiting { left: Duration },
    Approved,
    Refused(EntryFailure),
}

fn decide(
    answer: &mut oneshot::Receiver<Result<Admission, EntryFailure>>,
    until: Instant,
    now: Instant,
) -> Decided {
    let left = until.saturating_duration_since(now);
    match answer.try_recv() {
        Ok(Ok(Admission::Approved)) => Decided::Approved,
        Ok(Ok(Admission::Declined)) => Decided::Refused(EntryFailure::Declined),
        Ok(Err(failure)) => Decided::Refused(failure),
        Err(oneshot::error::TryRecvError::Closed) => Decided::Refused(EntryFailure::HelperFailed),
        Err(oneshot::error::TryRecvError::Empty) if left.is_zero() => {
            Decided::Refused(EntryFailure::ApprovalExpired)
        }
        Err(oneshot::error::TryRecvError::Empty) => Decided::Waiting { left },
    }
}

fn valid(approval: &Approval, session: &Session) -> bool {
    match (approval, session) {
        (Approval::Unattended, _) | (Approval::By(_), Session::Moving(_)) => true,
        (Approval::By(_), Session::SignIn) => false,
        (Approval::By(approver), Session::Account(account)) => approver == account,
    }
}

const fn entry(setup: &Setup) -> Result<Access, EntryFailure> {
    match setup {
        Setup::Ready { access } => Ok(*access),
        Setup::ServiceMissing => Err(EntryFailure::ServiceMissing),
        Setup::ServiceOutdated => Err(EntryFailure::ServiceOutdated),
        Setup::PermissionsMissing(missing) => match missing.as_slice() {
            [first, ..] => Err(EntryFailure::PermissionMissing(*first)),
            [] => Err(EntryFailure::HelperFailed),
        },
    }
}

impl<B: Backend> Hub<B> {
    pub fn start(backend: B) -> Arc<Self> {
        let hub = Arc::new(Self {
            backend,
            state: Mutex::default(),
            agents: Arc::default(),
        });
        tokio::spawn(Self::watch(Arc::downgrade(&hub)));
        hub
    }

    async fn watch(hub: std::sync::Weak<Self>) {
        let Some(mut facts) = hub.upgrade().map(|hub| hub.backend.facts()) else {
            return;
        };
        loop {
            let changed = tokio::time::timeout(TICK, facts.changed()).await;
            let Some(hub) = hub.upgrade() else {
                return;
            };
            if changed.is_ok_and(|changed| changed.is_err()) {
                return;
            }
            let now = facts.borrow_and_update().clone();
            hub.refresh(&now).await;
        }
    }

    fn facts(&self) -> Facts {
        self.backend.facts().borrow().clone()
    }

    async fn act(&self, actions: Vec<Action>) -> Option<InputFailure> {
        if actions.is_empty() {
            return None;
        }
        self.backend.act(actions).await.err()
    }

    async fn release(&self, actions: Vec<Action>) {
        if let Some(error) = self.act(actions).await {
            tracing::warn!(error = %diagnostics::chain(&error), "release desktop input");
        }
    }

    async fn refresh(&self, facts: &Facts) {
        let now = Instant::now();
        let mut state = self.state.lock().await;
        let mut actions = state.floor.show(facts.stage);
        if let Some(touched) = facts.touched {
            let current = state.floor.touch(touched);
            actions.extend(current);
        }
        let mut left = Vec::new();
        let State { floor, viewers } = &mut *state;
        viewers.retain(|_, viewing| {
            let idle = now.saturating_duration_since(viewing.seen) >= IDLE;
            let ending = if viewing.stops == facts.stops {
                match &viewing.entry {
                    Entry::Inside(inside) if !valid(&inside.approval, &facts.session) => {
                        Some(Refusal::ApproverLeft)
                    }
                    Entry::Inside(_) | Entry::Asking { .. } | Entry::Ended(_) => None,
                }
            } else {
                Some(Refusal::Stopped)
            };
            if let Entry::Inside(inside) = &viewing.entry
                && (idle || ending.is_some())
            {
                actions.extend(floor.leave(inside.participant));
                left.push(inside.participant);
            }
            if let Some(refusal) = ending
                && !matches!(viewing.entry, Entry::Ended(_))
            {
                viewing.entry = Entry::Ended(refusal);
            }
            !idle
        });
        let silent: Vec<ParticipantId> = state
            .viewers
            .values()
            .filter(|viewing| now.saturating_duration_since(viewing.seen) >= SILENCE)
            .filter_map(|viewing| match &viewing.entry {
                Entry::Inside(inside) => Some(inside.participant),
                Entry::Asking { .. } | Entry::Ended(_) => None,
            })
            .collect();
        for participant in silent {
            actions.extend(state.floor.let_go(participant));
        }
        actions.extend(state.floor.settle(now));
        self.release(actions).await;
        drop(state);
        for participant in left {
            self.backend.forget(participant).await;
        }
    }

    async fn let_go(&self, session: &str) {
        let mut state = self.state.lock().await;
        let participant = match state.viewers.get(session) {
            Some(Viewing {
                entry: Entry::Inside(inside),
                ..
            }) => inside.participant,
            Some(Viewing {
                entry: Entry::Asking { .. } | Entry::Ended(_),
                ..
            })
            | None => return,
        };
        let actions = state.floor.let_go(participant);
        self.release(actions).await;
    }

    pub async fn serve(
        self: &Arc<Self>,
        viewer: Viewer,
        wire: Vec<u8>,
    ) -> Result<Vec<u8>, EncodeError> {
        let request = match Envelope::<Request>::decode(&wire) {
            Ok(request) => request,
            Err(error) => {
                Self::malformed(&viewer, &error);
                return refuse(Refusal::Malformed);
            }
        };
        let mut answer = self
            .reply(&viewer, request)
            .await
            .unwrap_or_else(|refusal| Envelope::new(Reply::Refused(refusal)));
        let encoded = answer.encode();
        if matches!(encoded, Err(EncodeError::MessageLength { .. }))
            && let Reply::Update(update) = &mut answer.message
            && matches!(update.clipboard, Some(ClipboardContent::Text(_)))
        {
            update.clipboard = None;
            update
                .notices
                .push(Notice::Clipboard(ClipboardFailure::TooLarge));
            return answer.encode();
        }
        encoded
    }

    pub(super) async fn reply(
        self: &Arc<Self>,
        viewer: &Viewer,
        request: Envelope<Request>,
    ) -> Result<Envelope<Reply>, Refusal> {
        let session = match &request.message {
            Request::Exchange { session, .. } => Some(key(session)),
            Request::Hello { .. }
            | Request::Open { .. }
            | Request::Look { .. }
            | Request::Close { .. } => None,
        };
        let abandoned = Abandoned {
            hub: Arc::clone(self),
            session,
        };
        let (hub, viewer) = (Arc::clone(self), viewer.clone());
        let reply = tokio::spawn(async move { hub.answer(&viewer, request).await })
            .await
            .expect("invariant: answering a desktop request does not panic");
        abandoned.answered();
        reply
    }

    pub(super) fn subscribe(&self) -> watch::Receiver<Facts> {
        self.backend.facts()
    }

    fn malformed(viewer: &Viewer, error: &DecodeError) {
        tracing::warn!(device = %viewer.device, error = %diagnostics::chain(error), "read a desktop request");
    }

    async fn answer(
        self: &Arc<Self>,
        viewer: &Viewer,
        request: Envelope<Request>,
    ) -> Result<Envelope<Reply>, Refusal> {
        match &request.message {
            Request::Hello { versions } => {
                let version = PROTOCOL
                    .agree(*versions)
                    .ok_or(Refusal::Version { host: PROTOCOL })?;
                Ok(Envelope::new(Reply::Welcome {
                    version,
                    host: self.facts().host,
                }))
            }
            Request::Open { version, name } => {
                if !PROTOCOL.includes(*version) {
                    return Err(Refusal::Version { host: PROTOCOL });
                }
                self.open(viewer, name).await
            }
            Request::Close { session } => self.close(viewer, &key(session)).await,
            Request::Exchange { .. } => self.exchange(viewer, request).await,
            Request::Look {
                session,
                turn,
                start,
                watch,
            } => {
                self.look(viewer, &key(session), *turn, *start, watch.clone())
                    .await
            }
        }
    }

    async fn open(
        self: &Arc<Self>,
        viewer: &Viewer,
        name: &str,
    ) -> Result<Envelope<Reply>, Refusal> {
        let facts = self.facts();
        let access = entry(&facts.host.setup).map_err(Refusal::Entry)?;
        if facts.session == Session::Moving(desktop_service::ipc::Withdrawal::AnotherAccount) {
            return Err(Refusal::Entry(EntryFailure::AnotherAccount));
        }
        let mut random = [0; 32];
        getrandom::fill(&mut random).map_err(|error| {
            tracing::error!(device = %viewer.device, %error, "issue a desktop session");
            Refusal::Entry(EntryFailure::HelperFailed)
        })?;
        let session = SessionToken::from_random(random);
        let now = Instant::now();
        let name: String = name.chars().filter(|c| !c.is_control()).take(80).collect();
        let mut state = self.state.lock().await;
        let entry = match access {
            Access::Unattended => Entry::Inside(Inside {
                participant: state.floor.join(Entrant::Person { name: name.clone() }),
                approval: Approval::Unattended,
                shape: None,
            }),
            Access::AskSomeone => {
                let (answer, question) = oneshot::channel();
                self.question(name.clone(), answer);
                Entry::Asking {
                    answer: question,
                    until: now + APPROVAL,
                }
            }
        };
        state.viewers.insert(
            key(&session),
            Viewing {
                reel: watch::Sender::default(),
                device: viewer.device.clone(),
                name,
                stops: facts.stops,
                order: watch::Sender::new(0),
                seen: now,
                entry,
            },
        );
        drop(state);
        Ok(Envelope::new(Reply::Opened { session }))
    }

    fn question(
        self: &Arc<Self>,
        name: String,
        mut answer: oneshot::Sender<Result<Admission, EntryFailure>>,
    ) {
        let hub = Arc::clone(self);
        tokio::spawn(async move {
            let decision = tokio::select! {
                decision = hub.backend.ask(name) => decision,
                () = answer.closed() => return,
            };
            if answer.send(decision).is_err() {
                tracing::debug!("the viewer left before the approval was answered");
            }
        });
    }

    pub async fn ask_person(&self, name: String) -> Result<Admission, EntryFailure> {
        tokio::time::timeout(APPROVAL, self.backend.ask(name))
            .await
            .unwrap_or(Err(EntryFailure::ApprovalExpired))
    }

    async fn close(&self, viewer: &Viewer, session: &str) -> Result<Envelope<Reply>, Refusal> {
        let mut state = self.state.lock().await;
        if state
            .viewers
            .get(session)
            .is_none_or(|viewing| viewing.device != viewer.device)
        {
            return Err(Refusal::Expired);
        }
        let viewing = state
            .viewers
            .remove(session)
            .expect("invariant: the closing viewer was just found");
        if let Entry::Inside(inside) = viewing.entry {
            let actions = state.floor.leave(inside.participant);
            self.release(actions).await;
            drop(state);
            self.backend.forget(inside.participant).await;
        }
        Ok(Envelope::new(Reply::Closed))
    }

    async fn standing(
        &self,
        state: &mut State,
        viewer: &Viewer,
        session: &str,
        sequence: u64,
        facts: &Facts,
        now: Instant,
    ) -> Result<Standing, Refusal> {
        let State { floor, viewers } = state;
        let viewing = viewers
            .get_mut(session)
            .filter(|viewing| viewing.device == viewer.device)
            .ok_or(Refusal::Expired)?;
        if viewing.stops != facts.stops {
            return Err(Refusal::Stopped);
        }
        let next = *viewing.order.borrow();
        let replay = match next.checked_sub(sequence) {
            Some(0) => false,
            Some(_) => true,
            None => return Err(Refusal::Expired),
        };
        viewing.seen = now;
        if !replay {
            viewing.order.send_replace(
                sequence
                    .checked_add(1)
                    .expect("invariant: desktop sequence fits in u64"),
            );
        }
        if let Entry::Asking { answer, until } = &mut viewing.entry {
            viewing.entry = match decide(answer, *until, now) {
                Decided::Waiting { left } => return Ok(Standing::Waiting { left }),
                Decided::Refused(refusal) => Entry::Ended(Refusal::Entry(refusal)),
                Decided::Approved => match &facts.session {
                    Session::Account(account) => Entry::Inside(Inside {
                        participant: floor.join(Entrant::Person {
                            name: viewing.name.clone(),
                        }),
                        approval: Approval::By(account.clone()),
                        shape: None,
                    }),
                    Session::Moving(_) | Session::SignIn => Entry::Ended(Refusal::ApproverLeft),
                },
            };
        }
        let inside = match &viewing.entry {
            Entry::Inside(inside) => inside,
            Entry::Ended(refusal) => {
                let refusal = refusal.clone();
                viewers.remove(session);
                return Err(refusal);
            }
            Entry::Asking { .. } => {
                unreachable!("invariant: a decided viewer is no longer asking")
            }
        };
        let (participant, shape) = (inside.participant, inside.shape);
        if !valid(&inside.approval, &facts.session) {
            viewers.remove(session);
            let released = floor.leave(participant);
            self.release(released).await;
            return Err(Refusal::ApproverLeft);
        }
        Ok(Standing::Inside {
            participant,
            shape,
            replay,
        })
    }

    async fn exchange(
        &self,
        viewer: &Viewer,
        request: Envelope<Request>,
    ) -> Result<Envelope<Reply>, Refusal> {
        let (message, request) = request.split();
        let Request::Exchange {
            session,
            sequence,
            commands,
            watch,
        } = message
        else {
            unreachable!("invariant: only exchanges reach the exchange step");
        };
        let session = key(&session);
        self.in_order(viewer, &session, sequence).await?;
        let facts = self.facts();
        let now = Instant::now();
        let mut state = self.state.lock().await;
        let released = state.floor.show(facts.stage);
        self.release(released).await;
        let standing = self
            .standing(&mut state, viewer, &session, sequence, &facts, now)
            .await?;
        let (participant, outline, replay) = match standing {
            Standing::Waiting { left } => {
                drop(state);
                tokio::time::sleep(PROBE).await;
                return Ok(Envelope::new(Reply::AwaitingApproval {
                    sequence,
                    seconds_left: u16::try_from(left.as_secs())
                        .expect("invariant: an approval lasts two minutes"),
                }));
            }
            Standing::Inside {
                participant,
                shape,
                replay,
            } => (participant, shape, replay),
        };
        let floor = &mut state.floor;
        let commands = if replay { Vec::new() } else { commands };
        let (clipboard, mut notices) = self
            .obey(floor, participant, request.map(|()| commands), &facts, now)
            .await;
        drop(state);
        let watch = match watch {
            Watch::Display {
                display,
                quality,
                mbps,
                codecs,
                shown: last,
            } => Watch::Display {
                display,
                quality,
                mbps,
                codecs,
                shown: last.filter(|_| !replay),
            },
            Watch::Paused => Watch::Paused,
        };
        let mut answer = self
            .view(View {
                viewer: participant,
                watch,
                shape: outline.filter(|_| !replay),
            })
            .await;
        let facts = self.facts();
        let shape = answer.message.shape.as_ref().map(|shape| shape.id);
        let roster = self.seen(&session, participant, shape).await?;
        let clipboard = clipboard.map(|item| item.send(|bytes| answer.attach(bytes)));
        Ok(answer.map(|viewed| {
            notices.extend(viewed.notices);
            Reply::Update(Box::new(Update {
                sequence,
                stage: facts.stage,
                displays: facts.displays,
                roster,
                cursor: facts.cursor,
                shape: viewed.shape,
                picture: viewed.picture,
                clipboard,
                notices,
            }))
        }))
    }

    async fn in_order(&self, viewer: &Viewer, session: &str, sequence: u64) -> Result<(), Refusal> {
        let mut order = self
            .state
            .lock()
            .await
            .viewers
            .get(session)
            .filter(|viewing| viewing.device == viewer.device)
            .ok_or(Refusal::Expired)?
            .order
            .subscribe();
        let arrived = order.wait_for(|next| *next >= sequence);
        match tokio::time::timeout(OVERTAKEN, arrived).await {
            Ok(Ok(_)) => Ok(()),
            Ok(Err(closed)) => {
                tracing::debug!(sequence, error = %closed, "the viewer left before its input");
                Err(Refusal::Expired)
            }
            Err(elapsed) => {
                tracing::debug!(sequence, %elapsed, "earlier desktop input never arrived");
                Err(Refusal::Expired)
            }
        }
    }

    async fn view(&self, view: View) -> Envelope<Viewed> {
        self.backend
            .view(Envelope::new(view))
            .await
            .unwrap_or_else(|failure| {
                Envelope::new(Viewed {
                    notices: vec![Notice::Capture(failure)],
                    ..Viewed::default()
                })
            })
    }

    async fn look(
        &self,
        viewer: &Viewer,
        session: &str,
        turn: u64,
        start: Start,
        watch: Watch,
    ) -> Result<Envelope<Reply>, Refusal> {
        let mut turns = {
            let mut state = self.state.lock().await;
            let viewing = state
                .viewers
                .get_mut(session)
                .filter(|viewing| viewing.device == viewer.device)
                .ok_or(Refusal::Expired)?;
            viewing.seen = Instant::now();
            if start == Start::Afresh {
                viewing.reel.send_if_modified(|reel| {
                    let ahead = reel.turn < turn;
                    if ahead {
                        *reel = Reel { turn, sent: None };
                    }
                    ahead
                });
            }
            viewing.reel.subscribe()
        };
        let reel = *turns
            .wait_for(|reel| reel.turn >= turn)
            .await
            .map_err(|closed| {
                tracing::debug!(turn, error = %closed, "the viewer left before its turn");
                Refusal::Expired
            })?;
        if reel.turn != turn {
            return Err(Refusal::Expired);
        }
        let facts = self.facts();
        let (participant, outline) = {
            let mut state = self.state.lock().await;
            let released = state.floor.show(facts.stage);
            self.release(released).await;
            let viewing = state.viewers.get(session).ok_or(Refusal::Expired)?;
            if viewing.stops != facts.stops {
                return Err(Refusal::Stopped);
            }
            match &viewing.entry {
                Entry::Inside(inside) if valid(&inside.approval, &facts.session) => {
                    (inside.participant, inside.shape)
                }
                Entry::Inside(_) => return Err(Refusal::ApproverLeft),
                Entry::Ended(refusal) => return Err(refusal.clone()),
                Entry::Asking { .. } => return Err(Refusal::Expired),
            }
        };
        let watch = match watch {
            Watch::Display {
                display,
                quality,
                mbps,
                codecs,
                ..
            } => Watch::Display {
                display,
                quality,
                mbps,
                codecs,
                shown: match start {
                    Start::Continue => reel.sent,
                    Start::Afresh => None,
                },
            },
            Watch::Paused => Watch::Paused,
        };
        let answer = self
            .view(View {
                viewer: participant,
                watch,
                shape: outline,
            })
            .await;
        let shape = answer.message.shape.as_ref().map(|shape| shape.id);
        let roster = self.seen(session, participant, shape).await?;
        self.advance(
            session,
            turn,
            answer.message.picture.as_ref().map(|picture| picture.id),
        )
        .await?;
        let facts = self.facts();
        Ok(answer.map(|viewed| {
            Reply::Update(Box::new(Update {
                sequence: turn,
                stage: facts.stage,
                displays: facts.displays,
                roster,
                cursor: facts.cursor,
                shape: viewed.shape,
                picture: viewed.picture,
                clipboard: None,
                notices: viewed.notices,
            }))
        }))
    }

    async fn advance(
        &self,
        session: &str,
        turn: u64,
        sent: Option<PictureId>,
    ) -> Result<(), Refusal> {
        let state = self.state.lock().await;
        let viewing = state.viewers.get(session).ok_or(Refusal::Expired)?;
        viewing.reel.send_if_modified(|reel| {
            let current = reel.turn == turn;
            if current {
                *reel = Reel {
                    turn: turn
                        .checked_add(1)
                        .expect("invariant: desktop picture turns fit in u64"),
                    sent: sent.or(reel.sent),
                };
            }
            current
        });
        Ok(())
    }

    async fn seen(
        &self,
        session: &str,
        participant: ParticipantId,
        shape: Option<ShapeId>,
    ) -> Result<Roster, Refusal> {
        let mut state = self.state.lock().await;
        let now = Instant::now();
        let viewing = state.viewers.get_mut(session).ok_or(Refusal::Expired)?;
        viewing.seen = now;
        if let (Entry::Inside(inside), Some(shape)) = (&mut viewing.entry, shape) {
            inside.shape = Some(shape);
        }
        Ok(state.floor.roster(participant, now))
    }

    async fn obey(
        &self,
        floor: &mut Floor,
        participant: ParticipantId,
        mut commands: Envelope<Vec<Command>>,
        facts: &Facts,
        now: Instant,
    ) -> (Option<ClipboardItem>, Vec<Notice>) {
        let mut clipboard = None;
        let mut notices = Vec::new();
        for command in std::mem::take(&mut commands.message) {
            match command {
                Command::Input(events) => {
                    if let Err(failure) = self.input(floor, participant, events, facts, now).await {
                        notices.push(Notice::Input(failure));
                    }
                }
                Command::Control(command) => match floor.control(participant, command, now) {
                    Ok(actions) => {
                        notices.extend(self.act(actions).await.map(Notice::Input));
                    }
                    Err(failure) => notices.push(Notice::Control(failure)),
                },
                Command::Clipboard(command) => {
                    let reached = floor.reach(participant, now);
                    match self.clip(reached, command, &commands).await {
                        Ok(Some(item)) => clipboard = Some(item),
                        Ok(None) => {}
                        Err(failure) => notices.push(Notice::Clipboard(failure)),
                    }
                }
            }
        }
        (clipboard, notices)
    }

    async fn clip<T: Sync>(
        &self,
        reached: Option<Vec<Action>>,
        command: ClipboardCommand,
        attached: &Envelope<T>,
    ) -> Result<Option<ClipboardItem>, ClipboardFailure> {
        self.release(reached.ok_or(ClipboardFailure::NotHolding)?)
            .await;
        let clip = match command {
            ClipboardCommand::Read => Clip::Read,
            ClipboardCommand::Write(content) => {
                Clip::Write(ClipboardItem::receive(content, attached)?)
            }
        };
        self.backend.clip(clip).await
    }

    async fn input(
        &self,
        floor: &mut Floor,
        participant: ParticipantId,
        events: Vec<Event>,
        facts: &Facts,
        now: Instant,
    ) -> Result<(), InputFailure> {
        let displays = facts.displays.as_ref().ok_or(InputFailure::Blocked(
            artisan_api::desktop::shared::Obstacle::DisplayAsleep,
        ))?;
        let outcome = floor.input(participant, events, displays, now)?;
        if !outcome.actions.is_empty() {
            self.backend.act(outcome.actions).await?;
        }
        if outcome.secure_attention {
            self.backend.secure_attention().await?;
        }
        Ok(())
    }

    pub async fn admit_agent(self: &Arc<Self>, name: String, thread: ThreadId) -> Agent<B> {
        let id = self
            .state
            .lock()
            .await
            .floor
            .join(Entrant::Agent { name, thread });
        Agent {
            hub: Arc::clone(self),
            id,
        }
    }
}

pub struct Agent<B: Backend> {
    hub: Arc<Hub<B>>,
    id: ParticipantId,
}

impl<B: Backend> std::fmt::Debug for Agent<B> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Agent")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

impl<B: Backend> Agent<B> {
    pub async fn turn(&self) -> Turn<'_, B> {
        Turn {
            agent: self,
            alone: Some(Arc::clone(&self.hub.agents).lock_owned().await),
        }
    }

    pub async fn look(
        &self,
        watch: Watch,
    ) -> Result<(Facts, Envelope<Viewed>), artisan_api::desktop::shared::CaptureFailure> {
        let viewed = self
            .hub
            .backend
            .view(Envelope::new(View {
                viewer: self.id,
                watch,
                shape: None,
            }))
            .await?;
        Ok((self.hub.facts(), viewed))
    }

    #[must_use]
    pub fn cursor(&self) -> Cursor {
        self.hub.facts().cursor
    }
}

pub struct Turn<'a, B: Backend> {
    agent: &'a Agent<B>,
    alone: Option<OwnedMutexGuard<()>>,
}

impl<B: Backend> std::fmt::Debug for Turn<'_, B> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Turn")
            .field("agent", &self.agent.id)
            .finish_non_exhaustive()
    }
}

impl<B: Backend> Turn<'_, B> {
    pub async fn take_control(&self) -> Result<(), ControlFailure> {
        let (hub, id) = (&self.agent.hub, self.agent.id);
        let until = Instant::now() + HOLD;
        loop {
            let now = Instant::now();
            let facts = hub.facts();
            let mut state = hub.state.lock().await;
            let released = state.floor.show(facts.stage);
            hub.release(released).await;
            let actions = state.floor.control(id, ControlCommand::Request, now)?;
            let holding = state.floor.roster(id, now).holder == Holder::Participant(id);
            hub.release(actions).await;
            drop(state);
            if holding {
                return Ok(());
            }
            if now >= until {
                return Err(ControlFailure::PersonActive);
            }
            tokio::time::sleep(TICK).await;
        }
    }

    pub async fn input(&self, events: Vec<Event>) -> Result<(), InputFailure> {
        let hub = &self.agent.hub;
        let facts = hub.facts();
        let mut state = hub.state.lock().await;
        let released = state.floor.show(facts.stage);
        hub.release(released).await;
        hub.input(
            &mut state.floor,
            self.agent.id,
            events,
            &facts,
            Instant::now(),
        )
        .await
    }

    pub async fn clip(&self, clip: Clip) -> Result<Option<ClipboardItem>, ClipboardFailure> {
        self.agent.hub.backend.clip(clip).await
    }

    pub async fn perform<C: Computer>(
        &self,
        computer: &C,
        task: &C::Task,
        manner: Manner,
    ) -> Result<Done<C::Outcome>, TaskFailure> {
        match (
            self.attempt(computer, task, Ground::Background).await,
            manner,
        ) {
            (Err(TaskFailure::NeedsForeground), Manner::ForegroundIfNeeded) => {
                self.take_control().await.map_err(TaskFailure::Foreground)?;
                self.attempt(computer, task, Ground::Foreground).await
            }
            (result, Manner::ForegroundIfNeeded | Manner::BackgroundOnly) => result,
        }
    }

    async fn attempt<C: Computer>(
        &self,
        computer: &C,
        task: &C::Task,
        ground: Ground,
    ) -> Result<Done<C::Outcome>, TaskFailure> {
        let hub = &self.agent.hub;
        let mut facts = hub.subscribe();
        if !facts.borrow_and_update().stage.open_to_agents() {
            return Err(TaskFailure::NoDesktop);
        }
        let mut holder = hub.state.lock().await.floor.holder();
        let interrupted = async {
            match ground {
                Ground::Background => std::future::pending().await,
                Ground::Foreground => holder
                    .wait_for(|holder| *holder != Some(self.agent.id))
                    .await
                    .map(drop),
            }
        };
        tokio::select! {
            biased;
            closed = interrupted => {
                closed.expect("invariant: the hub outlives its agents");
                Err(TaskFailure::Interrupted)
            }
            closed = facts.wait_for(|facts| !facts.stage.open_to_agents()) => {
                closed.map_err(|error| {
                    tracing::warn!(%error, "the desktop ended during an agent action");
                    TaskFailure::HelperGone
                })?;
                Err(TaskFailure::Interrupted)
            }
            done = computer.perform(task, ground) => done.map(|(effect, outcome)| Done {
                ground,
                effect,
                outcome,
            }),
        }
    }
}

impl<B: Backend> Drop for Turn<'_, B> {
    fn drop(&mut self) {
        let hub = Arc::clone(&self.agent.hub);
        let id = self.agent.id;
        let alone = self.alone.take();
        tokio::spawn(async move {
            let actions = {
                let mut state = hub.state.lock().await;
                state
                    .floor
                    .control(id, ControlCommand::Release, Instant::now())
                    .expect("invariant: anyone can release desktop control")
            };
            hub.release(actions).await;
            drop(alone);
        });
    }
}

impl<B: Backend> Drop for Agent<B> {
    fn drop(&mut self) {
        let hub = Arc::clone(&self.hub);
        let id = self.id;
        tokio::spawn(async move {
            let actions = hub.state.lock().await.floor.leave(id);
            hub.release(actions).await;
            hub.backend.forget(id).await;
        });
    }
}

#[cfg(test)]
#[path = "../../tests/shared/hub.rs"]
mod tests;
