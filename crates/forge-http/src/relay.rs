use crate::core::PeerAdmission;
use artisan_account::{
    AuthenticateFrame, ChannelCtx, ChannelId, DirectTicketHash, Frame, FrameKind, HelloFrame,
    InitiatorConfirm, NoiseChannel, NoiseError, PROTOCOL_VERSION, Phase, RelayErrorCode, RelayHop,
    RelayRole, ServerFrame, relay_client::RelayClose,
};
use artisan_api::Reassembly;
use futures::{SinkExt as _, StreamExt as _};
use std::collections::HashMap;
use std::io::Write as _;
use std::sync::Arc;
use tokio_tungstenite::tungstenite::Message as Ws;

pub(crate) mod local;

type WsError = tokio_tungstenite::tungstenite::Error;

type WsSink = std::pin::Pin<Box<dyn futures::Sink<Ws, Error = WsError> + Send>>;
type WsSource = std::pin::Pin<Box<dyn futures::Stream<Item = Result<Ws, WsError>> + Send>>;

const QUEUED_BYTES: usize = 64 * 1024 * 1024;
const RELAY_PING_INTERVAL: std::time::Duration = std::time::Duration::from_secs(25);
const DIRECT_CONNECTIONS: usize = 64;
const DIRECT_UPGRADE_DEADLINE: std::time::Duration = std::time::Duration::from_secs(10);
const DIRECT_AUTH_DEADLINE: std::time::Duration = std::time::Duration::from_secs(10);
const DIRECT_PONG_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
const PUNCH_ACCEPT_WINDOW: std::time::Duration = std::time::Duration::from_secs(15);
const RELAY_PING: &str = "ping";
const RELAY_PONG: &str = "pong";
const CHANNEL_REQUESTS: usize = 16;
const RELAY_COMPRESS_MIN_BYTES: usize = 256;
const STREAM_ZSTD_PREFIX: u8 = 0x01;

#[derive(Debug, thiserror::Error)]
#[error("send the Relay {frame:?} frame on channel {channel}")]
pub(crate) struct SendFrameError {
    channel: ChannelId,
    frame: FrameKind,
    #[source]
    source: Box<WsError>,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum ServeChannelError {
    #[error("connect to Relay at {url}")]
    Connect {
        url: String,
        #[source]
        source: Box<WsError>,
    },
    #[error("encode the Relay {frame} frame")]
    Encode {
        frame: &'static str,
        #[source]
        source: serde_json::Error,
    },
    #[error("send the Relay {frame} frame")]
    Send {
        frame: &'static str,
        #[source]
        source: Box<WsError>,
    },
    #[error("read a Relay frame")]
    Read(#[source] Box<WsError>),
    #[error("read a Relay control frame")]
    Control(#[source] serde_json::Error),
    #[error("the local client sent a binary frame before its hello")]
    LocalHelloMissing,
    #[error("read the local client's hello")]
    LocalHello(#[source] serde_json::Error),
    #[error("the local client speaks Relay protocol {version}, not {PROTOCOL_VERSION}")]
    LocalVersion { version: u32 },
    #[error("the local client sent a control frame after its hello")]
    LocalControl,
    #[error("a direct client sent a Relay control frame")]
    DirectControl,
    #[error("read the {bytes}-byte ticket hash for direct channel {channel}")]
    DirectTicket {
        channel: ChannelId,
        bytes: usize,
        #[source]
        source: std::array::TryFromSliceError,
    },
    #[error("a direct client did not authenticate in time")]
    DirectAuthTimeout,
    #[error("a direct client stopped answering pings")]
    DirectPongTimeout,
    #[error("decode a binary Relay frame")]
    Decode(#[source] artisan_account::FrameError),
    #[error("Relay refused the tunnel: {code:?} {message}")]
    Refused {
        code: RelayErrorCode,
        message: String,
    },
    #[error("Relay closed the tunnel: {0}")]
    Closed(RelayClose),
    #[error("draw the static key of channel {channel}")]
    StaticKey {
        channel: ChannelId,
        #[source]
        source: getrandom::Error,
    },
    #[error(transparent)]
    Noise(#[from] NoiseError),
    #[error(transparent)]
    Frame(#[from] SendFrameError),
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum ChannelError {
    #[error("channel {channel} is not open")]
    Unknown { channel: ChannelId },
    #[error(transparent)]
    Noise(#[from] NoiseError),
    #[error("confirm the client of channel {channel} with Core")]
    Peer {
        channel: ChannelId,
        #[source]
        source: crate::core::CoreCallError,
    },
    #[error("Core admitted the client of channel {channel} for account {admitted}, not {expected}")]
    ForeignAccount {
        channel: ChannelId,
        admitted: String,
        expected: String,
    },
    #[error("channel {channel} sent data before Core confirmed its client")]
    Unverified { channel: ChannelId },
    #[error(transparent)]
    Reassembly(#[from] artisan_api::ReassemblyError),
    #[error("encode a {what} for channel {channel}")]
    Encode {
        channel: ChannelId,
        what: &'static str,
        #[source]
        source: serde_json::Error,
    },
    #[error(transparent)]
    Frame(#[from] SendFrameError),
}

impl ServeChannelError {
    pub(crate) const fn relay_close(&self) -> Option<RelayClose> {
        match self {
            Self::Closed(close) => Some(*close),
            Self::Connect { .. }
            | Self::Encode { .. }
            | Self::Send { .. }
            | Self::Read(_)
            | Self::Control(_)
            | Self::LocalHelloMissing
            | Self::LocalHello(_)
            | Self::LocalVersion { .. }
            | Self::LocalControl
            | Self::DirectControl
            | Self::DirectTicket { .. }
            | Self::DirectAuthTimeout
            | Self::DirectPongTimeout
            | Self::Decode(_)
            | Self::Refused { .. }
            | Self::StaticKey { .. }
            | Self::Noise(_)
            | Self::Frame(_) => None,
        }
    }
}

pub(crate) struct Tunnel {
    pub(crate) ws_url: String,
    pub(crate) ticket: String,
    pub(crate) peer: Peer,
}

#[derive(Clone)]
pub(crate) struct Peer {
    pub(crate) machine_secret: [u8; 32],
    pub(crate) account: String,
    pub(crate) machine: String,
    pub(crate) core: crate::core::CoreClient,
    pub(crate) app: crate::routes::App,
    pub(crate) stun_server: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Carrier {
    Relay,
    LocalClient(DirectTicketHash),
    Direct,
    Punched,
}

impl Carrier {
    fn admission(
        self,
        channel: ChannelId,
        payload: &[u8],
    ) -> Result<PeerAdmission, ServeChannelError> {
        match self {
            Self::Relay => Ok(PeerAdmission::Hosted),
            Self::LocalClient(ticket) => Ok(PeerAdmission::Direct(ticket)),
            Self::Direct | Self::Punched => DirectTicketHash::try_from(payload)
                .map(PeerAdmission::Direct)
                .map_err(|source| ServeChannelError::DirectTicket {
                    channel,
                    bytes: payload.len(),
                    source,
                }),
        }
    }
}

#[derive(Clone, Copy)]
struct DirectPolicy {
    max_connections: usize,
    per_peer: usize,
    upgrade_deadline: std::time::Duration,
    auth_deadline: std::time::Duration,
    ping_interval: std::time::Duration,
    pong_timeout: std::time::Duration,
}

impl DirectPolicy {
    const DEFAULT: Self = Self {
        max_connections: DIRECT_CONNECTIONS,
        per_peer: crate::handshakes::PER_PEER,
        upgrade_deadline: DIRECT_UPGRADE_DEADLINE,
        auth_deadline: DIRECT_AUTH_DEADLINE,
        ping_interval: RELAY_PING_INTERVAL,
        pong_timeout: DIRECT_PONG_TIMEOUT,
    };
}

struct DirectGuard {
    unauthenticated: Option<(crate::handshakes::Slot, tokio::time::Instant)>,
    ping_interval: std::time::Duration,
    pong_timeout: std::time::Duration,
    pong_deadline: Option<tokio::time::Instant>,
}

impl DirectGuard {
    fn new(slot: crate::handshakes::Slot, policy: DirectPolicy) -> Self {
        Self {
            unauthenticated: Some((slot, tokio::time::Instant::now() + policy.auth_deadline)),
            ping_interval: policy.ping_interval,
            pong_timeout: policy.pong_timeout,
            pong_deadline: None,
        }
    }

    fn auth_deadline(&self) -> Option<tokio::time::Instant> {
        self.unauthenticated.as_ref().map(|(_, until)| *until)
    }

    fn mark_authenticated(&mut self) {
        self.unauthenticated = None;
    }

    fn expect_pong(&mut self) {
        self.pong_deadline
            .get_or_insert_with(|| tokio::time::Instant::now() + self.pong_timeout);
    }

    fn saw_pong(&mut self) {
        self.pong_deadline = None;
    }
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum ServeDirectError {
    #[error("accept a direct connection")]
    Accept(#[source] std::io::Error),
}

enum Client {
    Awaiting(PeerAdmission),
    Verifying,
    Verified {
        account: String,
        remote_desktop: crate::core::RemoteDesktop,
    },
}

struct Channel {
    instance: u64,
    noise: NoiseChannel,
    client: Client,
    stream: Option<Stream>,
    stream_encoder: Option<zstd::stream::write::Encoder<'static, Vec<u8>>>,
    requests: tokio::task::JoinSet<()>,
}

struct Admission {
    channel: ChannelId,
    instance: u64,
    verified: Result<crate::core::RelayPeer, ChannelError>,
}

struct Charged {
    bytes: Vec<u8>,
    _permit: tokio::sync::OwnedSemaphorePermit,
}

enum StreamMsg {
    Unary(Charged),
    Event {
        generation: u64,
        frame: Charged,
    },
    End {
        generation: u64,
        reason: &'static str,
    },
}

#[derive(Clone)]
struct Outbound {
    tx: tokio::sync::mpsc::Sender<(ChannelId, StreamMsg)>,
    budget: Arc<tokio::sync::Semaphore>,
}

impl Outbound {
    async fn charge(&self, bytes: Vec<u8>) -> Charged {
        let charged = u32::try_from(bytes.len().min(QUEUED_BYTES))
            .expect("invariant: the tunnel's byte budget fits a semaphore");
        let permit = Arc::clone(&self.budget)
            .acquire_many_owned(charged)
            .await
            .expect("invariant: the tunnel's byte budget is never closed");
        Charged {
            bytes,
            _permit: permit,
        }
    }

    async fn send_unary(&self, channel: ChannelId, bytes: Vec<u8>) -> bool {
        let charged = self.charge(bytes).await;
        self.tx
            .send((channel, StreamMsg::Unary(charged)))
            .await
            .is_ok()
    }

    async fn send_event(&self, channel: ChannelId, generation: u64, bytes: Vec<u8>) -> bool {
        let charged = self.charge(bytes).await;
        self.tx
            .send((
                channel,
                StreamMsg::Event {
                    generation,
                    frame: charged,
                },
            ))
            .await
            .is_ok()
    }
}

struct TunnelSink {
    generation: u64,
    channel: ChannelId,
    outbound: Outbound,
}

impl TunnelSink {
    async fn beat(&self, interval: std::time::Duration) {
        let heartbeat = serde_json::to_vec(
            &serde_json::json!({"$event": {"stream": self.channel.to_string()}}),
        )
        .expect("invariant: a stream heartbeat encodes");
        let mut ticks = tokio::time::interval(interval);
        ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            ticks.tick().await;
            if !self
                .outbound
                .send_event(self.channel, self.generation, heartbeat.clone())
                .await
            {
                return;
            }
        }
    }
}

fn event_frame(stream: ChannelId, envelope: &str) -> Vec<u8> {
    format!(r#"{{"$event":{{"stream":"{stream}","envelope":{envelope}}}}}"#).into_bytes()
}

impl crate::events::EnvelopeSink for TunnelSink {
    async fn send(
        &self,
        envelope: crate::events::Outgoing,
    ) -> Result<(), crate::events::SinkError> {
        let mut bytes = event_frame(self.channel, &envelope.json()?);
        if bytes.len() > QUEUED_BYTES {
            bytes = event_frame(self.channel, &crate::events::Outgoing::reset().json()?);
        }
        if self
            .outbound
            .send_event(self.channel, self.generation, bytes)
            .await
        {
            Ok(())
        } else {
            Err(crate::events::SinkError::Gone)
        }
    }
}

struct Stream {
    generation: u64,
    _pump: tokio_util::task::AbortOnDropHandle<()>,
}

struct Connection {
    carrier: Carrier,
    channels: HashMap<ChannelId, Channel>,
    reassembly: Reassembly,
    admissions: tokio::task::JoinSet<Admission>,
    outside: tokio::task::JoinSet<crate::outside::Reply>,
    outbound: Outbound,
    peer: Peer,
}

impl Connection {
    fn forget(&mut self, channel: ChannelId) {
        self.channels.remove(&channel);
        self.reassembly.drop_channel(&channel.to_string());
    }
}

#[derive(serde::Serialize)]
struct ForgeHello {
    v: u32,
    ticket: String,
    mcp: bool,
}

pub(crate) async fn serve_channel(tunnel: Tunnel) -> Result<(), ServeChannelError> {
    let (stream, _) = tokio_tungstenite::connect_async_tls_with_config(
        &tunnel.ws_url,
        None,
        false,
        Some(artisan_account::relay_client::tls_connector()),
    )
    .await
    .map_err(|source| ServeChannelError::Connect {
        url: tunnel.ws_url.clone(),
        source: Box::new(source),
    })?;
    let (sink, source) = stream.split();
    let mut sink: WsSink = Box::pin(sink);
    send_control(
        &mut sink,
        "hello",
        &ForgeHello {
            v: PROTOCOL_VERSION,
            ticket: tunnel.ticket,
            mcp: true,
        },
    )
    .await?;
    serve_frames(sink, Box::pin(source), tunnel.peer, Carrier::Relay, None).await
}

pub(crate) async fn serve_direct(
    listener: tokio::net::TcpListener,
    peer: Peer,
    shutdown: tokio_util::sync::CancellationToken,
) -> Result<(), ServeDirectError> {
    serve_direct_with(listener, peer, shutdown, DirectPolicy::DEFAULT).await
}

async fn serve_direct_with(
    listener: tokio::net::TcpListener,
    peer: Peer,
    shutdown: tokio_util::sync::CancellationToken,
    policy: DirectPolicy,
) -> Result<(), ServeDirectError> {
    let slots = Arc::new(tokio::sync::Semaphore::new(policy.max_connections));
    let unauthenticated =
        crate::handshakes::Handshakes::new(policy.max_connections, policy.per_peer);
    let mut connections = tokio::task::JoinSet::new();
    loop {
        let (stream, address) = tokio::select! {
            () = shutdown.cancelled() => return Ok(()),
            Some(_) = connections.join_next(), if !connections.is_empty() => continue,
            accepted = listener.accept() => accepted.map_err(ServeDirectError::Accept)?,
        };
        let unauthenticated_slot = match unauthenticated.admit(address.ip()) {
            Ok(slot) => slot,
            Err(crate::handshakes::Refused::Peer { peer, in_flight }) => {
                tracing::warn!(%address, %peer, in_flight, limit = policy.per_peer, "refused an unauthenticated direct connection over the per-peer limit");
                continue;
            }
            Err(crate::handshakes::Refused::Full { in_flight }) => {
                tracing::warn!(%address, in_flight, limit = policy.max_connections, "refused an unauthenticated direct connection over the limit");
                continue;
            }
        };
        let Ok(slot) = Arc::clone(&slots).try_acquire_owned() else {
            tracing::warn!(%address, limit = policy.max_connections, "refused a direct connection over the limit");
            continue;
        };
        let peer = peer.clone();
        connections.spawn(async move {
            let _slot = slot;
            let upgraded = tokio::time::timeout(
                policy.upgrade_deadline,
                tokio_tungstenite::accept_async(stream),
            )
            .await;
            let stream = match upgraded {
                Ok(Ok(stream)) => stream,
                Ok(Err(error)) => {
                    tracing::debug!(%address, %error, "direct connection failed its WebSocket upgrade");
                    return;
                }
                Err(_elapsed) => {
                    tracing::debug!(%address, "direct connection did not upgrade in time");
                    return;
                }
            };
            let (sink, source) = stream.split();
            let guard = DirectGuard::new(unauthenticated_slot, policy);
            if let Err(error) = serve_frames(
                Box::pin(sink),
                Box::pin(source),
                peer,
                Carrier::Direct,
                Some(guard),
            )
            .await
            {
                tracing::debug!(%address, error = diagnostics::chain(&error), "direct connection ended");
            }
        });
    }
}

async fn serve_local<Socket>(
    socket: tokio_tungstenite::WebSocketStream<Socket>,
    peer: Peer,
) -> Result<(), ServeChannelError>
where
    Socket: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let (sink, mut source) = socket.split();
    let mut sink: WsSink = Box::pin(sink);
    let hello = loop {
        match source.next().await {
            None => return Ok(()),
            Some(message) => {
                match message.map_err(|source| ServeChannelError::Read(Box::new(source)))? {
                    Ws::Text(text) => break text,
                    Ws::Ping(_) | Ws::Pong(_) | Ws::Frame(_) => {}
                    Ws::Close(_) => return Ok(()),
                    Ws::Binary(_) => return Err(ServeChannelError::LocalHelloMissing),
                }
            }
        }
    };
    let hello: HelloFrame = serde_json::from_str(&hello).map_err(ServeChannelError::LocalHello)?;
    if hello.v != PROTOCOL_VERSION {
        return Err(ServeChannelError::LocalVersion { version: hello.v });
    }
    send_control(
        &mut sink,
        "ready",
        &ServerFrame::Ready {
            role: RelayRole::Client,
            forge_online: true,
            quota_remaining_bytes: u64::MAX,
            hop: RelayHop::Local,
        },
    )
    .await?;
    let ticket = DirectTicketHash::from_ticket(&hello.ticket);
    serve_frames(
        sink,
        Box::pin(source),
        peer,
        Carrier::LocalClient(ticket),
        None,
    )
    .await
}

async fn next_ping(pings: &mut Option<tokio::time::Interval>) {
    match pings {
        Some(pings) => {
            pings.tick().await;
        }
        None => std::future::pending().await,
    }
}

async fn next_deadline(deadline: Option<tokio::time::Instant>) {
    match deadline {
        Some(deadline) => tokio::time::sleep_until(deadline).await,
        None => std::future::pending().await,
    }
}

enum InboundAction {
    Continue,
    Close,
}

async fn handle_ws_message(
    message: Ws,
    carrier: Carrier,
    sink: &mut WsSink,
    connection: &mut Connection,
    direct: &mut Option<DirectGuard>,
) -> Result<InboundAction, ServeChannelError> {
    match message {
        Ws::Text(text) => match carrier {
            Carrier::Relay if text.as_str() == RELAY_PONG => {}
            Carrier::Relay => handle_control(&text, sink, connection).await?,
            Carrier::LocalClient(_) | Carrier::Direct if text.as_str() == RELAY_PING => {
                sink.send(Ws::Text(RELAY_PONG.into()))
                    .await
                    .map_err(|source| ServeChannelError::Send {
                        frame: "pong",
                        source: Box::new(source),
                    })?;
            }
            Carrier::LocalClient(_) => return Err(ServeChannelError::LocalControl),
            Carrier::Direct | Carrier::Punched => return Err(ServeChannelError::DirectControl),
        },
        Ws::Binary(bytes) => {
            let frame = Frame::decode(&bytes).map_err(ServeChannelError::Decode)?;
            handle_frame(frame, sink, connection).await?;
        }
        Ws::Ping(data) => {
            sink.send(Ws::Pong(data))
                .await
                .map_err(|source| ServeChannelError::Send {
                    frame: "pong",
                    source: Box::new(source),
                })?;
        }
        Ws::Close(Some(frame)) if carrier == Carrier::Relay => {
            return Err(ServeChannelError::Closed(RelayClose::from_code(u16::from(
                frame.code,
            ))));
        }
        Ws::Close(_) => return Ok(InboundAction::Close),
        Ws::Pong(_) => {
            if let Some(guard) = direct.as_mut() {
                guard.saw_pong();
            }
        }
        Ws::Frame(_) => {}
    }
    Ok(InboundAction::Continue)
}

async fn serve_frames(
    mut sink: WsSink,
    mut source: WsSource,
    peer: Peer,
    carrier: Carrier,
    mut direct: Option<DirectGuard>,
) -> Result<(), ServeChannelError> {
    let (stream_tx, mut stream_rx) = tokio::sync::mpsc::channel::<(ChannelId, StreamMsg)>(256);
    let mut connection = Connection {
        carrier,
        channels: HashMap::new(),
        reassembly: Reassembly::new(),
        admissions: tokio::task::JoinSet::new(),
        outside: tokio::task::JoinSet::new(),
        outbound: Outbound {
            tx: stream_tx,
            budget: Arc::new(tokio::sync::Semaphore::new(QUEUED_BYTES)),
        },
        peer,
    };
    let ping_interval = match carrier {
        Carrier::Relay => Some(RELAY_PING_INTERVAL),
        Carrier::Direct => Some(
            direct
                .as_ref()
                .map_or(RELAY_PING_INTERVAL, |guard| guard.ping_interval),
        ),
        Carrier::LocalClient(_) | Carrier::Punched => None,
    };
    let mut pings = match ping_interval {
        Some(interval) => {
            let mut pings = tokio::time::interval(interval);
            pings.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            pings.tick().await;
            Some(pings)
        }
        None => None,
    };

    loop {
        let auth_deadline = direct.as_ref().and_then(DirectGuard::auth_deadline);
        let pong_deadline = direct.as_ref().and_then(|guard| guard.pong_deadline);
        tokio::select! {
            () = next_deadline(auth_deadline) => return Err(ServeChannelError::DirectAuthTimeout),
            () = next_deadline(pong_deadline) => return Err(ServeChannelError::DirectPongTimeout),
            message = source.next() => {
                let Some(message) = message else { break };
                let message = message.map_err(|source| ServeChannelError::Read(Box::new(source)))?;
                if matches!(
                    handle_ws_message(message, carrier, &mut sink, &mut connection, &mut direct).await?,
                    InboundAction::Close
                ) {
                    break;
                }
            }
            () = next_ping(&mut pings) => {
                let ping = match carrier {
                    Carrier::Relay | Carrier::LocalClient(_) => Ws::Text(RELAY_PING.into()),
                    Carrier::Direct => {
                        if let Some(guard) = direct.as_mut() {
                            guard.expect_pong();
                        }
                        Ws::Ping(Vec::new().into())
                    }
                    Carrier::Punched => continue,
                };
                sink.send(ping).await.map_err(|source| ServeChannelError::Send {
                    frame: "ping",
                    source: Box::new(source),
                })?;
            }
            Some((channel, msg)) = stream_rx.recv() => {
                if let Err(error) = handle_stream_msg(channel, msg, &mut connection.channels, &mut sink).await {
                    tracing::debug!(%channel, error = diagnostics::chain(&error), "Relay channel failed");
                    close_channel(channel, "channel-failed", &mut connection, &mut sink).await?;
                }
            }
            Some(answered) = connection.outside.join_next(), if !connection.outside.is_empty() => {
                let reply = answered.expect("invariant: a connected app's call never panics and is only aborted with its connection");
                send_control(&mut sink, "mcp_reply", &reply).await?;
            }
            Some(admitted) = connection.admissions.join_next(), if !connection.admissions.is_empty() => {
                let admission = admitted.expect("invariant: client verification never panics and is only aborted with its connection");
                let channel = admission.channel;
                match admit(admission, &mut connection, &mut sink).await {
                    Ok(true) => {
                        if let Some(guard) = direct.as_mut() {
                            guard.mark_authenticated();
                        }
                    }
                    Ok(false) => {}
                    Err(error) => {
                        tracing::warn!(%channel, error = diagnostics::chain(&error), "Relay channel refused");
                        close_channel(channel, "unauthorized", &mut connection, &mut sink).await?;
                    }
                }
            }
        }
    }
    Ok(())
}

async fn send_control(
    sink: &mut WsSink,
    frame: &'static str,
    value: &(impl serde::Serialize + Sync),
) -> Result<(), ServeChannelError> {
    let text = serde_json::to_string(value)
        .map_err(|source| ServeChannelError::Encode { frame, source })?;
    sink.send(Ws::Text(text.into()))
        .await
        .map_err(|source| ServeChannelError::Send {
            frame,
            source: Box::new(source),
        })
}

async fn send_frame(
    sink: &mut WsSink,
    channel: ChannelId,
    kind: FrameKind,
    payload: Vec<u8>,
) -> Result<(), SendFrameError> {
    let frame = Frame {
        kind,
        channel,
        payload,
    };
    sink.send(Ws::Binary(frame.encode().into()))
        .await
        .map_err(|source| SendFrameError {
            channel,
            frame: kind,
            source: Box::new(source),
        })
}

async fn handle_control(
    text: &str,
    sink: &mut WsSink,
    connection: &mut Connection,
) -> Result<(), ServeChannelError> {
    match ServerFrame::read(text).map_err(ServeChannelError::Control)? {
        ServerFrame::Challenge { nonce } => {
            use base64::Engine as _;
            let signature = artisan_account::sign_relay_admission(
                &connection.peer.machine_secret,
                &connection.peer.account,
                &connection.peer.machine,
                &nonce,
            );
            send_control(
                sink,
                "authenticate",
                &AuthenticateFrame {
                    v: PROTOCOL_VERSION,
                    sig: base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(signature),
                },
            )
            .await
        }
        ServerFrame::Ready { .. } | ServerFrame::Presence { .. } => Ok(()),
        ServerFrame::Error { code, message } => Err(ServeChannelError::Refused { code, message }),
        ServerFrame::Mcp {
            id,
            connection: app,
            message,
        } => {
            let door = crate::outside::Door {
                core: connection.peer.core.clone(),
                app: connection.peer.app.clone(),
                account: connection.peer.account.clone(),
                machine: connection.peer.machine.clone(),
                secret: connection.peer.machine_secret,
            };
            connection
                .outside
                .spawn(crate::outside::answer(door, id, app, message));
            Ok(())
        }
    }
}

async fn handle_frame(
    frame: Frame,
    sink: &mut WsSink,
    connection: &mut Connection,
) -> Result<(), ServeChannelError> {
    let channel = frame.channel;
    match frame.kind {
        FrameKind::Open => {
            let admission = connection.carrier.admission(channel, &frame.payload)?;
            connection.forget(channel);
            let ctx = ChannelCtx {
                account: connection.peer.account.clone(),
                machine: connection.peer.machine.clone(),
                channel: channel.to_string(),
            };
            let noise = NoiseChannel::responder(&fresh_static(channel)?, None, ctx)?;
            connection.channels.insert(
                channel,
                Channel {
                    instance: next_channel_instance(),
                    noise,
                    client: Client::Awaiting(admission),
                    stream: None,
                    stream_encoder: None,
                    requests: tokio::task::JoinSet::new(),
                },
            );
        }
        FrameKind::Close => connection.forget(channel),
        FrameKind::Noise => {
            if !connection.channels.contains_key(&channel) {
                close_channel(channel, "unknown-channel", connection, sink).await?;
                return Ok(());
            }
            if let Err(error) =
                handle_channel_bytes(channel, &frame.payload, connection, sink).await
            {
                tracing::debug!(%channel, error = diagnostics::chain(&error), "Relay channel failed");
                close_channel(channel, "channel-failed", connection, sink).await?;
            }
        }
    }
    Ok(())
}

fn next_channel_instance() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static INSTANCES: AtomicU64 = AtomicU64::new(1);
    INSTANCES.fetch_add(1, Ordering::Relaxed)
}

async fn close_channel(
    channel: ChannelId,
    reason: &'static str,
    connection: &mut Connection,
    sink: &mut WsSink,
) -> Result<(), SendFrameError> {
    tracing::debug!(%channel, reason, "closing Relay channel");
    connection.forget(channel);
    send_frame(sink, channel, FrameKind::Close, Vec::new()).await
}

fn fresh_static(channel: ChannelId) -> Result<[u8; 32], ServeChannelError> {
    let mut secret = [0_u8; 32];
    getrandom::fill(&mut secret)
        .map_err(|source| ServeChannelError::StaticKey { channel, source })?;
    Ok(secret)
}

async fn handle_channel_bytes(
    id: ChannelId,
    raw: &[u8],
    connection: &mut Connection,
    sink: &mut WsSink,
) -> Result<(), ChannelError> {
    let channel = connection
        .channels
        .get_mut(&id)
        .ok_or(ChannelError::Unknown { channel: id })?;
    if channel.noise.phase() == Phase::Handshake {
        channel.noise.receive_handshake_message(raw)?;
        if channel.noise.phase() == Phase::Handshake {
            let mut reply = Vec::new();
            channel.noise.next_handshake_message(&mut reply)?;
            send_frame(sink, id, FrameKind::Noise, reply).await?;
        }
        return Ok(());
    }
    match channel.client {
        Client::Awaiting(admission) => {
            let confirm = channel.noise.receive_initiator_confirm(raw)?;
            channel.noise.accept_initiator_confirm(&confirm)?;
            channel.client = Client::Verifying;
            spawn_admission(id, channel.instance, &confirm, admission, connection);
            return Ok(());
        }
        Client::Verifying => return Err(ChannelError::Unverified { channel: id }),
        Client::Verified { .. } => {}
    }
    let plaintext = channel.noise.receive_data(raw)?;
    if let Ok(chunk) = artisan_api::TunnelChunk::from_slice(&plaintext) {
        if let Some(reassembled) = connection.reassembly.feed(&id.to_string(), &chunk)? {
            dispatch_app_bytes(id, &reassembled, connection, sink).await?;
        }
        return Ok(());
    }
    dispatch_app_bytes(id, &plaintext, connection, sink).await
}

fn spawn_admission(
    channel: ChannelId,
    instance: u64,
    confirm: &InitiatorConfirm,
    admission: PeerAdmission,
    connection: &mut Connection,
) {
    let core = connection.peer.core.clone();
    let machine = connection.peer.machine.clone();
    let secret = connection.peer.machine_secret;
    let client_key = *confirm.client_key();
    connection.admissions.spawn(async move {
        let verified = core
            .verify_relay_peer(&machine, &secret, &client_key, admission)
            .await
            .map_err(|source| ChannelError::Peer { channel, source });
        Admission {
            channel,
            instance,
            verified,
        }
    });
}

async fn admit(
    admission: Admission,
    connection: &mut Connection,
    sink: &mut WsSink,
) -> Result<bool, ChannelError> {
    let id = admission.channel;
    let Some(channel) = connection
        .channels
        .get_mut(&id)
        .filter(|channel| channel.instance == admission.instance)
    else {
        tracing::debug!(channel = %id, "Relay channel closed while Core confirmed its client");
        return Ok(false);
    };
    let peer = admission.verified?;
    if peer.account_id != connection.peer.account {
        return Err(ChannelError::ForeignAccount {
            channel: id,
            admitted: peer.account_id,
            expected: connection.peer.account.clone(),
        });
    }
    let reply = channel
        .noise
        .emit_responder_confirm(&connection.peer.machine_secret)?;
    channel.client = Client::Verified {
        remote_desktop: peer.remote_desktop,
        account: peer.account_id,
    };
    send_frame(sink, id, FrameKind::Noise, reply).await?;
    Ok(true)
}

async fn dispatch_app_bytes(
    id: ChannelId,
    plaintext: &[u8],
    connection: &mut Connection,
    sink: &mut WsSink,
) -> Result<(), ChannelError> {
    let request = match serde_json::from_slice::<artisan_api::TunnelRequest>(plaintext) {
        Ok(request) => request,
        Err(error) => {
            let response = artisan_api::TunnelResponse::error(
                "?",
                400,
                &format!("tunneled call is not a request: {error}"),
            );
            send_response(id, &response, &mut connection.channels, sink).await?;
            return Ok(());
        }
    };
    match request.method.as_str() {
        artisan_api::METHOD_SUBSCRIBE => subscribe(id, &request, connection, sink).await,
        artisan_account::punch::METHOD => punch(id, request, connection, sink).await,
        artisan_api::METHOD_UNSUBSCRIBE => {
            let existed = connection.channels.get_mut(&id).is_some_and(|channel| {
                channel.stream_encoder = None;
                channel.stream.take().is_some()
            });
            let response = artisan_api::TunnelResponse::ok(
                &request.id,
                serde_json::json!({"unsubscribed": existed}),
            );
            send_response(id, &response, &mut connection.channels, sink).await
        }
        _ => {
            let channel = connection
                .channels
                .get_mut(&id)
                .ok_or(ChannelError::Unknown { channel: id })?;
            let Client::Verified {
                account,
                remote_desktop,
            } = &channel.client
            else {
                unreachable!(
                    "invariant: channel {id} dispatches calls only once Core confirmed its client"
                )
            };
            let auth = crate::routes::TunnelAuth {
                account: account.clone(),
            };
            let router = crate::routes::router(connection.peer.app.clone()).layer(axum::Extension(
                crate::desktop::Access::for_tunnel(
                    connection.carrier == Carrier::Relay,
                    *remote_desktop,
                ),
            ));
            let outbound = connection.outbound.clone();
            let request_id = request.id.clone();
            let (clean_path, compress) = strip_zstd_query(&request.path);
            let (clean_path, raw) = strip_flag(&clean_path, artisan_api::RAW_QUERY);
            let mut clean_request = request;
            clean_request.path = clean_path;
            let started = start_request(channel, async move {
                let bytes = match answer_request(&clean_request, &router, auth).await {
                    Answered::Bytes {
                        status: 200, bytes, ..
                    } if raw => artisan_api::raw_answer(&clean_request.id, &bytes),
                    answered @ (Answered::Response(_) | Answered::Bytes { .. }) => {
                        let response = answered.into_response(&clean_request.id);
                        let bytes = serde_json::to_vec(&response)
                            .expect("invariant: a tunneled response is plain JSON");
                        maybe_compress_unary(bytes, compress)
                    }
                };
                if !outbound.send_unary(id, bytes).await {
                    tracing::debug!(channel = %id, request = %clean_request.id, "the Relay connection closed before the response");
                }
            });
            if started {
                return Ok(());
            }
            let response = artisan_api::TunnelResponse::error(
                &request_id,
                429,
                "too many requests in flight on this channel; wait for one to finish",
            );
            send_response(id, &response, &mut connection.channels, sink).await
        }
    }
}

async fn punch(
    id: ChannelId,
    request: artisan_api::TunnelRequest,
    connection: &mut Connection,
    sink: &mut WsSink,
) -> Result<(), ChannelError> {
    let peer = connection.peer.clone();
    let channel = connection
        .channels
        .get_mut(&id)
        .ok_or(ChannelError::Unknown { channel: id })?;
    let Client::Verified { .. } = &channel.client else {
        unreachable!("invariant: channel {id} dispatches calls only once Core confirmed its client")
    };
    let outbound = connection.outbound.clone();
    let request_id = request.id.clone();
    let offer = request
        .body
        .map(serde_json::from_value::<artisan_account::punch::PunchOffer>);
    let started = start_request(channel, async move {
        let response = match offer {
            Some(Ok(offer)) => match crate::punch::open(offer, &peer.stun_server).await {
                Ok(opened) => {
                    let answer = serde_json::to_value(&opened.answer)
                        .expect("invariant: a punch answer is plain JSON");
                    let stop = peer.app.shutdown.clone();
                    let tasks = peer.app.tasks.clone();
                    tasks.spawn(stop.run_until_cancelled_owned(serve_punched(opened, peer)));
                    artisan_api::TunnelResponse::ok(&request.id, answer)
                }
                Err(error) => {
                    tracing::warn!(channel = %id, error = diagnostics::chain(&error), "couldn't punch a path");
                    artisan_api::TunnelResponse::error(
                        &request.id,
                        502,
                        &diagnostics::chain(&error),
                    )
                }
            },
            Some(Err(error)) => artisan_api::TunnelResponse::error(
                &request.id,
                400,
                &format!("the body is not a punch offer: {error}"),
            ),
            None => artisan_api::TunnelResponse::error(&request.id, 400, "a punch needs an offer"),
        };
        let bytes =
            serde_json::to_vec(&response).expect("invariant: a tunneled response is plain JSON");
        if !outbound.send_unary(id, bytes).await {
            tracing::debug!(channel = %id, request = %request.id, "the connection closed before the punch answer");
        }
    });
    if started {
        return Ok(());
    }
    let response = artisan_api::TunnelResponse::error(
        &request_id,
        429,
        "too many requests in flight on this channel; wait for one to finish",
    );
    send_response(id, &response, &mut connection.channels, sink).await
}

fn serve_punched(
    opened: crate::punch::Opened,
    peer: Peer,
) -> futures::future::BoxFuture<'static, ()> {
    Box::pin(async move {
        let crate::punch::Opened {
            endpoint, _slot, ..
        } = opened;
        let incoming = match tokio::time::timeout(PUNCH_ACCEPT_WINDOW, endpoint.accept()).await {
            Ok(Some(incoming)) => incoming,
            Ok(None) => return,
            Err(_elapsed) => {
                tracing::debug!(machine = %peer.machine, "no Editor arrived on the punched path");
                return;
            }
        };
        let address = incoming.remote_address();
        let connection = match incoming.await {
            Ok(connection) => connection,
            Err(error) => {
                tracing::debug!(%address, %error, "the punched QUIC handshake failed");
                return;
            }
        };
        tracing::info!(machine = %peer.machine, %address, "an Editor connected over a punched path");
        let mut streams = tokio::task::JoinSet::new();
        loop {
            let (send, recv) = tokio::select! {
                Some(_) = streams.join_next(), if !streams.is_empty() => continue,
                accepted = connection.accept_bi() => match accepted {
                    Ok(stream) => stream,
                    Err(error) => {
                        tracing::debug!(%address, %error, "the punched path closed");
                        break;
                    }
                },
            };
            if streams.len() >= DIRECT_CONNECTIONS {
                tracing::warn!(%address, limit = DIRECT_CONNECTIONS, "refused a punched channel over the limit");
                continue;
            }
            let peer = peer.clone();
            streams.spawn(async move {
                let (sink, source) = quic_frames(send, recv);
                if let Err(error) = serve_frames(sink, source, peer, Carrier::Punched, None).await {
                    tracing::debug!(%address, error = diagnostics::chain(&error), "punched channel ended");
                }
            });
        }
        endpoint.wait_idle().await;
    })
}

fn quic_frames(send: quinn::SendStream, recv: quinn::RecvStream) -> (WsSink, WsSource) {
    let sink = futures::sink::unfold(send, |mut send, message: Ws| async move {
        if let Ws::Binary(bytes) = message {
            artisan_account::punch::write_frame(&mut send, &bytes)
                .await
                .map_err(|error| WsError::Io(std::io::Error::other(error)))?;
        }
        Ok::<_, WsError>(send)
    });
    let source = futures::stream::unfold(Some(recv), |recv| async move {
        let mut recv = recv?;
        match artisan_account::punch::read_frame(&mut recv).await {
            Ok(Some(bytes)) => Some((Ok(Ws::Binary(bytes.into())), Some(recv))),
            Ok(None) => None,
            Err(error) => Some((Err(WsError::Io(std::io::Error::other(error))), None)),
        }
    });
    (Box::pin(sink), Box::pin(source))
}

fn start_request(
    channel: &mut Channel,
    request: impl Future<Output = ()> + Send + 'static,
) -> bool {
    while channel.requests.try_join_next().is_some() {}
    if channel.requests.len() >= CHANNEL_REQUESTS {
        return false;
    }
    channel.requests.spawn(request);
    true
}

async fn subscribe(
    id: ChannelId,
    request: &artisan_api::TunnelRequest,
    connection: &mut Connection,
    sink: &mut WsSink,
) -> Result<(), ChannelError> {
    let channels = &mut connection.channels;
    let (clean_path, compress) = strip_zstd_query(&request.path);
    let Some(since) = crate::events::Since::from_events_path(&clean_path) else {
        let response = artisan_api::TunnelResponse::error(&request.id, 400, "bad subscribe path");
        return send_response(id, &response, channels, sink).await;
    };
    if channels
        .get(&id)
        .is_some_and(|channel| channel.stream.is_some())
    {
        let response = artisan_api::TunnelResponse::error(
            &request.id,
            409,
            "one stream per channel; open another channel",
        );
        return send_response(id, &response, channels, sink).await;
    }
    let response = artisan_api::TunnelResponse::ok(
        &request.id,
        serde_json::json!({"$stream": {"stream": id.to_string()}, "views": true, "push": true}),
    );
    send_response(id, &response, channels, sink).await?;
    let generation = next_transfer_id();
    let events = TunnelSink {
        generation,
        channel: id,
        outbound: connection.outbound.clone(),
    };
    let app = connection.peer.app.clone();
    let tx = connection.outbound.tx.clone();
    let pump = tokio::spawn(async move {
        tokio::select! {
            forwarded = crate::events::forward(&app, &since, &events) => {
                if let Err(error) = forwarded {
                    tracing::debug!(channel = %id, error = diagnostics::chain(&error), "tunneled event stream ended");
                }
            }
            () = events.beat(since.heartbeat()) => {}
        }
        if tx
            .send((
                id,
                StreamMsg::End {
                    generation,
                    reason: "closed",
                },
            ))
            .await
            .is_err()
        {
            tracing::debug!(channel = %id, "the Relay connection closed before the stream's end");
        }
    });
    let channel = channels
        .get_mut(&id)
        .ok_or(ChannelError::Unknown { channel: id })?;
    channel.stream = Some(Stream {
        generation,
        _pump: tokio_util::task::AbortOnDropHandle::new(pump),
    });
    channel.stream_encoder = compress.then(|| {
        zstd::stream::write::Encoder::new(Vec::new(), 3)
            .expect("invariant: zstd level 3 encoder always initializes")
    });
    Ok(())
}

fn next_transfer_id() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static IDS: AtomicU64 = AtomicU64::new(1);
    IDS.fetch_add(1, Ordering::Relaxed)
}

async fn handle_stream_msg(
    id: ChannelId,
    msg: StreamMsg,
    channels: &mut HashMap<ChannelId, Channel>,
    sink: &mut WsSink,
) -> Result<(), ChannelError> {
    let Some(channel) = channels.get_mut(&id) else {
        tracing::debug!(channel = %id, "dropped stream output for a closed Relay channel");
        return Ok(());
    };
    match msg {
        StreamMsg::Unary(Charged { bytes, .. }) => send_payload(id, &bytes, channel, sink).await,
        StreamMsg::Event { generation, .. } | StreamMsg::End { generation, .. }
            if channel
                .stream
                .as_ref()
                .is_none_or(|stream| stream.generation != generation) =>
        {
            tracing::trace!(%id, generation, "discarding output from a replaced subscription");
            Ok(())
        }
        StreamMsg::Event {
            frame: Charged { bytes, .. },
            ..
        } => send_stream_frame(id, &bytes, channel, sink).await,
        StreamMsg::End { reason, .. } => {
            let bytes = serde_json::to_vec(
                &serde_json::json!({"$event": {"stream": id.to_string(), "end": reason}}),
            )
            .map_err(|source| ChannelError::Encode {
                channel: id,
                what: "stream end",
                source,
            })?;
            let result = send_stream_frame(id, &bytes, channel, sink).await;
            channel.stream = None;
            channel.stream_encoder = None;
            result
        }
    }
}

async fn send_stream_frame(
    id: ChannelId,
    bytes: &[u8],
    channel: &mut Channel,
    sink: &mut WsSink,
) -> Result<(), ChannelError> {
    if let Some(encoder) = channel.stream_encoder.as_mut() {
        let len = u32::try_from(bytes.len())
            .expect("invariant: a stream frame fits the 64 MiB tunnel budget");
        encoder
            .write_all(&len.to_be_bytes())
            .expect("invariant: writing to an in-memory zstd stream never fails");
        encoder
            .write_all(bytes)
            .expect("invariant: writing to an in-memory zstd stream never fails");
        encoder
            .flush()
            .expect("invariant: flushing an in-memory zstd stream never fails");
        let compressed = std::mem::take(encoder.get_mut());
        let mut frame = Vec::with_capacity(1 + compressed.len());
        frame.push(STREAM_ZSTD_PREFIX);
        frame.extend_from_slice(&compressed);
        return send_payload(id, &frame, channel, sink).await;
    }
    send_payload(id, bytes, channel, sink).await
}

fn strip_zstd_query(path: &str) -> (String, bool) {
    strip_flag(path, "zstd=1")
}

fn strip_flag(path: &str, flag: &str) -> (String, bool) {
    let Some((base, query)) = path.split_once('?') else {
        return (path.to_owned(), false);
    };
    let mut found = false;
    let remaining: Vec<&str> = query
        .split('&')
        .filter(|pair| {
            if *pair == flag {
                found = true;
                false
            } else {
                !pair.is_empty()
            }
        })
        .collect();
    if !found {
        return (path.to_owned(), false);
    }
    if remaining.is_empty() {
        (base.to_owned(), true)
    } else {
        (format!("{base}?{}", remaining.join("&")), true)
    }
}

fn maybe_compress_unary(bytes: Vec<u8>, compress: bool) -> Vec<u8> {
    if !compress || bytes.len() < RELAY_COMPRESS_MIN_BYTES {
        return bytes;
    }
    let mut encoder = zstd::stream::write::Encoder::new(Vec::new(), 3)
        .expect("invariant: zstd level 3 encoder always initializes");
    encoder
        .write_all(&bytes)
        .expect("invariant: writing to an in-memory zstd encoder never fails");
    let compressed = encoder
        .finish()
        .expect("invariant: finishing an in-memory zstd encoder never fails");
    if compressed.len() < bytes.len() {
        compressed
    } else {
        bytes
    }
}

async fn send_response(
    id: ChannelId,
    response: &artisan_api::TunnelResponse,
    channels: &mut HashMap<ChannelId, Channel>,
    sink: &mut WsSink,
) -> Result<(), ChannelError> {
    let bytes = serde_json::to_vec(response).map_err(|source| ChannelError::Encode {
        channel: id,
        what: "tunneled response",
        source,
    })?;
    let channel = channels
        .get_mut(&id)
        .ok_or(ChannelError::Unknown { channel: id })?;
    send_payload(id, &bytes, channel, sink).await
}

async fn send_payload(
    id: ChannelId,
    bytes: &[u8],
    channel: &mut Channel,
    sink: &mut WsSink,
) -> Result<(), ChannelError> {
    if bytes.len() <= artisan_api::TUNNEL_PLAINTEXT_BUDGET {
        let sealed = channel.noise.seal(bytes)?;
        return Ok(send_frame(sink, id, FrameKind::Noise, sealed).await?);
    }
    if artisan_api::is_raw_answer(bytes) {
        for part in artisan_api::RawPart::split(next_transfer_id(), bytes) {
            let sealed = channel.noise.seal(&part.encode())?;
            send_frame(sink, id, FrameKind::Noise, sealed).await?;
        }
        return Ok(());
    }
    let transfer = format!("{id}:{}", next_transfer_id());
    let mut chunk = Vec::with_capacity(artisan_api::TUNNEL_PLAINTEXT_BUDGET);
    for index in 0..artisan_api::chunk_count(bytes.len()) {
        artisan_api::TunnelChunk::write_json(&mut chunk, &transfer, bytes, index).map_err(
            |source| ChannelError::Encode {
                channel: id,
                what: "tunnel chunk",
                source,
            },
        )?;
        let sealed = channel.noise.seal(&chunk)?;
        send_frame(sink, id, FrameKind::Noise, sealed).await?;
    }
    Ok(())
}

enum Answered {
    Response(artisan_api::TunnelResponse),
    Bytes {
        status: u16,
        mime: String,
        bytes: axum::body::Bytes,
    },
}

impl Answered {
    fn into_response(self, id: &str) -> artisan_api::TunnelResponse {
        use base64::Engine as _;
        use serde_json::Value;
        let (status, mime, bytes) = match self {
            Self::Response(response) => return response,
            Self::Bytes {
                status,
                mime,
                bytes,
            } => (status, mime, bytes),
        };
        let b64u = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(&bytes);
        let envelope = Value::from_iter([
            ("content_type", Value::String(mime.clone())),
            ("b64u", Value::String(b64u)),
        ]);
        artisan_api::TunnelResponse {
            id: id.to_owned(),
            status,
            body: Value::from_iter([(artisan_api::BYTES_ENVELOPE_KEY, envelope)]),
            content_type: Some(mime),
        }
    }
}

pub(crate) async fn dispatch_request(
    request: &artisan_api::TunnelRequest,
    app: &axum::Router,
    auth: crate::routes::TunnelAuth,
) -> artisan_api::TunnelResponse {
    answer_request(request, app, auth)
        .await
        .into_response(&request.id)
}

async fn answer_request(
    request: &artisan_api::TunnelRequest,
    app: &axum::Router,
    auth: crate::routes::TunnelAuth,
) -> Answered {
    use serde_json::Value;
    use tower::ServiceExt as _;
    let method = match request.method.as_str() {
        "GET" => axum::http::Method::GET,
        "POST" => axum::http::Method::POST,
        "PUT" => axum::http::Method::PUT,
        "PATCH" => axum::http::Method::PATCH,
        "DELETE" => axum::http::Method::DELETE,
        _ => {
            return Answered::Response(artisan_api::TunnelResponse::error(
                &request.id,
                400,
                "bad tunneled method",
            ));
        }
    };
    if request.path == "/events" || request.path.starts_with("/events?") {
        return Answered::Response(artisan_api::TunnelResponse::error(
            &request.id,
            400,
            "subscribe to /events with SUBSCRIBE on its own channel",
        ));
    }
    let (content_type, bytes) = match artisan_api::request_body_bytes(request.body.as_ref()) {
        Ok(body) => body,
        Err(error) => {
            return Answered::Response(artisan_api::TunnelResponse::error(
                &request.id,
                400,
                &format!("bad tunneled body: {}", diagnostics::chain(&error)),
            ));
        }
    };
    let http_request = axum::http::Request::builder()
        .method(method)
        .uri(&request.path)
        .header("content-type", content_type)
        .body(axum::body::Body::from(bytes));
    let mut http_request = match http_request {
        Ok(http_request) => http_request,
        Err(error) => {
            return Answered::Response(artisan_api::TunnelResponse::error(
                &request.id,
                400,
                &format!("bad tunneled call: {}", diagnostics::chain(&error)),
            ));
        }
    };
    http_request.extensions_mut().insert(auth);
    let Ok(response) = app.clone().oneshot(http_request).await;
    let status = response.status().as_u16();
    let mime = response
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_owned();
    let bytes = match axum::body::to_bytes(response.into_body(), artisan_api::TUNNEL_BODY_MAX_BYTES)
        .await
    {
        Ok(bytes) => bytes,
        Err(error) => {
            return Answered::Response(artisan_api::TunnelResponse::error(
                &request.id,
                502,
                &format!("read the Forge response: {error}"),
            ));
        }
    };
    if mime
        .split(';')
        .next()
        .is_some_and(|kind| kind.trim().eq_ignore_ascii_case("application/json"))
        && let Ok(body) = serde_json::from_slice::<Value>(&bytes)
    {
        return Answered::Response(artisan_api::TunnelResponse {
            id: request.id.clone(),
            status,
            body,
            content_type: None,
        });
    }
    Answered::Bytes {
        status,
        mime,
        bytes,
    }
}

#[cfg(test)]
#[path = "../tests/relay.rs"]
pub(crate) mod relay_tests;

#[cfg(test)]
#[path = "../tests/relay/unit.rs"]
pub(crate) mod tests;
