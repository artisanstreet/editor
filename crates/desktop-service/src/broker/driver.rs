use super::{
    core::{Core, HelperId, Input, LinkId, Order},
    settings::{LoadSettingsError, Settings},
};
use crate::{
    ipc::{
        BrokerRefusal, BrokerReply, BrokerRequest, ForgeMessage, HelperOrder, HelperReport,
        HelperRole, Lease, Program, ReceiveError, ScreenSession, SendError, Ticket, TicketError,
        greet, receive, send,
    },
    platform::{Attention, Launched, Launcher, Listener, Peer, Sessions, Stream},
};
use std::{
    collections::{BTreeMap, VecDeque},
    path::Path,
    time::Duration,
};
use tokio::{
    io::{ReadHalf, WriteHalf, copy, sink, split},
    sync::mpsc,
    time::timeout,
};

const GREETING: Duration = Duration::from_secs(5);
const FAREWELL: Duration = Duration::from_secs(5);
const HELPER_START: Duration = Duration::from_secs(20);
const HELPER_STOP: Duration = Duration::from_secs(5);
const QUEUE: usize = 64;

#[derive(Debug, thiserror::Error)]
pub enum RunError {
    #[error("load remote desktop settings")]
    Settings(#[from] LoadSettingsError),
    #[error("watch the sessions on this computer")]
    Sessions(#[source] Box<dyn std::error::Error + Send + Sync>),
    #[error("accept desktop service connections")]
    Listen(#[source] Box<dyn std::error::Error + Send + Sync>),
    #[error("prepare to launch desktop helpers")]
    Launcher(#[source] Box<dyn std::error::Error + Send + Sync>),
    #[error("prepare a desktop helper connection")]
    Ticket(#[from] TicketError),
}

enum Arrival<S> {
    Greeted {
        stream: S,
        peer: Peer,
    },
    Request {
        link: LinkId,
        request: BrokerRequest,
    },
    LinkClosed {
        link: LinkId,
    },
    Report {
        helper: HelperId,
        report: HelperReport,
    },
    HelperClosed {
        helper: HelperId,
    },
    HelperLate {
        helper: HelperId,
    },
    HelperStuck {
        helper: HelperId,
    },
}

struct Waiting {
    helper: HelperId,
    launched: Launched,
    lease: Lease,
    role: HelperRole,
    session: ScreenSession,
}

struct Running {
    launched: Launched,
    ticket: Ticket,
    orders: mpsc::Sender<HelperOrder>,
}

struct Link {
    program: Program,
    messages: mpsc::Sender<ForgeMessage>,
}

struct Driver<'a, S, L, A> {
    core: Core,
    settings: &'a Path,
    owner: crate::ipc::Account,
    launcher: L,
    attention: A,
    arrivals: mpsc::Sender<Arrival<S>>,
    links: BTreeMap<LinkId, Link>,
    next_link: u64,
    waiting: Vec<Waiting>,
    helpers: BTreeMap<HelperId, Running>,
}

async fn write<S: Stream, T: serde::Serialize + Send + Sync>(
    mut stream: WriteHalf<S>,
    mut messages: mpsc::Receiver<T>,
) {
    while let Some(message) = messages.recv().await {
        let sent: Result<(), SendError> = send(&mut stream, &message).await;
        if let Err(error) = sent {
            tracing::info!(error = %diagnostics::chain(&error), "end a desktop service connection");
            return;
        }
    }
}

async fn refuse<S: Stream>(mut stream: S, process: u32, refusal: BrokerRefusal) {
    let refusal = ForgeMessage::Reply(BrokerReply::Refused(refusal));
    if let Err(error) = send(&mut stream, &refusal).await {
        tracing::debug!(process, error = %diagnostics::chain(&error), "the refused Forge already left");
        return;
    }
    match timeout(FAREWELL, copy(&mut stream, &mut sink())).await {
        Ok(Ok(unread)) => tracing::debug!(process, unread, "the refused Forge left"),
        Ok(Err(error)) => tracing::debug!(process, %error, "lose the refused Forge"),
        Err(error) => tracing::debug!(process, %error, "hang up on the refused Forge"),
    }
}

async fn read<S: Stream, T: serde::de::DeserializeOwned>(
    mut stream: ReadHalf<S>,
    arrivals: mpsc::Sender<Arrival<S>>,
    received: impl Fn(T) -> Arrival<S> + Send,
    closed: Arrival<S>,
) {
    loop {
        match receive(&mut stream).await {
            Ok(message) => {
                if arrivals.send(received(message)).await.is_err() {
                    return;
                }
            }
            Err(ReceiveError::Closed) => break,
            Err(error) => {
                tracing::warn!(error = %diagnostics::chain(&error), "read a desktop service connection");
                break;
            }
        }
    }
    if arrivals.send(closed).await.is_err() {
        tracing::debug!("the desktop service stopped before a connection closed");
    }
}

async fn greet_peer<S: Stream>(mut stream: S, peer: Peer, arrivals: mpsc::Sender<Arrival<S>>) {
    match timeout(GREETING, greet(&mut stream)).await {
        Ok(Ok(met)) => {
            tracing::info!(process = peer.process, protocol = %met.protocol, version = met.version, "greeted a desktop service peer");
            if arrivals
                .send(Arrival::Greeted { stream, peer })
                .await
                .is_err()
            {
                tracing::debug!("the desktop service stopped during a greeting");
            }
        }
        Ok(Err(error)) => tracing::warn!(
            process = peer.process,
            error = %diagnostics::chain(&error),
            "greet a desktop service peer"
        ),
        Err(error) => {
            tracing::warn!(process = peer.process, %error, "a desktop service peer never greeted");
        }
    }
}

impl<S: Stream, L: Launcher, A: Attention> Driver<'_, S, L, A> {
    fn greeted(&mut self, stream: S, peer: &Peer) -> Result<Vec<Input>, RunError> {
        match peer.program {
            Program::Helper => self.helper(stream, peer),
            Program::Forge | Program::UnrecognizedForge | Program::Administrator => {
                Ok(self.link(stream, peer))
            }
        }
    }

    fn link(&mut self, stream: S, peer: &Peer) -> Vec<Input> {
        let refusal = match peer.program {
            Program::Forge if peer.account != self.owner => Some(BrokerRefusal::NotOwner),
            Program::UnrecognizedForge => Some(BrokerRefusal::UnrecognizedForge),
            Program::Forge | Program::Administrator | Program::Helper => None,
        };
        if let Some(refusal) = refusal {
            tracing::warn!(process = peer.process, account = %peer.account, %refusal, "refuse a desktop service connection");
            tokio::spawn(refuse(stream, peer.process, refusal));
            return Vec::new();
        }
        let (reader, writer) = split(stream);
        let (messages, queue) = mpsc::channel(QUEUE);
        tokio::spawn(write(writer, queue));
        let link = LinkId::new(self.next_link);
        self.next_link = self
            .next_link
            .checked_add(1)
            .expect("invariant: desktop service links fit in u64");
        self.links.insert(
            link,
            Link {
                program: peer.program,
                messages,
            },
        );
        tokio::spawn(read(
            reader,
            self.arrivals.clone(),
            move |request| Arrival::Request { link, request },
            Arrival::LinkClosed { link },
        ));
        vec![Input::Connected { link }]
    }

    fn helper(&mut self, stream: S, peer: &Peer) -> Result<Vec<Input>, RunError> {
        let Some(index) = self
            .waiting
            .iter()
            .position(|waiting| waiting.launched.is(peer))
        else {
            tracing::warn!(
                process = peer.process,
                "refuse a desktop helper nobody launched"
            );
            return Ok(Vec::new());
        };
        let waiting = self.waiting.swap_remove(index);
        let helper = waiting.helper;
        let devices = match self.launcher.devices(waiting.role, &waiting.session, peer) {
            Ok(devices) => devices,
            Err(error) => {
                tracing::warn!(%helper, error = %diagnostics::chain(&error), "open devices for a desktop helper");
                self.end(&waiting.launched);
                return Ok(vec![Input::HelperGone { helper }]);
            }
        };
        let ticket = Ticket::issue()?;
        let (reader, writer) = split(stream);
        let (orders, queue) = mpsc::channel(QUEUE);
        tokio::spawn(write(writer, queue));
        tokio::spawn(read(
            reader,
            self.arrivals.clone(),
            move |report| Arrival::Report { helper, report },
            Arrival::HelperClosed { helper },
        ));
        orders
            .try_send(HelperOrder::Serve {
                lease: waiting.lease,
                role: waiting.role,
                session: waiting.session,
                forge: self.owner.clone(),
                ticket: ticket.clone(),
                devices,
            })
            .expect("invariant: a new desktop helper queue has room");
        self.helpers.insert(
            helper,
            Running {
                launched: waiting.launched,
                ticket,
                orders,
            },
        );
        Ok(Vec::new())
    }

    fn end(&mut self, launched: &Launched) {
        if let Err(error) = self.launcher.stop(launched) {
            tracing::warn!(?launched, error = %diagnostics::chain(&error), "stop a desktop helper");
        }
    }

    fn lost(&mut self, helper: HelperId) -> Vec<Input> {
        self.helpers
            .remove(&helper)
            .map_or_else(Vec::new, |running| {
                self.end(&running.launched);
                vec![Input::HelperGone { helper }]
            })
    }

    fn arrive(&mut self, arrival: Arrival<S>) -> Result<Vec<Input>, RunError> {
        Ok(match arrival {
            Arrival::Greeted { stream, peer } => self.greeted(stream, &peer)?,
            Arrival::Request { link, request } => self
                .links
                .get(&link)
                .map(|known| Input::Requested {
                    link,
                    program: known.program,
                    request,
                })
                .into_iter()
                .collect(),
            Arrival::LinkClosed { link } => self
                .links
                .remove(&link)
                .map(|_| Input::Disconnected { link })
                .into_iter()
                .collect(),
            Arrival::Report {
                helper,
                report: HelperReport::Ready { endpoint, .. },
            } => self
                .helpers
                .get(&helper)
                .map(|running| Input::HelperReady {
                    helper,
                    endpoint,
                    ticket: running.ticket.clone(),
                })
                .into_iter()
                .collect(),
            Arrival::Report {
                helper,
                report: HelperReport::Stopped { .. },
            }
            | Arrival::HelperClosed { helper }
            | Arrival::HelperStuck { helper } => self.lost(helper),
            Arrival::HelperLate { helper } => {
                let Some(index) = self
                    .waiting
                    .iter()
                    .position(|waiting| waiting.helper == helper)
                else {
                    return Ok(Vec::new());
                };
                let waiting = self.waiting.swap_remove(index);
                tracing::warn!(%helper, "a desktop helper never connected");
                self.end(&waiting.launched);
                vec![Input::HelperGone { helper }]
            }
        })
    }

    fn tell(&mut self, link: LinkId, message: ForgeMessage) -> Vec<Input> {
        let Some(known) = self.links.get(&link) else {
            return Vec::new();
        };
        if let Err(error) = known.messages.try_send(message) {
            tracing::warn!(%error, "drop a desktop service connection that stopped reading");
            self.links.remove(&link);
            return vec![Input::Disconnected { link }];
        }
        Vec::new()
    }

    fn carry_out(&mut self, order: Order) -> Vec<Input> {
        match order {
            Order::Tell { link, message } => self.tell(link, message),
            Order::Launch {
                helper,
                lease,
                role,
                session,
            } => match self.launcher.launch(role, &session) {
                Ok(launched) => {
                    self.waiting.push(Waiting {
                        helper,
                        launched,
                        lease,
                        role,
                        session,
                    });
                    let arrivals = self.arrivals.clone();
                    tokio::spawn(async move {
                        tokio::time::sleep(HELPER_START).await;
                        if arrivals.send(Arrival::HelperLate { helper }).await.is_err() {
                            tracing::debug!(%helper, "the desktop service stopped before its helper");
                        }
                    });
                    Vec::new()
                }
                Err(error) => {
                    tracing::warn!(%helper, session = %session.id, error = %diagnostics::chain(&error), "launch a desktop helper");
                    vec![Input::HelperGone { helper }]
                }
            },
            Order::Update { helper, session } => {
                if let Some(waiting) = self
                    .waiting
                    .iter_mut()
                    .find(|waiting| waiting.helper == helper)
                {
                    waiting.session = session;
                    return Vec::new();
                }
                self.order(helper, HelperOrder::SessionChanged(session))
            }
            Order::Stop { helper } => {
                if let Some(index) = self
                    .waiting
                    .iter()
                    .position(|waiting| waiting.helper == helper)
                {
                    let waiting = self.waiting.swap_remove(index);
                    self.end(&waiting.launched);
                    return vec![Input::HelperGone { helper }];
                }
                let arrivals = self.arrivals.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(HELPER_STOP).await;
                    if arrivals
                        .send(Arrival::HelperStuck { helper })
                        .await
                        .is_err()
                    {
                        tracing::debug!(%helper, "the desktop service stopped before its helper");
                    }
                });
                self.order(helper, HelperOrder::Stop)
            }
            Order::SendAttention { link, session } => {
                let reply = match self.attention.send(&session) {
                    Ok(()) => BrokerReply::Done,
                    Err(error) => {
                        tracing::warn!(session = %session.id, error = %diagnostics::chain(&error), "send secure attention");
                        BrokerReply::Refused(BrokerRefusal::SecureAttention)
                    }
                };
                self.tell(link, ForgeMessage::Reply(reply))
            }
            Order::Save { link, settings } => match settings.save(self.settings) {
                Ok(()) => vec![Input::AccessSaved {
                    link,
                    access: settings.access,
                }],
                Err(error) => {
                    tracing::error!(error = %diagnostics::chain(&error), "save remote desktop settings");
                    self.tell(
                        link,
                        ForgeMessage::Reply(BrokerReply::Refused(BrokerRefusal::Settings)),
                    )
                }
            },
        }
    }

    fn order(&mut self, helper: HelperId, order: HelperOrder) -> Vec<Input> {
        let Some(running) = self.helpers.get(&helper) else {
            tracing::debug!(%helper, "the desktop helper already left");
            return Vec::new();
        };
        match running.orders.try_send(order) {
            Ok(()) => Vec::new(),
            Err(error) => {
                tracing::warn!(%helper, %error, "drop a desktop helper that stopped reading");
                self.lost(helper)
            }
        }
    }

    fn settle(&mut self, inputs: Vec<Input>) {
        let mut inputs = VecDeque::from(inputs);
        while let Some(input) = inputs.pop_front() {
            for order in self.core.accept(input) {
                inputs.extend(self.carry_out(order));
            }
        }
    }
}

pub async fn run<I: Listener>(
    settings: &Path,
    mut listener: I,
    mut sessions: impl Sessions,
    launcher: impl Launcher,
    attention: impl Attention,
) -> Result<(), RunError> {
    let loaded = Settings::load(settings)?;
    let (arrivals, mut queue) = mpsc::channel(QUEUE);
    let owner = loaded.owner.clone();
    let mut driver = Driver {
        core: Core::new(loaded),
        settings,
        owner,
        launcher,
        attention,
        arrivals: arrivals.clone(),
        links: BTreeMap::new(),
        next_link: 0,
        waiting: Vec::new(),
        helpers: BTreeMap::new(),
    };
    let (seats, mut changes) = mpsc::channel(QUEUE);
    let forward = async move {
        loop {
            let seat = sessions
                .next()
                .await
                .map_err(|error| RunError::Sessions(Box::new(error)))?;
            if seats.send(seat).await.is_err() {
                return Ok::<(), RunError>(());
            }
        }
    };
    let accept = async move {
        loop {
            let (stream, peer) = listener
                .accept()
                .await
                .map_err(|error| RunError::Listen(Box::new(error)))?;
            tokio::spawn(greet_peer(stream, peer, arrivals.clone()));
        }
    };
    let settle = async move {
        loop {
            let inputs = tokio::select! {
                Some(seat) = changes.recv() => vec![Input::SeatChanged(seat)],
                Some(arrival) = queue.recv() => driver.arrive(arrival)?,
                else => return Ok::<(), RunError>(()),
            };
            driver.settle(inputs);
        }
    };
    tokio::select! {
        ended = forward => ended,
        ended = accept => ended,
        ended = settle => ended,
    }
}
