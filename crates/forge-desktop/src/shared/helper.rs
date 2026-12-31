use super::{
    agent::{self, AgentError},
    clipboard::ClipboardItem,
    held::Action,
    link::{Answer, Ask, Clip, FromHelper, HelperSight, Question, View, Viewed},
    platform::{
        Capture, Clipboard, Consent, Decision, Desktop, HelperContext, Image, Input, Observer,
        Parts, Pointer, Shape, Sight, Video,
    },
};
use crate::frame::{CaptureError, Encoder};
use artisan_api::desktop::shared::{
    Blob, ButtonChange, CaptureFailure, ClipboardCommand, ClipboardContent, ClipboardFailure,
    Content, CopyRows, Cursor, CursorShape, DecodeError, DisplayId, Displays, EncodeError,
    EntryFailure, Envelope, Extent, InputFailure, KeyChange, Notice, ParticipantId, Phase, Picture,
    PictureId, Tile, VideoCodec, Watch,
};
use desktop_service::{
    ipc::{
        Account, HandshakeError, HelperOrder, HelperReport, HelperRole, Lease, PICTURE_LIMIT,
        Program, ReceiveError, ScreenSession, SendError, Ticket, accept_link, greet, receive,
        receive_bytes, send, send_bytes,
    },
    platform::{Connector, Listener, Platform},
};
use std::{collections::BTreeMap, num::NonZeroU32, sync::Arc, time::Duration};
use tokio::{
    io::split,
    sync::{Mutex, mpsc, oneshot, watch},
    task::{AbortHandle, JoinSet},
    time::Instant,
};

const QUEUE: usize = 64;
const VIEW_WAIT: Duration = Duration::from_millis(500);
const FRAME: Duration = Duration::from_millis(8);
const FORGE_WAIT: Duration = Duration::from_secs(20);

#[derive(Debug, thiserror::Error)]
pub enum HelperError {
    #[error("connect to the desktop service")]
    Connect(#[source] Box<dyn std::error::Error + Send + Sync>),
    #[error("greet the desktop service or Forge")]
    Greet(#[from] HandshakeError),
    #[error("receive from the desktop service")]
    Receive(#[from] ReceiveError),
    #[error("report to the desktop service")]
    Send(#[from] SendError),
    #[error("the desktop service did not say which session to share")]
    Order,
    #[error("listen for Forge")]
    Listen(#[source] Box<dyn std::error::Error + Send + Sync>),
    #[error("Forge did not connect to the desktop helper in time")]
    ForgeMissing(#[source] tokio::time::error::Elapsed),
    #[error("open the desktop")]
    Desktop(#[from] EntryFailure),
    #[error("read a message from Forge")]
    Decode(#[from] DecodeError),
    #[error("let an agent use the desktop")]
    Agent(#[from] AgentError),
}

#[derive(Default)]
struct Pressed(Vec<Action>);

impl Pressed {
    fn note(&mut self, action: &Action) {
        let up = match action {
            Action::Key { key, .. } => Action::Key {
                key: *key,
                change: KeyChange::Up,
            },
            Action::Button { at, button, .. } => Action::Button {
                at: *at,
                button: *button,
                change: ButtonChange::Up,
            },
            Action::Touch { contact, at, .. } => Action::Touch {
                contact: *contact,
                at: *at,
                phase: Phase::Cancel,
            },
            Action::Pen { at, pen, .. } => Action::Pen {
                at: *at,
                phase: Phase::Cancel,
                pen: *pen,
            },
            Action::Text(_)
            | Action::Move { .. }
            | Action::MoveBy { .. }
            | Action::Wheel { .. } => {
                return;
            }
        };
        self.0.retain(|held| !same(held, &up));
        let down = match action {
            Action::Key { change, .. } => *change != KeyChange::Up,
            Action::Button { change, .. } => *change != ButtonChange::Up,
            Action::Touch { phase, .. } | Action::Pen { phase, .. } => {
                matches!(phase, Phase::Hover | Phase::Down | Phase::Move)
            }
            Action::Text(_)
            | Action::Move { .. }
            | Action::MoveBy { .. }
            | Action::Wheel { .. } => false,
        };
        if down {
            self.0.push(up);
        }
    }
}

fn same(held: &Action, up: &Action) -> bool {
    match (held, up) {
        (Action::Key { key: a, .. }, Action::Key { key: b, .. }) => a == b,
        (Action::Button { button: a, .. }, Action::Button { button: b, .. }) => a == b,
        (Action::Touch { contact: a, .. }, Action::Touch { contact: b, .. }) => a == b,
        (Action::Pen { .. }, Action::Pen { .. }) => true,
        (
            Action::Key { .. }
            | Action::Button { .. }
            | Action::Touch { .. }
            | Action::Pen { .. }
            | Action::Text(_)
            | Action::Move { .. }
            | Action::MoveBy { .. }
            | Action::Wheel { .. },
            _,
        ) => false,
    }
}

type Outgoing = mpsc::Sender<Envelope<FromHelper>>;

async fn answer(outgoing: &Outgoing, id: u64, answer: Envelope<Answer>) {
    let message = answer.map(|answer| FromHelper::Answer { id, answer });
    if outgoing.send(message).await.is_err() {
        tracing::debug!(id, "Forge left before a desktop answer");
    }
}

async fn control<I: Input>(
    mut input: I,
    mut batches: mpsc::Receiver<(u64, Vec<Action>)>,
    displays: watch::Receiver<Option<Displays>>,
    outgoing: Outgoing,
) {
    let mut pressed = Pressed::default();
    while let Some((id, actions)) = batches.recv().await {
        let known = displays.borrow().clone();
        let mut result = Ok(());
        for action in actions {
            let Some(displays) = &known else {
                result = Err(InputFailure::Failed);
                break;
            };
            pressed.note(&action);
            if let Err(failure) = input.apply(action, displays).await {
                result = Err(failure);
            }
        }
        answer(&outgoing, id, Envelope::new(Answer::Acted(result))).await;
    }
    let known = displays.borrow().clone();
    if let Some(displays) = known {
        for action in pressed.0.into_iter().rev() {
            if let Err(failure) = input.apply(action, &displays).await {
                tracing::warn!(error = %diagnostics::chain(&failure), "release desktop input");
            }
        }
    }
}

type ConsentQuestion = (String, oneshot::Sender<Result<Decision, EntryFailure>>);

async fn consent<C: Consent>(
    mut consent: C,
    mut questions: mpsc::Receiver<ConsentQuestion>,
    mut viewers: watch::Receiver<usize>,
    outgoing: Outgoing,
) {
    loop {
        tokio::select! {
            question = questions.recv() => {
                let Some((name, mut reply)) = question else { return };
                let decision = tokio::select! {
                    decision = consent.ask(&name) => decision,
                    () = reply.closed() => continue,
                };
                if reply.send(decision).is_err() {
                    tracing::debug!("the viewer left before the prompt was answered");
                }
            }
            changed = viewers.changed() => {
                if changed.is_err() { return }
                let count = *viewers.borrow_and_update();
                consent.show_sharing(count).await;
            }
            () = consent.stopped() => {
                if outgoing.send(Envelope::new(FromHelper::StoppedAtTheComputer)).await.is_err() {
                    return;
                }
            }
        }
    }
}

async fn observe<O: Observer>(
    mut observer: O,
    displays: watch::Sender<Option<Displays>>,
    shape: watch::Sender<Option<Arc<Shape>>>,
    outgoing: Outgoing,
) {
    loop {
        let Sight {
            stage,
            displays: seen,
            pointer,
            touched,
        } = match observer.next().await {
            Ok(sight) => sight,
            Err(failure) => {
                tracing::warn!(error = %diagnostics::chain(&failure), "observe the desktop");
                return;
            }
        };
        displays.send_replace(seen.clone());
        let cursor = match pointer {
            Pointer::Hidden => Cursor::Hidden,
            Pointer::Shown { at, shape: image } => {
                let id = image.id;
                shape.send_replace(Some(image));
                Cursor::Shown { at, shape: id }
            }
        };
        let sight = FromHelper::Sight(HelperSight {
            stage,
            displays: seen,
            cursor,
            touched,
        });
        if outgoing.send(Envelope::new(sight)).await.is_err() {
            return;
        }
    }
}

enum Painter<V> {
    Tiles(Encoder),
    Video { codec: VideoCodec, encoder: V },
}

struct Canvas<V> {
    display: DisplayId,
    painter: Painter<V>,
    last: Option<(PictureId, Image)>,
    link_free: Instant,
}

enum Painted {
    Nothing,
    Tiles(crate::frame::Patch),
    Video {
        codec: VideoCodec,
        after: Option<PictureId>,
        bytes: Vec<u8>,
    },
}

impl Painted {
    fn size(&self) -> usize {
        match self {
            Self::Nothing => 0,
            Self::Tiles(patch) => patch.tiles.iter().map(|tile| tile.bytes.len()).sum(),
            Self::Video { bytes, .. } => bytes.len(),
        }
    }
}

fn sending_time(bytes: usize, mbps: NonZeroU32) -> Duration {
    Duration::from_micros(bytes as u64 * 8 / u64::from(mbps.get()))
}

struct Painting {
    id: PictureId,
    display: DisplayId,
    extent: Extent,
    painted: Painted,
}

impl Painting {
    fn attach(self, attach: &mut dyn FnMut(Vec<u8>) -> Blob) -> Option<Picture> {
        let content = match self.painted {
            Painted::Nothing => return None,
            Painted::Tiles(patch) => Content::Tiles {
                copies: patch
                    .copies
                    .into_iter()
                    .map(|copy| CopyRows {
                        x: copy.x,
                        y: copy.y,
                        source: copy.source,
                        width: copy.width,
                        height: copy.height,
                    })
                    .collect(),
                tiles: patch
                    .tiles
                    .into_iter()
                    .map(|tile| Tile {
                        x: tile.x,
                        y: tile.y,
                        codec: tile.codec,
                        bytes: attach(tile.bytes),
                    })
                    .collect(),
            },
            Painted::Video {
                codec,
                after: None,
                bytes,
            } => Content::KeyFrame {
                codec,
                bytes: attach(bytes),
            },
            Painted::Video {
                codec,
                after: Some(after),
                bytes,
            } => Content::DeltaFrame {
                codec,
                after,
                bytes: attach(bytes),
            },
        };
        Some(Picture {
            id: self.id,
            display: self.display,
            extent: self.extent,
            content,
        })
    }
}

type Slot<T> = Arc<Mutex<Option<T>>>;

struct Viewers<T> {
    canvases: BTreeMap<ParticipantId, Slot<T>>,
    count: watch::Sender<usize>,
}

impl<T> Viewers<T> {
    fn reserve(&mut self, viewer: ParticipantId) -> Slot<T> {
        let slot = self.canvases.entry(viewer).or_insert_with(|| {
            self.count.send_modify(|count| *count += 1);
            Slot::default()
        });
        Arc::clone(slot)
    }

    fn forget(&mut self, viewer: ParticipantId) {
        if self.canvases.remove(&viewer).is_some() {
            self.count.send_replace(self.canvases.len());
        }
    }
}

struct Studio<D: Desktop> {
    capture: Mutex<D::Capture>,
    clipboard: Mutex<D::Clipboard>,
    pictures: std::sync::atomic::AtomicU64,
    shape: watch::Receiver<Option<Arc<Shape>>>,
}

fn paint<V: Video>(
    canvas: &mut Canvas<V>,
    image: &Image,
    quality: artisan_api::desktop::Quality,
    mbps: Option<u32>,
) -> Result<Painted, CaptureFailure> {
    let failed = |error: &CaptureError| {
        tracing::warn!(error = %diagnostics::chain(error), "encode the desktop");
        CaptureFailure::Failed
    };
    match &mut canvas.painter {
        Painter::Tiles(encoder) => {
            let patch = encoder
                .patch(Arc::clone(&image.0), quality, mbps)
                .map_err(|error| failed(&error))?;
            Ok(if patch.is_empty() {
                Painted::Nothing
            } else {
                Painted::Tiles(patch)
            })
        }
        Painter::Video { codec, encoder } => {
            if canvas
                .last
                .as_ref()
                .is_some_and(|(_, last)| Arc::ptr_eq(&last.0, &image.0))
            {
                return Ok(Painted::Nothing);
            }
            let after = canvas.last.as_ref().map(|(id, _)| *id);
            match encoder.encode(*codec, image, after.is_none(), mbps) {
                Ok(bytes) => Ok(Painted::Video {
                    codec: *codec,
                    after,
                    bytes,
                }),
                Err(error) => {
                    tracing::warn!(%error, "send pictures instead of video");
                    canvas.painter = Painter::Tiles(Encoder::default());
                    paint(canvas, image, quality, mbps)
                }
            }
        }
    }
}

async fn next_frame(arrivals: Option<watch::Receiver<u64>>, until: Instant) {
    let Some(mut arrivals) = arrivals else {
        tokio::time::sleep(FRAME).await;
        return;
    };
    match tokio::time::timeout_at(until, arrivals.changed()).await {
        Ok(Ok(())) => {}
        Ok(Err(closed)) => {
            tracing::debug!(error = %closed, "the captured display closed");
            tokio::time::sleep(FRAME).await;
        }
        Err(elapsed) => tracing::trace!(%elapsed, "the display stayed still"),
    }
}

impl<D: Desktop> Studio<D> {
    async fn picture(
        &self,
        slot: Option<Slot<Canvas<D::Video>>>,
        watch: Watch,
    ) -> Result<Option<Painting>, CaptureFailure> {
        let Watch::Display {
            display,
            quality,
            mbps,
            codecs,
            shown,
        } = watch
        else {
            return Ok(None);
        };
        let until = Instant::now() + VIEW_WAIT;
        let mut reserved = slot
            .expect("invariant: every display request reserves its viewer before dispatch")
            .lock_owned()
            .await;
        let mut canvas = reserved
            .take()
            .filter(|canvas| {
                canvas.display == display && canvas.last.as_ref().map(|(id, _)| *id) == shown
            })
            .unwrap_or_else(|| {
                let encoder = D::video();
                Canvas {
                    display,
                    painter: match codecs.first_of(encoder.codecs()) {
                        Some(codec) => Painter::Video { codec, encoder },
                        None => Painter::Tiles(Encoder::default()),
                    },
                    last: None,
                    link_free: Instant::now(),
                }
            });
        let result = loop {
            if canvas.link_free > until {
                tokio::time::sleep_until(until).await;
                break Ok(None);
            }
            tokio::time::sleep_until(canvas.link_free).await;
            let begun = Instant::now();
            let (arrivals, grabbed) = {
                let mut capture = self.capture.lock().await;
                (capture.arrivals(display), capture.grab(display).await)
            };
            let image = match grabbed {
                Ok(image) => image,
                Err(failure) => break Err(failure),
            };
            let copy = image.clone();
            let (back, painted) = tokio::task::spawn_blocking(move || {
                let painted = paint(&mut canvas, &copy, quality, mbps.map(NonZeroU32::get));
                (canvas, painted)
            })
            .await
            .expect("invariant: encoding the desktop does not panic");
            canvas = back;
            match painted {
                Err(failure) => break Err(failure),
                Ok(Painted::Nothing) if Instant::now() < until => {
                    next_frame(arrivals, until).await;
                }
                Ok(Painted::Nothing) => break Ok(None),
                Ok(painted) => {
                    let id = PictureId::new(
                        self.pictures
                            .fetch_add(1, std::sync::atomic::Ordering::Relaxed),
                    );
                    let (width, height) = image.0.size().dimensions();
                    canvas.last = Some((id, image));
                    canvas.link_free =
                        mbps.map_or(begun, |mbps| begun + sending_time(painted.size(), mbps));
                    break Ok(Some(Painting {
                        id,
                        display,
                        extent: Extent { width, height },
                        painted,
                    }));
                }
            }
        };
        *reserved = Some(canvas);
        result
    }

    async fn clip(&self, clip: Clip) -> Result<Option<ClipboardItem>, ClipboardFailure> {
        let mut clipboard = self.clipboard.lock().await;
        match clip {
            Clip::Read => clipboard.read().await.map(Some),
            Clip::Write(item) => clipboard.write(item).await.map(|()| None),
        }
    }

    async fn view(&self, view: View, slot: Option<Slot<Canvas<D::Video>>>) -> Envelope<Answer> {
        let mut notices = Vec::new();
        let picture = match self.picture(slot, view.watch).await {
            Ok(picture) => picture,
            Err(failure) => {
                notices.push(Notice::Capture(failure));
                None
            }
        };
        let shape = self
            .shape
            .borrow()
            .clone()
            .filter(|shape| Some(shape.id) != view.shape);
        Envelope::build(|attach| {
            let picture = picture.and_then(|painting| painting.attach(attach));
            let shape = shape.map(|shape| CursorShape {
                id: shape.id,
                extent: shape.extent,
                hotspot: shape.hotspot,
                png: attach(shape.png.clone()),
            });
            Answer::Viewed(Ok(Viewed {
                picture,
                shape,
                notices,
            }))
        })
    }
}

#[cfg(test)]
#[path = "../../tests/shared/helper.rs"]
mod tests;

async fn serve<D: Desktop>(
    mut reader: impl tokio::io::AsyncRead + Unpin + Send,
    studio: Arc<Studio<D>>,
    mut viewers: Viewers<Canvas<D::Video>>,
    acts: mpsc::Sender<(u64, Vec<Action>)>,
    prompts: mpsc::Sender<ConsentQuestion>,
    outgoing: Outgoing,
) -> HelperError {
    let mut views = JoinSet::new();
    let mut asking: BTreeMap<u64, AbortHandle> = BTreeMap::new();
    loop {
        while let Some(finished) = views.try_join_next() {
            if let Err(error) = finished {
                assert!(
                    error.is_cancelled(),
                    "invariant: showing the desktop does not panic: {error}"
                );
            }
        }
        asking.retain(|_, prompt| !prompt.is_finished());
        let bytes = match receive_bytes(&mut reader, PICTURE_LIMIT).await {
            Ok(bytes) => bytes,
            Err(error) => return error.into(),
        };
        let question = match Envelope::<Question>::decode(&bytes) {
            Ok(question) => question,
            Err(error) => return error.into(),
        };
        let id = question.message.id;
        match question.message.ask.clone() {
            Ask::Act(actions) => {
                if acts.send((id, actions)).await.is_err() {
                    return ReceiveError::Closed.into();
                }
            }
            Ask::Clip(command) => {
                let clip = match command {
                    ClipboardCommand::Read => Ok(Clip::Read),
                    ClipboardCommand::Write(content) => {
                        ClipboardItem::receive(content, &question).map(Clip::Write)
                    }
                };
                let (studio, outgoing) = (Arc::clone(&studio), outgoing.clone());
                views.spawn(async move {
                    let item = match clip {
                        Ok(clip) => studio.clip(clip).await,
                        Err(failure) => Err(failure),
                    };
                    let clipped = Envelope::build(|attach| {
                        Answer::Clipped(item.map(|item| item.map(|item| item.send(attach))))
                    });
                    answer(&outgoing, id, clipped).await;
                });
            }
            Ask::View(view) => {
                let slot = matches!(view.watch, Watch::Display { .. })
                    .then(|| viewers.reserve(view.viewer));
                let (studio, outgoing) = (Arc::clone(&studio), outgoing.clone());
                views.spawn(async move {
                    let viewed = studio.view(view, slot).await;
                    answer(&outgoing, id, viewed).await;
                });
            }
            Ask::Admit { name } => {
                let (reply, decided) = oneshot::channel();
                if prompts.send((name, reply)).await.is_err() {
                    return ReceiveError::Closed.into();
                }
                let outgoing = outgoing.clone();
                let prompt = views.spawn(async move {
                    let decision = decided.await.unwrap_or_else(|error| {
                        tracing::warn!(%error, "the desktop prompt ended without an answer");
                        Err(EntryFailure::HelperFailed)
                    });
                    let admitted = decision.map(|decision| decision == Decision::Allow);
                    answer(&outgoing, id, Envelope::new(Answer::Admitted(admitted))).await;
                });
                asking.insert(id, prompt);
            }
            Ask::Withdraw { question } => {
                if let Some(prompt) = asking.remove(&question) {
                    prompt.abort();
                }
            }
            Ask::Forget { viewer } => {
                viewers.forget(viewer);
                answer(&outgoing, id, Envelope::new(Answer::Forgotten)).await;
            }
        }
    }
}

async fn forge_stream<L: Listener>(
    listener: &mut L,
    forge: &Account,
    ticket: &Ticket,
) -> Result<L::Stream, HelperError> {
    loop {
        let (mut stream, peer) = listener
            .accept()
            .await
            .map_err(|error| HelperError::Listen(Box::new(error)))?;
        if peer.program != Program::Forge || peer.account != *forge {
            tracing::warn!(
                process = peer.process,
                "refuse a desktop connection that is not Forge"
            );
            continue;
        }
        match accept_link(&mut stream, ticket).await {
            Ok(()) => return Ok(stream),
            Err(error) => {
                tracing::warn!(process = peer.process, error = %diagnostics::chain(&error), "refuse a desktop connection");
            }
        }
    }
}

async fn write(
    mut stream: impl tokio::io::AsyncWrite + Unpin + Send,
    mut messages: mpsc::Receiver<Envelope<FromHelper>>,
) -> HelperError {
    while let Some(message) = messages.recv().await {
        let mut encoded = message.encode();
        if matches!(encoded, Err(EncodeError::MessageLength { .. }))
            && let FromHelper::Answer {
                id,
                answer: Answer::Clipped(Ok(Some(ClipboardContent::Text(_)))),
            } = message.message
        {
            encoded = Envelope::new(FromHelper::Answer {
                id,
                answer: Answer::Clipped(Err(ClipboardFailure::TooLarge)),
            })
            .encode();
        }
        match encoded {
            Ok(bytes) => {
                if let Err(error) = send_bytes(&mut stream, &bytes, PICTURE_LIMIT).await {
                    return HelperError::Send(error);
                }
            }
            Err(error) => {
                tracing::warn!(error = %diagnostics::chain(&error), "write a desktop answer");
            }
        }
    }
    ReceiveError::Closed.into()
}

async fn share_with_agents<P: Platform>(
    mut broker: impl tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send,
    lease: Lease,
    session: &ScreenSession,
    forge: &Account,
    ticket: &Ticket,
) -> Result<(), HelperError> {
    agent::open(session)?;
    let program = agent::program()?;
    let (endpoint, mut listener) =
        P::helper_listener(forge).map_err(|error| HelperError::Listen(Box::new(error)))?;
    send(&mut broker, &HelperReport::Ready { lease, endpoint }).await?;
    let stream = tokio::time::timeout(FORGE_WAIT, forge_stream(&mut listener, forge, ticket))
        .await
        .map_err(HelperError::ForgeMissing)??;
    let orders = async {
        loop {
            match receive(&mut broker).await? {
                HelperOrder::Serve { .. } => return Err(HelperError::Order),
                HelperOrder::SessionChanged(session) => agent::open(&session)?,
                HelperOrder::Stop => return Ok(()),
            }
        }
    };
    tokio::select! {
        ended = orders => ended,
        ended = agent::serve(stream, program) => Ok(ended?),
    }
}

pub async fn run<P: Platform, D: Desktop>() -> Result<(), HelperError> {
    let mut broker = P::connector()
        .connect()
        .await
        .map_err(|error| HelperError::Connect(Box::new(error)))?;
    greet(&mut broker).await?;
    let HelperOrder::Serve {
        lease,
        role,
        session,
        forge,
        ticket,
        devices,
    } = receive(&mut broker).await?
    else {
        return Err(HelperError::Order);
    };
    if role == HelperRole::Agent {
        return share_with_agents::<P>(broker, lease, &session, &forge, &ticket).await;
    }
    let (endpoint, mut listener) =
        P::helper_listener(&forge).map_err(|error| HelperError::Listen(Box::new(error)))?;
    let (sessions, session) = watch::channel(session);
    let parts = D::open(&HelperContext {
        role,
        session,
        forge: forge.clone(),
        devices,
    })
    .await?;
    send(&mut broker, &HelperReport::Ready { lease, endpoint }).await?;
    let stream = tokio::time::timeout(FORGE_WAIT, forge_stream(&mut listener, &forge, &ticket))
        .await
        .map_err(HelperError::ForgeMissing)??;
    let (reader, writer) = split(stream);
    let (outgoing, messages) = mpsc::channel::<Envelope<FromHelper>>(QUEUE);
    let (displays, seen_displays) = watch::channel(None);
    let (shape, seen_shape) = watch::channel(None);
    let (viewers, seen_viewers) = watch::channel(0);
    let (acts, batches) = mpsc::channel(QUEUE);
    let (prompts, questions) = mpsc::channel(QUEUE);
    let Parts {
        observer,
        capture,
        input,
        clipboard,
        consent: asking,
    } = parts;
    let studio = Arc::new(Studio::<D> {
        capture: Mutex::new(capture),
        clipboard: Mutex::new(clipboard),
        pictures: std::sync::atomic::AtomicU64::new(1),
        shape: seen_shape,
    });
    let viewers = Viewers {
        canvases: BTreeMap::new(),
        count: viewers,
    };
    let input = tokio::spawn(control(input, batches, seen_displays, outgoing.clone()));
    let orders = async {
        loop {
            match receive(&mut broker).await? {
                HelperOrder::Serve { .. } => return Err(HelperError::Order),
                HelperOrder::SessionChanged(session) => {
                    sessions.send_replace(session);
                }
                HelperOrder::Stop => return Ok(()),
            }
        }
    };
    let ended = tokio::select! {
        ended = orders => ended,
        error = serve(reader, studio, viewers, acts, prompts, outgoing.clone()) => Err(error),
        error = write(writer, messages) => Err(error),
        () = observe(observer, displays, shape, outgoing.clone()) => Err(EntryFailure::HelperFailed.into()),
        () = consent(asking, questions, seen_viewers, outgoing) => Err(EntryFailure::HelperFailed.into()),
    };
    input
        .await
        .expect("invariant: releasing desktop input does not panic");
    ended
}
