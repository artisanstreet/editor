mod flight;
mod looks;

use super::{
    feed::{Clip, Ended, Link, News, ProtocolError, Publisher, Shape, Status},
    legacy,
    outbox::{Order, Orders, Wish},
    painter::{self, Painter},
};
use crate::core::{
    client::{CallError, CallFailure, ForgeClient, Lane, ResponseError},
    runtime::{TimerInstant, defer, timeout_at},
};
use artisan_api::desktop::{
    Quality,
    shared::{
        ClipboardCommand, ClipboardContent, ClipboardFailure, ClipboardText, Command, CursorShape,
        DisplayId, Displays, EncodeError, Envelope, IMAGE_LIMIT, Notice, PROTOCOL, Picture,
        PictureId, Refusal, Reply, Request, SessionToken, Update, Version, Watch,
    },
};
use flight::{Flights, Landing, Trouble};
use looks::{Look, Looks};
use std::{sync::Arc, time::Duration};

const ANSWER: Duration = Duration::from_secs(10);
const RESUME: Duration = Duration::from_secs(60);
const RETRY_FIRST: Duration = Duration::from_millis(250);
const RETRY_LONGEST: Duration = Duration::from_secs(2);
const RESTING: Duration = Duration::from_secs(1);
const SETTLE_LEAST: Duration = Duration::from_millis(20);
const TALK_INSTEAD: Duration = Duration::from_millis(10);
const EXPIRED_AGAIN: Duration = Duration::from_secs(5);
const LOOKS: usize = 4;
const TALKS: usize = 4;
const TALK_APART: Duration = Duration::from_millis(8);

#[derive(Default)]
struct Lanes {
    input: [Arc<Lane>; TALKS],
    looks: [Arc<Lane>; LOOKS],
}

enum Attended {
    Left,
    Lost,
}

struct Greeting {
    version: Version,
    round_trip: Duration,
}

enum Greeted {
    Shared(Greeting),
    Legacy,
}

pub(super) async fn run(name: String, orders: Orders, publisher: Publisher) -> Result<(), Ended> {
    let painter = painter::start(publisher.clone()).await;
    let lanes = Lanes::default();
    let mut resumed = false;
    while orders.open() {
        let opened = TimerInstant::now();
        let greeting = match greet(&orders, &publisher, resumed).await? {
            Greeted::Shared(greeting) => greeting,
            Greeted::Legacy => return legacy::run(&orders, &publisher, &painter).await,
        };
        let session = match ask(
            &orders.client(),
            Request::Open {
                version: greeting.version,
                name: name.clone(),
            },
        )
        .await
        {
            Ok(Envelope {
                message: Reply::Opened { session },
                ..
            }) => session,
            Ok(other) => return Err(unexpected("open", &other.message)),
            Err(Trouble::Unreachable(error)) if resumed => {
                tracing::debug!(error = %diagnostics::chain(&error), "reopen the remote desktop");
                defer(RETRY_FIRST).await;
                continue;
            }
            Err(trouble) => return Err(trouble.into()),
        };
        let mut visit = Visit {
            session,
            sequence: 0,
            latest: None,
            round_trip: greeting.round_trip,
            shown: None,
            displays: None,
            due: opened,
            resting: true,
            inside: false,
            resuming: resumed,
            orders: &orders,
            publisher: &publisher,
            painter: &painter,
            lanes: &lanes,
        };
        let attended = if greeting.version.streams_pictures() {
            visit.stream().await
        } else {
            visit.attend().await
        };
        match attended {
            Ok(Attended::Left) => {
                visit.leave().await;
                return Ok(());
            }
            Ok(Attended::Lost) => {}
            Err(Ended::Refused(Refusal::Expired))
                if visit.inside && opened.elapsed() >= EXPIRED_AGAIN => {}
            Err(ended) => return Err(ended),
        }
        resumed = true;
        publisher.publish(News::Interrupted);
    }
    Ok(())
}

async fn greet(orders: &Orders, publisher: &Publisher, resumed: bool) -> Result<Greeted, Ended> {
    let started = TimerInstant::now();
    let mut pause = RETRY_FIRST;
    loop {
        let asked = TimerInstant::now();
        match ask(&orders.client(), Request::Hello { versions: PROTOCOL }).await {
            Ok(Envelope {
                message: Reply::Welcome { version, host },
                ..
            }) => {
                publisher.publish(News::Connected(Link::Shared(host)));
                return Ok(Greeted::Shared(Greeting {
                    version,
                    round_trip: asked.elapsed(),
                }));
            }
            Ok(other) => return Err(unexpected("hello", &other.message)),
            Err(Trouble::Unreachable(error)) if absent(&error) => return Ok(Greeted::Legacy),
            Err(trouble) => {
                let passing = matches!(trouble, Trouble::Unreachable(_) | Trouble::Silent);
                if !(passing && resumed && orders.open() && started.elapsed() < RESUME) {
                    return Err(trouble.into());
                }
            }
        }
        defer(pause).await;
        pause = (pause * 2).min(RETRY_LONGEST);
    }
}

fn absent(error: &CallError) -> bool {
    let CallFailure::Answer(answer) = &*error.failure else {
        return false;
    };
    let (ResponseError::Refused { status, .. }
    | ResponseError::Unexplained { status, .. }
    | ResponseError::Unreadable { status, .. }) = answer;
    *status == reqwest::StatusCode::NOT_FOUND || *status == reqwest::StatusCode::METHOD_NOT_ALLOWED
}

async fn ask(client: &ForgeClient, request: Request) -> Result<Envelope<Reply>, Trouble> {
    let bytes = Envelope::new(request)
        .encode()
        .map_err(|error| Trouble::Protocol(error.into()))?;
    call(client, bytes).await
}

async fn call(client: &ForgeClient, bytes: Vec<u8>) -> Result<Envelope<Reply>, Trouble> {
    let answer = timeout_at(TimerInstant::now() + ANSWER, client.desktop_session(bytes))
        .await
        .map_err(|error| {
            tracing::debug!(%error, "a remote desktop request timed out");
            Trouble::Silent
        })?
        .map_err(Trouble::Unreachable)?;
    let answer =
        Envelope::<Reply>::decode(&answer).map_err(|error| Trouble::Protocol(error.into()))?;
    match answer.message {
        Reply::Refused(refusal) => Err(Trouble::Refused(refusal)),
        Reply::Welcome { .. }
        | Reply::Opened { .. }
        | Reply::AwaitingApproval { .. }
        | Reply::Update(_)
        | Reply::Closed => Ok(answer),
    }
}

const fn unexpected(asked: &'static str, got: &Reply) -> Ended {
    Ended::Protocol(ProtocolError::Unexpected {
        asked,
        got: match got {
            Reply::Welcome { .. } => "welcome",
            Reply::Opened { .. } => "opened",
            Reply::AwaitingApproval { .. } => "awaiting approval",
            Reply::Update(_) => "an update",
            Reply::Closed => "closed",
            Reply::Refused(_) => "a refusal",
        },
    })
}

pub(super) const fn frames_per_second(quality: Quality) -> u32 {
    match quality {
        Quality::Clarity => 60,
        Quality::Balanced => 90,
        Quality::Competitive => 240,
        Quality::Native => 120,
    }
}

pub(super) fn pace(wish: Wish, bytes: usize) -> Duration {
    let frame = Duration::from_secs(1) / frames_per_second(wish.quality);
    let bits = u64::try_from(bytes)
        .expect("invariant: an answer length fits 64 bits")
        .saturating_mul(8);
    let sending = wish.mbps.map_or(Duration::ZERO, |mbps| {
        Duration::from_micros(bits / u64::from(mbps.get()))
    });
    frame.max(sending).min(Duration::from_secs(5))
}

struct Visit<'a> {
    session: SessionToken,
    sequence: u64,
    latest: Option<u64>,
    round_trip: Duration,
    shown: Option<PictureId>,
    displays: Option<Displays>,
    due: TimerInstant,
    resting: bool,
    inside: bool,
    resuming: bool,
    orders: &'a Orders,
    publisher: &'a Publisher,
    painter: &'a Painter,
    lanes: &'a Lanes,
}

struct Packed {
    envelope: Envelope<Vec<Command>>,
    refused: Vec<Notice>,
}

fn pack(orders: Vec<Order>) -> Packed {
    let mut refused = Vec::new();
    let envelope = Envelope::build(|attach| {
        let mut commands = Vec::new();
        for order in orders {
            match order {
                Order::Input(event) => {
                    if let Some(Command::Input(events)) = commands.last_mut() {
                        events.push(event);
                    } else {
                        commands.push(Command::Input(vec![event]));
                    }
                }
                Order::Control(command) => commands.push(Command::Control(command)),
                Order::ReadClipboard => {
                    commands.push(Command::Clipboard(ClipboardCommand::Read));
                }
                Order::WriteClipboard(Clip::Text(text)) => match ClipboardText::try_from(text) {
                    Ok(text) => commands.push(Command::Clipboard(ClipboardCommand::Write(
                        ClipboardContent::Text(text),
                    ))),
                    Err(error) => {
                        tracing::debug!(%error, "refuse to send clipboard text");
                        refused.push(Notice::Clipboard(ClipboardFailure::TooLarge));
                    }
                },
                Order::WriteClipboard(Clip::Png(png)) => {
                    if png.len() > IMAGE_LIMIT {
                        refused.push(Notice::Clipboard(ClipboardFailure::TooLarge));
                    } else {
                        commands.push(Command::Clipboard(ClipboardCommand::Write(
                            ClipboardContent::Png(attach(png)),
                        )));
                    }
                }
            }
        }
        commands
    });
    Packed { envelope, refused }
}

impl Visit<'_> {
    fn settle(&self) -> Duration {
        self.round_trip.max(SETTLE_LEAST)
    }

    fn subject(&self, wish: Wish) -> Option<DisplayId> {
        let displays = self.displays.as_ref().filter(|_| wish.watching)?;
        Some(
            wish.display
                .filter(|display| displays.find(*display).is_some())
                .unwrap_or_else(|| displays.primary().id),
        )
    }

    fn watch(&mut self, wish: Wish) -> Watch {
        let Some(display) = self.subject(wish) else {
            return Watch::Paused;
        };
        if self.painter.repaint_needed() {
            self.shown = None;
        }
        Watch::Display {
            display,
            quality: wish.quality,
            mbps: wish.mbps,
            codecs: self.painter.codecs(),
            shown: self.shown,
        }
    }

    fn exchange(&mut self, watch: Watch) -> Result<(u64, Vec<u8>), Ended> {
        let Packed { envelope, refused } = pack(self.orders.take());
        if !refused.is_empty() {
            self.publisher.publish(News::Notices(refused));
        }
        let sequence = self.sequence;
        self.sequence += 1;
        let session = self.session.clone();
        let mut exchange = envelope.map(|commands| Request::Exchange {
            session,
            sequence,
            commands,
            watch,
        });
        let mut encoded = exchange.encode();
        if matches!(encoded, Err(EncodeError::MessageLength { .. }))
            && let Request::Exchange { commands, .. } = &mut exchange.message
            && let Some(index) = commands.iter().position(|command| {
                matches!(
                    command,
                    Command::Clipboard(ClipboardCommand::Write(ClipboardContent::Text(_)))
                )
            })
        {
            commands.remove(index);
            self.publisher.publish(News::Notices(vec![Notice::Clipboard(
                ClipboardFailure::TooLarge,
            )]));
            encoded = exchange.encode();
        }
        let bytes = encoded.map_err(ProtocolError::from)?;
        Ok((sequence, bytes))
    }

    async fn attend(&mut self) -> Result<Attended, Ended> {
        let mut flights = Flights::default();
        while self.orders.open() {
            let now = TimerInstant::now();
            let settled = flights.settled_at(self.settle());
            let clear = settled <= now;
            if !flights.watching() && !flights.talking() && now >= self.due {
                let watch = self.watch(self.orders.wish());
                let (sequence, bytes) = self.exchange(watch)?;
                flights.watch(self.orders.client(), sequence, bytes);
                continue;
            }
            let waiting = self.inside && self.orders.waiting();
            let distant = self.due.saturating_duration_since(now) > TALK_INSTEAD;
            if waiting && clear && !flights.talking() && (flights.watching() || distant) {
                let (sequence, bytes) = self.exchange(Watch::Paused)?;
                flights.talk(self.orders.client(), sequence, bytes);
                continue;
            }
            let wake = if flights.is_empty() {
                self.due
            } else if waiting && !clear {
                settled
            } else {
                now + ANSWER
            };
            tokio::select! {
                landing = flights.land(), if !flights.is_empty() => {
                    let landing = match landing {
                        Landing { answer: Err(Trouble::Unreachable(_) | Trouble::Silent), .. } => {
                            match self.retry(&mut flights, landing).await? {
                                Some(landing) => landing,
                                None => return Ok(Attended::Lost),
                            }
                        }
                        landing => landing,
                    };
                    self.landed(landing).await?;
                }
                () = self.orders.changed() => {
                    if self.resting && self.subject(self.orders.wish()).is_some() {
                        self.due = TimerInstant::now();
                    }
                }
                () = defer(wake.saturating_duration_since(now)) => {}
            }
        }
        Ok(Attended::Left)
    }

    async fn retry(
        &mut self,
        flights: &mut Flights,
        lost: Landing,
    ) -> Result<Option<Landing>, Ended> {
        let (sequence, bytes) = flights.newest(lost);
        self.resend(sequence, bytes).await
    }

    async fn resend(&mut self, sequence: u64, bytes: Vec<u8>) -> Result<Option<Landing>, Ended> {
        self.publisher.publish(News::Interrupted);
        self.resuming = true;
        self.shown = None;
        let started = TimerInstant::now();
        let mut pause = RETRY_FIRST;
        while self.orders.open() && started.elapsed() < RESUME {
            defer(pause).await;
            pause = (pause * 2).min(RETRY_LONGEST);
            let sent = TimerInstant::now();
            match call(&self.orders.client(), bytes.clone()).await {
                Err(Trouble::Unreachable(error)) => {
                    tracing::debug!(error = %diagnostics::chain(&error), sequence, "resume the remote desktop");
                }
                Err(Trouble::Silent) => {}
                Err(Trouble::Refused(Refusal::Expired)) => return Ok(None),
                answer @ (Ok(_) | Err(Trouble::Refused(_) | Trouble::Protocol(_))) => {
                    return Ok(Some(Landing {
                        sequence,
                        sent,
                        watched: true,
                        bytes,
                        answer,
                    }));
                }
            }
        }
        if self.orders.open() {
            Err(Ended::Silent)
        } else {
            Ok(None)
        }
    }

    async fn landed(&mut self, landing: Landing) -> Result<(), Ended> {
        let Landing {
            sequence,
            sent,
            watched,
            answer,
            ..
        } = landing;
        let answer = answer?;
        let elapsed = sent.elapsed();
        if !watched {
            self.round_trip = (self.round_trip * 3 + elapsed) / 4;
        }
        let (reply, attached) = answer.split();
        match reply {
            Reply::AwaitingApproval { seconds_left, .. } => {
                self.publisher.publish(News::AwaitingApproval {
                    seconds_left: Some(seconds_left),
                });
                Ok(())
            }
            Reply::Update(update) => {
                self.updated(sequence, sent, watched, *update, attached)
                    .await
            }
            other @ (Reply::Welcome { .. }
            | Reply::Opened { .. }
            | Reply::Closed
            | Reply::Refused(_)) => Err(unexpected("an exchange", &other)),
        }
    }

    async fn updated(
        &mut self,
        sequence: u64,
        sent: TimerInstant,
        watched: bool,
        update: Update,
        attached: Envelope<()>,
    ) -> Result<(), Ended> {
        let fresh = self.latest.is_none_or(|latest| sequence > latest);
        if fresh {
            self.latest = Some(sequence);
        }
        let picture = self.heard(update, &attached, fresh)?;
        if watched {
            let wish = self.orders.wish();
            let resting = self.subject(wish).is_none();
            let size = picture
                .as_ref()
                .map_or(Ok(0), |picture| weight(picture, &attached))
                .map_err(ProtocolError::from)?;
            self.resting = resting;
            self.due = sent + if resting { RESTING } else { pace(wish, size) };
        }
        if let Some(picture) = picture {
            self.shown = Some(picture.id);
            self.painter.show(attached.map(|()| picture)).await;
        }
        Ok(())
    }

    fn heard(
        &mut self,
        update: Update,
        attached: &Envelope<()>,
        fresh: bool,
    ) -> Result<Option<Picture>, Ended> {
        let Update {
            stage,
            displays,
            roster,
            cursor,
            shape,
            picture,
            clipboard,
            notices,
            ..
        } = update;
        self.inside = true;
        if fresh {
            if displays.is_some() {
                self.displays.clone_from(&displays);
            }
            self.publisher.publish(News::Status(Box::new(Status {
                stage,
                roster,
                cursor,
                displays,
            })));
        }
        if let Some(shape) = shape {
            self.shaped(&shape, attached)?;
        }
        if !notices.is_empty() {
            self.publisher.publish(News::Notices(notices));
        }
        if let Some(clipboard) = clipboard {
            self.publisher.publish(News::Clipboard(match clipboard {
                ClipboardContent::Text(text) => Clip::Text(text.into()),
                ClipboardContent::Png(png) => {
                    Clip::Png(attached.bytes(png).map_err(ProtocolError::from)?.to_vec())
                }
            }));
        }
        if std::mem::take(&mut self.resuming) {
            self.orders.release();
        }
        Ok(picture)
    }

    fn looks_ahead(&self, frame: Duration) -> usize {
        let frames = self.round_trip.as_micros().div_ceil(frame.as_micros());
        usize::try_from(frames).map_or(LOOKS, |frames| (frames + 1).clamp(2, LOOKS))
    }

    fn look(&self, looks: &mut Looks, display: DisplayId, wish: Wish) -> Result<(), Ended> {
        let (turn, start) = looks.turn();
        let bytes = Envelope::new(Request::Look {
            session: self.session.clone(),
            turn,
            start,
            watch: Watch::Display {
                display,
                quality: wish.quality,
                mbps: wish.mbps,
                codecs: self.painter.codecs(),
                shown: None,
            },
        })
        .encode()
        .map_err(ProtocolError::from)?;
        let lane = usize::try_from(turn % LOOKS as u64)
            .expect("invariant: a remainder of a small number fits usize");
        looks.depart(self.orders.client().through(&self.lanes.looks[lane]), bytes);
        Ok(())
    }

    fn talk(&mut self, talks: &mut Flights) -> Result<(), Ended> {
        let (sequence, bytes) = self.exchange(Watch::Paused)?;
        let lane = usize::try_from(sequence % TALKS as u64)
            .expect("invariant: a remainder of a small number fits usize");
        talks.talk(
            self.orders.client().through(&self.lanes.input[lane]),
            sequence,
            bytes,
        );
        Ok(())
    }

    async fn stream(&mut self) -> Result<Attended, Ended> {
        let painter = self.painter;
        let mut talks = Flights::default();
        let mut looks = Looks::new();
        let mut newest = None;
        let mut next_talk = TimerInstant::now();
        while self.orders.open() {
            let now = TimerInstant::now();
            let wish = self.orders.wish();
            let frame = Duration::from_secs(1) / frames_per_second(wish.quality);
            let subject = self.subject(wish).filter(|_| self.inside);
            if painter.repaint_needed() || (subject.is_none() && looks.ahead() > 0) {
                looks.restart();
            }
            let room = looks.ahead() < self.looks_ahead(frame);
            if let Some(display) = subject.filter(|_| room && now >= self.due) {
                self.look(&mut looks, display, wish)?;
                self.due = now + frame;
                continue;
            }
            let resting = subject.is_none();
            let calling = !self.inside || self.orders.waiting() || (resting && now >= self.due);
            let listening = talks.count() < if self.inside { TALKS } else { 1 };
            if calling && listening && now >= next_talk {
                self.talk(&mut talks)?;
                next_talk = now + TALK_APART;
                if resting {
                    self.due = now + RESTING;
                }
                continue;
            }
            let wake = [
                (calling && listening).then_some(next_talk),
                ((resting || room) && self.due > now).then_some(self.due),
            ]
            .into_iter()
            .flatten()
            .min()
            .unwrap_or(now + ANSWER);
            tokio::select! {
                landing = talks.land(), if !talks.is_empty() => {
                    if matches!(landing.answer, Err(Trouble::Unreachable(_) | Trouble::Silent)) {
                        looks.restart();
                        for (sequence, bytes) in talks.unanswered(landing) {
                            match self.resend(sequence, bytes).await? {
                                Some(landing) => self.landed(landing).await?,
                                None => return Ok(Attended::Lost),
                            }
                        }
                    } else {
                        self.landed(landing).await?;
                    }
                    if resting && self.subject(self.orders.wish()).is_some() {
                        self.due = TimerInstant::now();
                    }
                }
                Look { turn, answer } = looks.land(), if looks.flying() => match answer {
                    Err(Trouble::Unreachable(_) | Trouble::Silent) => {
                        looks.restart();
                        if !talks.talking() {
                            self.talk(&mut talks)?;
                        }
                        self.due = TimerInstant::now() + RETRY_FIRST;
                    }
                    answer => {
                        let (reply, attached) = answer?.split();
                        let Reply::Update(update) = reply else {
                            return Err(unexpected("a look", &reply));
                        };
                        let fresh = newest.is_none_or(|newest| turn > newest);
                        if fresh {
                            newest = Some(turn);
                        }
                        let picture = self.heard(*update, &attached, fresh)?;
                        looks.keep(turn, picture.map(|picture| attached.map(|()| picture)));
                    }
                },
                easel = painter.reserve(), if looks.deliverable() => easel.show(looks.deliver()),
                () = self.orders.changed() => {
                    if resting && self.subject(self.orders.wish()).is_some() {
                        self.due = TimerInstant::now();
                    }
                }
                () = defer(wake.saturating_duration_since(now)) => {}
            }
        }
        Ok(Attended::Left)
    }

    fn shaped(&self, shape: &CursorShape, attached: &Envelope<()>) -> Result<(), Ended> {
        let png = attached.bytes(shape.png).map_err(ProtocolError::from)?;
        match image::load_from_memory_with_format(png, image::ImageFormat::Png) {
            Ok(image) => {
                let image = image.into_rgba8();
                self.publisher.publish(News::Shape(Shape {
                    id: shape.id,
                    extent: artisan_api::desktop::shared::Extent {
                        width: image.width(),
                        height: image.height(),
                    },
                    hotspot: shape.hotspot,
                    rgba: image.into_raw(),
                }));
            }
            Err(error) => tracing::warn!(%error, "decode the remote pointer"),
        }
        Ok(())
    }

    async fn leave(&self) {
        let closing = Request::Close {
            session: self.session.clone(),
        };
        match ask(&self.orders.client(), closing).await {
            Ok(_) | Err(Trouble::Refused(_)) => {}
            Err(trouble) => {
                let ended = Ended::from(trouble);
                tracing::debug!(error = %diagnostics::chain(&ended), "close the remote desktop");
            }
        }
    }
}

fn weight(
    picture: &Picture,
    attached: &Envelope<()>,
) -> Result<usize, artisan_api::desktop::shared::MissingBlob> {
    use artisan_api::desktop::shared::Content;
    match &picture.content {
        Content::Tiles { tiles, .. } => tiles
            .iter()
            .map(|tile| Ok(attached.bytes(tile.bytes)?.len()))
            .sum(),
        Content::KeyFrame { bytes, .. } | Content::DeltaFrame { bytes, .. } => {
            Ok(attached.bytes(*bytes)?.len())
        }
    }
}
