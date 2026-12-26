use super::{
    Admission, Answer, Ask, Backend, Clip, Facts, FromHelper, Incoming, Question, Session, View,
    Viewed,
};
use crate::shared::{clipboard::ClipboardItem, held::Action};
use artisan_api::desktop::shared::{
    CaptureFailure, ClipboardCommand, ClipboardFailure, Cursor, DecodeError, EncodeError,
    EntryFailure, Envelope, Host, InputFailure, Obstacle, ParticipantId, Permission, Setup, Stage,
    Upkeep,
};
use desktop_service::{
    ipc::{
        Access, Attachment, BrokerEvent, BrokerRefusal, BrokerReply, BrokerRequest, ForgeMessage,
        HandshakeError, HelperRole, Lease, PICTURE_LIMIT, ReceiveError, ScreenSession, SendError,
        SessionScene, Withdrawal, greet, open_link, receive, receive_bytes, send, send_bytes,
    },
    platform::{Connector, Stream},
};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};
use tokio::{
    io::{ReadHalf, WriteHalf, split},
    sync::{Notify, mpsc, oneshot, watch},
    time::{Instant, timeout},
};

const RETRY: Duration = Duration::from_secs(2);
const RETRY_AT_MOST: Duration = Duration::from_mins(2);
const HEALTHY: Duration = Duration::from_mins(1);
const ANSWER: Duration = Duration::from_secs(10);
const QUEUE: usize = 64;

#[derive(Debug, thiserror::Error)]
pub enum LinkError {
    #[error("connect to the desktop service")]
    Connect(#[source] Box<dyn std::error::Error + Send + Sync>),
    #[error("greet the desktop service")]
    Greet(#[from] HandshakeError),
    #[error("send to the desktop service")]
    Send(#[from] SendError),
    #[error("receive from the desktop service")]
    Receive(#[from] ReceiveError),
    #[error("the desktop service refused this Forge")]
    Refused(#[from] BrokerRefusal),
    #[error("read a desktop helper message")]
    Decode(#[from] DecodeError),
    #[error("write a desktop helper message")]
    Encode(#[from] EncodeError),
}

type Pending = BTreeMap<u64, oneshot::Sender<Envelope<Answer>>>;

struct Helper {
    lease: Lease,
    questions: mpsc::Sender<Vec<u8>>,
}

#[derive(Default)]
struct Wiring {
    helper: Option<Helper>,
    pending: Pending,
    attention: VecDeque<oneshot::Sender<bool>>,
    next: u64,
    access: Option<Access>,
}

fn admitting(access: Access, stage: Stage) -> Setup {
    match stage {
        Stage::Hidden {
            obstacle:
                Obstacle::Permission(
                    missing @ (Permission::ScreenRecording | Permission::RemoteDesktop),
                ),
            ..
        } => Setup::PermissionsMissing(vec![missing]),
        Stage::Hidden { .. } | Stage::Starting | Stage::NoDisplay | Stage::Showing { .. } => {
            Setup::Ready {
                access: match access {
                    Access::Unattended => artisan_api::desktop::shared::Access::Unattended,
                    Access::AskSomeone => artisan_api::desktop::shared::Access::AskSomeone,
                },
            }
        }
    }
}

struct Shared {
    facts: watch::Sender<Facts>,
    wiring: Mutex<Wiring>,
    broker: mpsc::Sender<BrokerRequest>,
}

pub struct Link {
    shared: Arc<Shared>,
    interest: Interest,
}

#[derive(Clone, Debug, Default)]
pub struct Interest(Arc<Notify>);

impl Interest {
    pub fn show(&self) {
        self.0.notify_one();
    }

    async fn shown(&self) {
        self.0.notified().await;
    }
}

struct Redial {
    pause: Duration,
}

impl Redial {
    const fn new() -> Self {
        Self { pause: RETRY }
    }

    fn lasted(&mut self, connection: Duration) {
        if connection >= HEALTHY {
            self.pause = RETRY;
        }
    }

    async fn wait(&mut self, interest: &Interest) {
        let ended = Instant::now();
        tokio::select! {
            () = tokio::time::sleep(self.pause) => {
                self.pause = self.pause.saturating_mul(2).min(RETRY_AT_MOST);
            }
            () = interest.shown() => {
                tokio::time::sleep_until(ended + RETRY).await;
                self.pause = RETRY;
            }
        }
    }
}

impl std::fmt::Debug for Link {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Link").finish_non_exhaustive()
    }
}

impl Shared {
    fn wiring(&self) -> MutexGuard<'_, Wiring> {
        self.wiring.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn hang_up(&self) {
        let mut wiring = self.wiring();
        wiring.helper = None;
        wiring.pending.clear();
    }

    fn follow(&self, session: &ScreenSession) {
        self.facts.send_modify(|facts| {
            facts.session = match &session.scene {
                SessionScene::SignIn => Session::SignIn,
                SessionScene::Active { account } | SessionScene::Locked { account } => {
                    Session::Account(account.clone())
                }
            };
        });
    }

    fn moving(&self, reason: Withdrawal) {
        let access = self.wiring().access;
        self.facts.send_modify(|facts| {
            facts.session = Session::Moving(reason);
            facts.stage = match reason {
                Withdrawal::AnotherAccount => Stage::Hidden {
                    scene: artisan_api::desktop::shared::Scene::Desktop,
                    obstacle: Obstacle::AnotherAccount,
                },
                Withdrawal::HelperFailed => Stage::Hidden {
                    scene: artisan_api::desktop::shared::Scene::Desktop,
                    obstacle: Obstacle::SystemForbids,
                },
                Withdrawal::SeatChanging | Withdrawal::NoDesktopForAgents => Stage::Starting,
            };
            facts.displays = None;
            facts.cursor = Cursor::Hidden;
            if let Some(access) = access {
                facts.host.setup = admitting(access, facts.stage);
            }
        });
    }

    fn admit(&self, access: Access) {
        self.wiring().access = Some(access);
        self.facts
            .send_modify(|facts| facts.host.setup = admitting(access, facts.stage));
    }

    fn unavailable(&self, setup: Setup) {
        self.wiring().access = None;
        self.facts.send_modify(|facts| facts.host.setup = setup);
    }

    fn hear(&self, incoming: Incoming) {
        let mut answer = None;
        let envelope = incoming.map(|message| match message {
            FromHelper::Answer { id, answer: given } => {
                answer = Some(id);
                Some(given)
            }
            FromHelper::Sight(sight) => {
                let access = self.wiring().access;
                self.facts.send_modify(|facts| {
                    facts.stage = sight.stage;
                    if let Some(access) = access {
                        facts.host.setup = admitting(access, sight.stage);
                    }
                    facts.displays = sight.displays;
                    facts.cursor = sight.cursor;
                    if sight.touched {
                        facts.touched = Some(Instant::now());
                    }
                });
                None
            }
            FromHelper::StoppedAtTheComputer => {
                self.facts.send_modify(|facts| {
                    facts.stops = facts
                        .stops
                        .checked_add(1)
                        .expect("invariant: desktop sharing stops fit in u64");
                });
                None
            }
        });
        let Some(id) = answer else {
            return;
        };
        let waiting = self.wiring().pending.remove(&id);
        let envelope =
            envelope.map(|answer| answer.expect("invariant: the helper message is an answer"));
        if waiting.is_some_and(|waiting| waiting.send(envelope).is_err()) {
            tracing::debug!(id, "a desktop question was abandoned before its answer");
        }
    }
}

async fn write<S: Stream>(mut stream: WriteHalf<S>, mut questions: mpsc::Receiver<Vec<u8>>) {
    while let Some(question) = questions.recv().await {
        if let Err(error) = send_bytes(&mut stream, &question, PICTURE_LIMIT).await {
            tracing::warn!(error = %diagnostics::chain(&error), "send to the desktop helper");
            return;
        }
    }
}

async fn read<S: Stream>(mut stream: ReadHalf<S>, shared: &Shared) -> LinkError {
    loop {
        let bytes = match receive_bytes(&mut stream, PICTURE_LIMIT).await {
            Ok(bytes) => bytes,
            Err(error) => return error.into(),
        };
        match Envelope::<FromHelper>::decode(&bytes) {
            Ok(incoming) => shared.hear(incoming),
            Err(error) => return error.into(),
        }
    }
}

async fn attach<C: Connector>(connector: &C, shared: &Shared, attachment: Attachment) -> LinkError {
    let mut stream = match connector.link(&attachment.endpoint).await {
        Ok(stream) => stream,
        Err(error) => return LinkError::Connect(Box::new(error)),
    };
    if let Err(error) = open_link(&mut stream, &attachment.ticket).await {
        return error.into();
    }
    let (reader, writer) = split(stream);
    let (questions, queue) = mpsc::channel(QUEUE);
    shared.wiring().helper = Some(Helper {
        lease: attachment.lease,
        questions,
    });
    shared.follow(&attachment.session);
    tokio::select! {
        error = read(reader, shared) => error,
        () = write(writer, queue) => ReceiveError::Closed.into(),
    }
}

async fn broker_messages<S: Stream>(
    mut stream: ReadHalf<S>,
    messages: mpsc::Sender<ForgeMessage>,
) -> LinkError {
    loop {
        match receive(&mut stream).await {
            Ok(message) => {
                if messages.send(message).await.is_err() {
                    return ReceiveError::Closed.into();
                }
            }
            Err(error) => return error.into(),
        }
    }
}

async fn attend<C: Connector>(
    connector: &C,
    shared: &Shared,
    requests: &mut mpsc::Receiver<BrokerRequest>,
) -> LinkError {
    let mut stream = match connector.connect().await {
        Ok(stream) => stream,
        Err(error) => return LinkError::Connect(Box::new(error)),
    };
    let met = match greet(&mut stream).await {
        Ok(met) => met,
        Err(error) => return error.into(),
    };
    shared.facts.send_modify(|facts| {
        facts.host.upkeep = if met.same_release() {
            Upkeep::Current
        } else {
            Upkeep::UpdateLater
        };
    });
    let role = HelperRole::Screen;
    if let Err(error) = send(&mut stream, &BrokerRequest::Attach { role }).await {
        return error.into();
    }
    let (reader, mut writer) = split(stream);
    let (heard, mut messages) = mpsc::channel(QUEUE);
    let reading = broker_messages(reader, heard);
    tokio::pin!(reading);
    let mut current: Option<Attachment> = None;
    loop {
        let attachment = current.take();
        let serving = async {
            match attachment {
                Some(attachment) => attach(connector, shared, attachment).await,
                None => std::future::pending().await,
            }
        };
        tokio::pin!(serving);
        current = loop {
            tokio::select! {
                error = &mut reading => return error,
                error = &mut serving => {
                    tracing::info!(error = %diagnostics::chain(&error), "the desktop helper connection ended");
                    shared.hang_up();
                    break None;
                }
                Some(request) = requests.recv() => {
                    if let Err(error) = send(&mut writer, &request).await {
                        return error.into();
                    }
                }
                Some(message) = messages.recv() => match message {
                    ForgeMessage::Event(BrokerEvent::Attached(attachment)) => break Some(attachment),
                    ForgeMessage::Event(BrokerEvent::Withdrawn { reason, .. }) => {
                        shared.hang_up();
                        shared.moving(reason);
                        break None;
                    }
                    ForgeMessage::Event(BrokerEvent::SessionChanged(session)) => {
                        shared.follow(&session);
                    }
                    ForgeMessage::Event(BrokerEvent::Access(access)) => {
                        shared.admit(access);
                    }
                    ForgeMessage::Reply(BrokerReply::Leased(_)) => {}
                    ForgeMessage::Reply(BrokerReply::Done) => {
                        answer_attention(shared, true);
                    }
                    ForgeMessage::Reply(BrokerReply::Refused(
                        refusal @ (BrokerRefusal::NotOwner | BrokerRefusal::UnrecognizedForge),
                    )) => return refusal.into(),
                    ForgeMessage::Reply(BrokerReply::Refused(refusal)) => {
                        tracing::warn!(error = %diagnostics::chain(&refusal), "the desktop service refused a request");
                        answer_attention(shared, false);
                    }
                },
            }
        };
    }
}

fn answer_attention(shared: &Shared, sent: bool) {
    let waiting = shared.wiring().attention.pop_front();
    if waiting.is_some_and(|waiting| waiting.send(sent).is_err()) {
        tracing::debug!("a secure attention request was abandoned");
    }
}

impl Link {
    pub fn start(connector: impl Connector, host: Host) -> Self {
        let (facts, _) = watch::channel(Facts {
            host,
            session: Session::Moving(Withdrawal::SeatChanging),
            stage: Stage::Starting,
            displays: None,
            cursor: Cursor::Hidden,
            touched: None,
            stops: 0,
        });
        let (broker, mut requests) = mpsc::channel(QUEUE);
        let shared = Arc::new(Shared {
            facts,
            wiring: Mutex::default(),
            broker,
        });
        let weak = Arc::downgrade(&shared);
        let interest = Interest::default();
        let noticed = interest.clone();
        tokio::spawn(async move {
            let mut redial = Redial::new();
            while let Some(shared) = weak.upgrade() {
                let began = Instant::now();
                let error = attend(&connector, &shared, &mut requests).await;
                redial.lasted(began.elapsed());
                tracing::info!(error = %diagnostics::chain(&error), "the desktop service connection ended");
                shared.hang_up();
                shared.wiring().attention.clear();
                shared.unavailable(match error {
                    LinkError::Greet(HandshakeError::Version { .. })
                    | LinkError::Refused(BrokerRefusal::UnrecognizedForge) => {
                        Setup::ServiceOutdated
                    }
                    LinkError::Connect(_)
                    | LinkError::Greet(_)
                    | LinkError::Send(_)
                    | LinkError::Receive(_)
                    | LinkError::Refused(_)
                    | LinkError::Decode(_)
                    | LinkError::Encode(_) => Setup::ServiceMissing,
                });
                shared.moving(Withdrawal::SeatChanging);
                drop(shared);
                redial.wait(&noticed).await;
            }
        });
        Self { shared, interest }
    }

    #[must_use]
    pub fn interest(&self) -> Interest {
        self.interest.clone()
    }

    async fn question(
        &self,
        ask: Envelope<Ask>,
        patience: Option<Duration>,
    ) -> Option<Envelope<Answer>> {
        let (answer, waiting) = oneshot::channel();
        let asked = {
            let mut wiring = self.shared.wiring();
            let questions = wiring.helper.as_ref()?.questions.clone();
            let id = wiring.next;
            wiring.next = id
                .checked_add(1)
                .expect("invariant: desktop questions fit in u64");
            wiring.pending.insert(id, answer);
            drop(wiring);
            Asked {
                shared: &self.shared,
                id,
                questions,
            }
        };
        let id = asked.id;
        let question = match ask.map(|ask| Question { id, ask }).encode() {
            Ok(question) => question,
            Err(error) => {
                tracing::warn!(id, error = %diagnostics::chain(&error), "write a desktop question");
                return None;
            }
        };
        if let Err(error) = asked.questions.send(question).await {
            tracing::debug!(id, %error, "the desktop helper left before a question");
            return None;
        }
        let heard = match patience {
            Some(patience) => match timeout(patience, waiting).await {
                Ok(heard) => heard,
                Err(error) => {
                    tracing::warn!(id, %error, "the desktop helper did not answer");
                    return None;
                }
            },
            None => waiting.await,
        };
        match heard {
            Ok(answer) => Some(answer),
            Err(error) => {
                tracing::debug!(id, %error, "the desktop helper left before answering");
                None
            }
        }
    }
}

struct Asked<'a> {
    shared: &'a Shared,
    id: u64,
    questions: mpsc::Sender<Vec<u8>>,
}

impl Drop for Asked<'_> {
    fn drop(&mut self) {
        if self.shared.wiring().pending.remove(&self.id).is_none() {
            return;
        }
        let withdraw = Envelope::new(Question {
            id: self.id,
            ask: Ask::Withdraw { question: self.id },
        })
        .encode()
        .expect("invariant: a withdrawn desktop question serializes");
        if let Err(error) = self.questions.try_send(withdraw) {
            tracing::debug!(id = self.id, %error, "withdraw a desktop question");
        }
    }
}

impl Backend for Link {
    fn facts(&self) -> watch::Receiver<Facts> {
        self.shared.facts.subscribe()
    }

    async fn act(&self, actions: Vec<Action>) -> Result<(), InputFailure> {
        match self
            .question(Envelope::new(Ask::Act(actions)), Some(ANSWER))
            .await
            .map(|answer| answer.message)
        {
            Some(Answer::Acted(result)) => result,
            Some(
                Answer::Clipped(_) | Answer::Viewed(_) | Answer::Admitted(_) | Answer::Forgotten,
            )
            | None => Err(InputFailure::Failed),
        }
    }

    async fn secure_attention(&self) -> Result<(), InputFailure> {
        let lease = self
            .shared
            .wiring()
            .helper
            .as_ref()
            .map(|helper| helper.lease)
            .ok_or(InputFailure::Failed)?;
        let request = self
            .shared
            .broker
            .reserve()
            .await
            .expect("invariant: the desktop link keeps its request queue open");
        let (sent, waiting) = oneshot::channel();
        self.shared.wiring().attention.push_back(sent);
        request.send(BrokerRequest::SecureAttention { lease });
        match timeout(ANSWER, waiting).await {
            Ok(Ok(true)) => Ok(()),
            Ok(Ok(false)) => Err(InputFailure::Unsupported),
            Ok(Err(error)) => {
                tracing::debug!(%lease, %error, "the desktop service left before secure attention");
                Err(InputFailure::Failed)
            }
            Err(error) => {
                tracing::warn!(%lease, %error, "the desktop service did not answer secure attention");
                Err(InputFailure::Failed)
            }
        }
    }

    async fn clip(&self, clip: Clip) -> Result<Option<ClipboardItem>, ClipboardFailure> {
        let ask = Envelope::build(|attach| {
            Ask::Clip(match clip {
                Clip::Read => ClipboardCommand::Read,
                Clip::Write(item) => ClipboardCommand::Write(item.send(attach)),
            })
        });
        let mut content = None;
        let answer = self
            .question(ask, Some(ANSWER))
            .await
            .ok_or(ClipboardFailure::Failed)?
            .map(|answer| content = Some(answer));
        match content {
            Some(Answer::Clipped(result)) => result?
                .map(|content| ClipboardItem::receive(content, &answer))
                .transpose(),
            Some(
                Answer::Acted(_) | Answer::Viewed(_) | Answer::Admitted(_) | Answer::Forgotten,
            )
            | None => Err(ClipboardFailure::Failed),
        }
    }

    async fn view(&self, view: Envelope<View>) -> Result<Envelope<Viewed>, CaptureFailure> {
        let answer = self
            .question(view.map(Ask::View), Some(ANSWER))
            .await
            .ok_or(CaptureFailure::Failed)?;
        let mut failure = None;
        let viewed = answer.map(|answer| match answer {
            Answer::Viewed(Ok(viewed)) => viewed,
            Answer::Viewed(Err(reason)) => {
                failure = Some(reason);
                Viewed::default()
            }
            Answer::Acted(_) | Answer::Clipped(_) | Answer::Admitted(_) | Answer::Forgotten => {
                failure = Some(CaptureFailure::Failed);
                Viewed::default()
            }
        });
        failure.map_or(Ok(viewed), Err)
    }

    async fn ask(&self, name: String) -> Result<Admission, EntryFailure> {
        match self
            .question(Envelope::new(Ask::Admit { name }), None)
            .await
            .map(|answer| answer.message)
        {
            Some(Answer::Admitted(Ok(true))) => Ok(Admission::Approved),
            Some(Answer::Admitted(Ok(false))) => Ok(Admission::Declined),
            Some(Answer::Admitted(Err(failure))) => Err(failure),
            Some(Answer::Acted(_) | Answer::Clipped(_) | Answer::Viewed(_) | Answer::Forgotten)
            | None => Err(EntryFailure::HelperFailed),
        }
    }

    async fn forget(&self, viewer: ParticipantId) {
        if self
            .question(Envelope::new(Ask::Forget { viewer }), Some(ANSWER))
            .await
            .is_none()
        {
            tracing::debug!(%viewer, "the desktop helper left before forgetting a viewer");
        }
    }
}
