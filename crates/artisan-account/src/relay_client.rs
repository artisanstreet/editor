use std::collections::VecDeque;
use std::io::Write as _;
use std::sync::Arc;
use std::time::Duration;

use artisan_api::{
    ApiError, Envelope, ErrorCode, Reassembly, ReassemblyError, StreamEvent, StreamStart,
    TunnelChunk, TunnelRequest, TunnelResponse,
};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
#[cfg(not(target_arch = "wasm32"))]
use futures::{SinkExt as _, StreamExt as _};
use serde::Deserialize;
use tokio::sync::mpsc;
#[cfg(not(target_arch = "wasm32"))]
use tokio_tungstenite::tungstenite::{self, Message as Ws};
use tokio_util::sync::CancellationToken;

use crate::ids::is_valid_id;
use crate::{
    AuthenticateFrame, ChannelCtx, ChannelId, CoreSessionClient, Frame, FrameError, FrameKind,
    HelloFrame, MachineKeyError, MachineKeypair, NoiseChannel, NoiseError, PROTOCOL_VERSION,
    RelayErrorCode, RelayHop, ServerFrame, SessionToken, network::NetworkError,
    network::RelayTicket, sign_relay_admission,
};

#[cfg(target_arch = "wasm32")]
mod browser;
mod close;
mod fleet;
#[cfg(target_arch = "wasm32")]
use artisan_runtime::timeout as with_deadline;
#[cfg(target_arch = "wasm32")]
use browser::{SocketCause, begin_socket};
use close::RedialGate;
pub use close::{HELD_REDIAL, Redial, RelayClose};
pub use fleet::Fleet;
#[cfg(not(target_arch = "wasm32"))]
use tokio::time::timeout as with_deadline;
#[cfg(not(target_arch = "wasm32"))]
type SocketCause = tungstenite::Error;

const OPEN_DEADLINE: Duration = Duration::from_secs(30);
const EXCHANGE_DEADLINE: Duration = Duration::from_secs(30);
const PING_INTERVAL: Duration = Duration::from_secs(25);
const RELAY_PING: &str = "ping";
const RELAY_PONG: &str = "pong";
const ZSTD_MAGIC: [u8; 4] = [0x28, 0xB5, 0x2F, 0xFD];
const STREAM_ZSTD_PREFIX: u8 = 0x01;
const MAX_DECOMPRESSED_BYTES: usize = 48 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum ConnectRelayError {
    #[error("decode the Forge's enrolled key")]
    ForgeKey(#[source] base64::DecodeError),
    #[error("the Forge's enrolled key has {bytes} bytes, not 32")]
    ForgeKeyLength { bytes: usize },
    #[error("open the unary Relay channel")]
    Open(#[source] OpenChannelError),
}

#[derive(Debug, thiserror::Error)]
#[error("open a {prefix} Relay channel")]
pub struct OpenChannelError {
    prefix: &'static str,
    #[source]
    failure: OpenFailure,
}

#[derive(Debug, thiserror::Error)]
pub enum OpenFailure {
    #[error("open the shared Relay connection")]
    Fleet(#[source] Arc<Self>),
    #[error("redial suspended because {0}")]
    Deferred(RelayClose),
    #[error("make a connection key")]
    Key(#[source] MachineKeyError),
    #[error("get a Relay ticket")]
    Ticket(#[source] NetworkError),
    #[error("the Relay did not open the channel within 30 seconds")]
    TimedOut,
    #[error("read random bytes")]
    Random(#[source] getrandom::Error),
    #[error("the Relay route {account}/{machine} is not valid")]
    Route { account: String, machine: String },
    #[error("the Relay URL {url} is not ws(s):// or http(s)://")]
    RelayUrl { url: String },
    #[error("connect to the Relay at {url}")]
    Connect {
        url: String,
        #[source]
        source: SocketCause,
    },
    #[error("talk to the Relay")]
    Socket(#[source] SocketError),
    #[error("the Relay sent a frame for channel {channel} before admitting this socket")]
    Admission { channel: ChannelId },
    #[error("start the Noise session")]
    Noise(#[source] NoiseError),
    #[error("shake hands with the Forge")]
    Handshake(#[source] ExchangeError),
    #[cfg(not(target_arch = "wasm32"))]
    #[error("open a stream on the punched path to {forge}")]
    Punched {
        forge: std::net::SocketAddr,
        #[source]
        source: quinn::ConnectionError,
    },
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, thiserror::Error)]
pub enum PunchUpgradeError {
    #[error("learn this computer's public UDP address")]
    Reflect(#[source] crate::punch::ReflectError),
    #[error("ask the Forge to punch a path")]
    Ask(#[source] RelayCallError),
    #[error("read the Forge's punch answer")]
    Answer(#[source] serde_json::Error),
    #[error("the Forge offered no address to punch toward")]
    NoCandidate,
    #[error(transparent)]
    Punch(#[from] crate::punch::PunchError),
    #[error(transparent)]
    Quic(#[from] crate::punch::QuicConfigError),
    #[error("start QUIC toward {forge}")]
    Connect {
        forge: std::net::SocketAddr,
        #[source]
        source: quinn::ConnectError,
    },
    #[error("finish the QUIC handshake with {forge}")]
    Handshake {
        forge: std::net::SocketAddr,
        #[source]
        source: quinn::ConnectionError,
    },
    #[error("the QUIC handshake with {forge} didn't finish in time")]
    TimedOut { forge: std::net::SocketAddr },
    #[error("open a channel over the punched path to {forge}")]
    Open {
        forge: std::net::SocketAddr,
        #[source]
        source: Box<OpenChannelError>,
    },
}

#[derive(Debug, thiserror::Error)]
#[error("{method} {path} over the Relay")]
pub struct RelayCallError {
    pub method: String,
    pub path: String,
    #[source]
    pub failure: Box<CallFailure>,
}

#[derive(Debug, thiserror::Error)]
pub enum CallFailure {
    #[error("the Relay connection closed")]
    Closed,
    #[error("open a channel for the call")]
    Open(#[source] OpenChannelError),
    #[error("exchange the call with the Forge")]
    Exchange(#[source] ExchangeError),
    #[error("the Forge did not answer within 30 seconds")]
    TimedOut,
    #[error("the Forge refused the call")]
    Refused(#[source] ApiError),
    #[error("read the Forge's answer")]
    Decode(#[source] serde_json::Error),
    #[error("read the Forge's bytes")]
    Bytes(#[source] TunnelBytesError),
    #[error("the Forge's answer of {bytes} bytes exceeds {limit} bytes")]
    TooLarge { bytes: usize, limit: usize },
}

#[derive(Debug, thiserror::Error)]
pub enum TunnelBytesError {
    #[error("read the bytes envelope")]
    Envelope(#[source] serde_json::Error),
    #[error("decode the bytes envelope")]
    Base64(#[source] base64::DecodeError),
    #[error("encode the JSON answer")]
    Json(#[source] serde_json::Error),
}

#[derive(Debug, thiserror::Error)]
pub enum EventStreamError {
    #[error("the Relay connection closed")]
    Closed,
    #[error("read event stream {stream}")]
    Exchange {
        stream: String,
        #[source]
        source: ExchangeError,
    },
    #[error("the Forge ended event stream {stream}: {error}")]
    Ended { stream: String, error: String },
    #[error(
        "event stream {stream} sent nothing, not even a heartbeat, for {} seconds",
        silent_for.as_secs()
    )]
    Silent {
        stream: String,
        silent_for: Duration,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum ExchangeError {
    #[error("talk to the Relay")]
    Socket(#[source] SocketError),
    #[error("secure the channel")]
    Noise(#[source] NoiseError),
    #[error("the Relay sent a {kind:?} frame on channel {got} to the socket of channel {expected}")]
    StrayFrame {
        expected: ChannelId,
        got: ChannelId,
        kind: FrameKind,
    },
    #[error("the Relay sent an Open frame for channel {channel}, which this client opened")]
    StrayOpen { channel: ChannelId },
    #[error("the Relay sent a {frame} control frame on an admitted channel")]
    StrayControl { frame: &'static str },
    #[error("reassemble a chunked answer")]
    Reassembly(#[source] ReassemblyError),
    #[error("encode the tunneled call")]
    Encode(#[source] serde_json::Error),
    #[error("read the Forge's answer")]
    Answer(#[source] serde_json::Error),
    #[error("the Forge answered a plain call with raw bytes")]
    UnaskedRaw,
    #[error("the Forge sent an unreadable raw answer")]
    CorruptRaw,
    #[error("read the Forge event")]
    Event(#[source] serde_json::Error),
    #[error("decompress the Forge's tunneled payload")]
    Decompress(#[source] std::io::Error),
    #[error("the Forge's decompressed payload exceeds {limit} bytes")]
    DecompressedTooLarge { limit: usize },
    #[error("the Forge's compressed stream frame is truncated")]
    CorruptStreamFrame,
}

impl From<SocketError> for ExchangeError {
    fn from(error: SocketError) -> Self {
        Self::Socket(error)
    }
}

impl From<NoiseError> for ExchangeError {
    fn from(error: NoiseError) -> Self {
        Self::Noise(error)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SocketError {
    #[error("the Forge went offline")]
    Offline,
    #[error("the shared Relay did not answer its ping within {within:?}")]
    NoPong { within: Duration },
    #[error("the Relay sent an unexpected frame while waiting for the Forge to come online")]
    UnexpectedPresence,
    #[error("the shared Relay connection failed")]
    Fleet(#[source] Arc<Self>),
    #[error("missing or invalid Relay route prefix")]
    Route,
    #[error("Relay queue is full")]
    Full,
    #[error("decode a binary Relay frame")]
    Frame(#[source] FrameError),
    #[error("read a Relay control frame")]
    Control(#[source] serde_json::Error),
    #[error("encode a Relay frame")]
    Encode(#[source] serde_json::Error),
    #[error("the Relay connection ended")]
    Ended,
    #[error("the Forge closed channel {channel}")]
    ChannelClosed { channel: ChannelId },
    #[error("the Relay refused: {code:?} {message}")]
    Refused {
        code: RelayErrorCode,
        message: String,
    },
    #[error("send to the Relay")]
    Send(#[source] SocketCause),
    #[error("read from the Relay")]
    Read(#[source] SocketCause),
    #[error("the Relay closed the connection")]
    PeerClosed,
    #[error("the Relay closed the connection: {0}")]
    Closed(RelayClose),
    #[cfg(not(target_arch = "wasm32"))]
    #[error("send on the punched path")]
    PunchedWrite(#[source] quinn::WriteError),
    #[cfg(not(target_arch = "wasm32"))]
    #[error(transparent)]
    PunchedRead(#[from] crate::punch::ReadFrameError),
}

impl SocketError {
    #[must_use]
    pub fn relay_close(&self) -> Option<RelayClose> {
        match self {
            Self::Closed(close) => Some(*close),
            Self::Fleet(source) => source.relay_close(),
            Self::Offline
            | Self::UnexpectedPresence
            | Self::NoPong { .. }
            | Self::Route
            | Self::Full => None,
            Self::Frame(_)
            | Self::Control(_)
            | Self::Encode(_)
            | Self::Ended
            | Self::ChannelClosed { .. }
            | Self::Refused { .. }
            | Self::Send(_)
            | Self::Read(_)
            | Self::PeerClosed => None,
            #[cfg(not(target_arch = "wasm32"))]
            Self::PunchedWrite(_) | Self::PunchedRead(_) => None,
        }
    }
}

impl ExchangeError {
    #[must_use]
    pub fn relay_close(&self) -> Option<RelayClose> {
        match self {
            Self::Socket(error) => error.relay_close(),
            Self::Noise(_)
            | Self::StrayFrame { .. }
            | Self::StrayOpen { .. }
            | Self::StrayControl { .. }
            | Self::Reassembly(_)
            | Self::Encode(_)
            | Self::Answer(_)
            | Self::UnaskedRaw
            | Self::CorruptRaw
            | Self::Event(_)
            | Self::Decompress(_)
            | Self::DecompressedTooLarge { .. }
            | Self::CorruptStreamFrame => None,
        }
    }
}

impl OpenFailure {
    #[must_use]
    pub fn relay_close(&self) -> Option<RelayClose> {
        match self {
            Self::Fleet(error) => error.relay_close(),
            Self::Socket(error) => error.relay_close(),
            Self::Handshake(error) => error.relay_close(),
            Self::Ticket(error) => RelayClose::of_ticket_refusal(error),
            Self::Deferred(close) => Some(*close),
            Self::Key(_)
            | Self::TimedOut
            | Self::Random(_)
            | Self::Route { .. }
            | Self::RelayUrl { .. }
            | Self::Connect { .. }
            | Self::Admission { .. }
            | Self::Noise(_) => None,
            #[cfg(not(target_arch = "wasm32"))]
            Self::Punched { .. } => None,
        }
    }
}

impl OpenChannelError {
    #[must_use]
    pub fn relay_close(&self) -> Option<RelayClose> {
        self.failure.relay_close()
    }
}

impl ConnectRelayError {
    #[must_use]
    pub fn relay_close(&self) -> Option<RelayClose> {
        match self {
            Self::Open(error) => error.relay_close(),
            Self::ForgeKey(_) | Self::ForgeKeyLength { .. } => None,
        }
    }
}

impl CallFailure {
    #[must_use]
    pub fn relay_close(&self) -> Option<RelayClose> {
        match self {
            Self::Open(error) => error.relay_close(),
            Self::Exchange(error) => error.relay_close(),
            Self::Closed
            | Self::TimedOut
            | Self::Refused(_)
            | Self::Decode(_)
            | Self::Bytes(_)
            | Self::TooLarge { .. } => None,
        }
    }
}

impl RelayCallError {
    #[must_use]
    pub fn relay_close(&self) -> Option<RelayClose> {
        self.failure.relay_close()
    }
}

impl EventStreamError {
    #[must_use]
    pub fn relay_close(&self) -> Option<RelayClose> {
        match self {
            Self::Exchange { source, .. } => source.relay_close(),
            Self::Closed | Self::Ended { .. } | Self::Silent { .. } => None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct RelayDialContext {
    pub relay_base_url: String,
    pub core: CoreSessionClient,
    pub session: SessionToken,
}

#[derive(Debug, thiserror::Error)]
pub enum DialRelayError {
    #[error("make the channel key to dial a machine")]
    Key(#[source] MachineKeyError),
    #[error("get a Relay ticket to reach machine {machine}")]
    Ticket {
        machine: String,
        #[source]
        source: Box<NetworkError>,
    },
    #[error("open the Relay route to machine {machine}")]
    Connect {
        machine: String,
        #[source]
        source: Box<ConnectRelayError>,
    },
}

#[derive(Clone, Debug)]
pub enum TicketIssuer {
    Editor {
        core: CoreSessionClient,
        session: SessionToken,
        fleet: Fleet,
    },
    Person {
        core: CoreSessionClient,
        session: SessionToken,
    },
    Machine {
        core: crate::CoreMachineClient,
        fleet: Fleet,
    },
}

impl TicketIssuer {
    async fn ticket(
        &self,
        target_machine_id: &str,
        cnf_x_b64u: &str,
    ) -> Result<RelayTicket, NetworkError> {
        match self {
            Self::Person { core, session } | Self::Editor { core, session, .. } => {
                core.issue_relay_ticket(session, target_machine_id, cnf_x_b64u)
                    .await
            }
            Self::Machine { core, .. } => core.dial_ticket(target_machine_id, cnf_x_b64u).await,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Carrier {
    Relay {
        base_url: String,
    },
    Direct {
        endpoint: crate::endpoint::Endpoint,
    },
    #[cfg(not(target_arch = "wasm32"))]
    Punched {
        path: PunchedPath,
    },
}

impl std::fmt::Display for Carrier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Relay { .. } => f.write_str("through the Relay"),
            Self::Direct { endpoint } => write!(f, "directly at {}", endpoint.socket()),
            #[cfg(not(target_arch = "wasm32"))]
            Self::Punched { path } => {
                write!(f, "directly through a punched path to {}", path.forge)
            }
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
const PUNCH_HANDSHAKE_DEADLINE: Duration = Duration::from_secs(5);
#[cfg(not(target_arch = "wasm32"))]
const PUNCH_ANSWER_BYTES: usize = 16 * 1024;

#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone)]
pub struct PunchedPath {
    connection: quinn::Connection,
    _endpoint: quinn::Endpoint,
    forge: std::net::SocketAddr,
}

#[cfg(not(target_arch = "wasm32"))]
impl PunchedPath {
    #[must_use]
    pub const fn forge(&self) -> std::net::SocketAddr {
        self.forge
    }

    fn alive(&self) -> bool {
        self.connection.close_reason().is_none()
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl PartialEq for PunchedPath {
    fn eq(&self, other: &Self) -> bool {
        self.connection.stable_id() == other.connection.stable_id()
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Eq for PunchedPath {}

#[cfg(not(target_arch = "wasm32"))]
impl std::fmt::Debug for PunchedPath {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PunchedPath")
            .field("forge", &self.forge)
            .field("connection", &self.connection.stable_id())
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Debug)]
pub struct RelayClient {
    route: Arc<Route>,
    unary: Arc<tokio::sync::Mutex<Option<Conn>>>,
    hop: Option<RelayHop>,
    cancel: CancellationToken,
    exchange_deadline: Duration,
}

pub enum InitialTicket<'a> {
    Issued {
        ticket: &'a str,
        cnf_secret: &'a [u8; 32],
    },
    Request,
}

impl std::fmt::Debug for InitialTicket<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Issued { .. } => "Issued(..)",
            Self::Request => "Request",
        })
    }
}

impl InitialTicket<'_> {
    #[must_use]
    pub fn take(&mut self) -> Self {
        std::mem::replace(self, Self::Request)
    }
}

impl RelayClient {
    pub async fn connect(
        carrier: Carrier,
        account_id: &str,
        machine_id: &str,
        admission: InitialTicket<'_>,
        forge_ed25519_b64u: &str,
        issuer: TicketIssuer,
    ) -> Result<Self, ConnectRelayError> {
        let mut client =
            Self::prepare(carrier, account_id, machine_id, forge_ed25519_b64u, issuer)?;
        client.establish(admission).await?;
        Ok(client)
    }

    pub fn prepare(
        carrier: Carrier,
        account_id: &str,
        machine_id: &str,
        forge_ed25519_b64u: &str,
        issuer: TicketIssuer,
    ) -> Result<Self, ConnectRelayError> {
        let forge_key = URL_SAFE_NO_PAD
            .decode(forge_ed25519_b64u)
            .map_err(ConnectRelayError::ForgeKey)?;
        let forge_pub: [u8; 32] = forge_key
            .try_into()
            .map_err(|key: Vec<u8>| ConnectRelayError::ForgeKeyLength { bytes: key.len() })?;
        let route = Arc::new(Route {
            presence: std::sync::Mutex::new(None),
            gate: RedialGate::default(),
            #[cfg(not(target_arch = "wasm32"))]
            punched: std::sync::Mutex::new(None),
            carrier,
            account: account_id.to_owned(),
            machine: machine_id.to_owned(),
            forge_pub,
            issuer,
        });
        Ok(Self::ready(route))
    }

    fn ready(route: Arc<Route>) -> Self {
        Self {
            route,
            unary: Arc::new(tokio::sync::Mutex::new(None)),
            hop: None,
            cancel: CancellationToken::new(),
            exchange_deadline: EXCHANGE_DEADLINE,
        }
    }

    #[must_use]
    pub fn lane(&self) -> Self {
        Self {
            unary: Arc::new(tokio::sync::Mutex::new(None)),
            ..self.clone()
        }
    }

    #[must_use]
    pub fn fresh(&self, carrier: Carrier) -> Self {
        let gate = match &carrier {
            Carrier::Relay { .. } => self.route.gate.clone(),
            Carrier::Direct { .. } => RedialGate::default(),
            #[cfg(not(target_arch = "wasm32"))]
            Carrier::Punched { .. } => RedialGate::default(),
        };
        Self::ready(Arc::new(Route {
            presence: std::sync::Mutex::new(None),
            gate,
            #[cfg(not(target_arch = "wasm32"))]
            punched: std::sync::Mutex::new(None),
            carrier,
            account: self.route.account.clone(),
            machine: self.route.machine.clone(),
            forge_pub: self.route.forge_pub,
            issuer: self.route.issuer.clone(),
        }))
    }

    pub async fn establish(
        &mut self,
        admission: InitialTicket<'_>,
    ) -> Result<(), ConnectRelayError> {
        let conn = match admission {
            InitialTicket::Issued { ticket, cnf_secret } => {
                self.route
                    .open_with(
                        "unary",
                        ticket,
                        cnf_secret,
                        &self.cancel,
                        self.route.current(),
                    )
                    .await
            }
            InitialTicket::Request => self.route.open("unary", &self.cancel, Route::current).await,
        }
        .map_err(ConnectRelayError::Open)?;
        self.hop = conn.hop;
        *self.unary.lock().await = Some(conn);
        Ok(())
    }

    #[must_use]
    pub const fn hop(&self) -> Option<RelayHop> {
        self.hop
    }

    pub async fn dial(
        relay_base_url: &str,
        account_id: &str,
        machine_id: &str,
        forge_ed25519_b64u: &str,
        issuer: TicketIssuer,
    ) -> Result<Self, DialRelayError> {
        let keypair = MachineKeypair::generate().map_err(DialRelayError::Key)?;
        let ticket = issuer
            .ticket(machine_id, &keypair.public_b64u())
            .await
            .map_err(|source| DialRelayError::Ticket {
                machine: machine_id.to_owned(),
                source: Box::new(source),
            })?;
        Self::connect(
            Carrier::Relay {
                base_url: relay_base_url.to_owned(),
            },
            account_id,
            machine_id,
            InitialTicket::Issued {
                ticket: &ticket.ticket,
                cnf_secret: keypair.secret(),
            },
            forge_ed25519_b64u,
            issuer,
        )
        .await
        .map_err(|source| DialRelayError::Connect {
            machine: machine_id.to_owned(),
            source: Box::new(source),
        })
    }

    #[must_use]
    pub fn machine_id(&self) -> &str {
        &self.route.machine
    }

    #[must_use]
    pub fn take_presence(&self) -> Option<Presence> {
        self.route.presence().take().map(Presence)
    }

    #[must_use]
    pub fn redial_blocked(&self) -> bool {
        self.route.gate.blocked().is_some()
    }

    pub fn allow_manual_retry(&self) {
        self.route.gate.release();
    }

    pub fn close_all(&self) {
        self.cancel.cancel();
    }

    #[must_use]
    pub fn carrier(&self) -> Carrier {
        self.route.current()
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub async fn punch(
        &self,
        stun_server: &str,
    ) -> Result<std::net::SocketAddr, PunchUpgradeError> {
        use crate::punch;
        let socket = punch::bind().await.map_err(PunchUpgradeError::Reflect)?;
        let mapped = punch::reflect(&socket, stun_server)
            .await
            .map_err(PunchUpgradeError::Reflect)?;
        let offer = serde_json::to_value(punch::PunchOffer {
            editor: vec![mapped],
        })
        .expect("invariant: a punch offer is plain JSON");
        let answer = self
            .raw_bytes(punch::METHOD, punch::PATH, Some(offer), PUNCH_ANSWER_BYTES)
            .await
            .map_err(PunchUpgradeError::Ask)?;
        let answer: punch::PunchAnswer =
            serde_json::from_slice(&answer).map_err(PunchUpgradeError::Answer)?;
        let forge = *answer.forge.first().ok_or(PunchUpgradeError::NoCandidate)?;
        punch::punch(&socket, &answer.forge).await?;
        let endpoint = punch::endpoint(socket, None)?;
        let connecting = endpoint
            .connect_with(
                punch::client_config(&answer.fingerprint)?,
                forge,
                punch::SERVER_NAME,
            )
            .map_err(|source| PunchUpgradeError::Connect { forge, source })?;
        let connection = tokio::time::timeout(PUNCH_HANDSHAKE_DEADLINE, connecting)
            .await
            .map_err(|_elapsed| PunchUpgradeError::TimedOut { forge })?
            .map_err(|source| PunchUpgradeError::Handshake { forge, source })?;
        let path = PunchedPath {
            connection,
            _endpoint: endpoint,
            forge,
        };
        let conn = self
            .route
            .open("unary", &self.cancel, |_| Carrier::Punched {
                path: path.clone(),
            })
            .await
            .map_err(|source| PunchUpgradeError::Open {
                forge,
                source: Box::new(source),
            })?;
        let mut unary = self.unary.lock().await;
        *unary = Some(conn);
        *self.route.punched_slot() = Some(path);
        Ok(forge)
    }

    pub async fn raw_bytes(
        &self,
        method: &str,
        path: &str,
        body: Option<serde_json::Value>,
        limit: usize,
    ) -> Result<Vec<u8>, RelayCallError> {
        let response = Box::pin(self.request(method, path, body)).await?;
        let bytes = decode_tunnel_bytes(&response)
            .map_err(|source| failed(method, path, CallFailure::Bytes(source)))?;
        if bytes.len() > limit {
            return Err(failed(
                method,
                path,
                CallFailure::TooLarge {
                    bytes: bytes.len(),
                    limit,
                },
            ));
        }
        Ok(bytes)
    }

    pub async fn bulk_bytes(
        &self,
        method: &str,
        path: &str,
        body: Option<serde_json::Value>,
        limit: usize,
    ) -> Result<Vec<u8>, RelayCallError> {
        let separator = if path.contains('?') { '&' } else { '?' };
        let wire_path = with_zstd_query(&format!("{path}{separator}{}", artisan_api::RAW_QUERY));
        let request = request(method, &wire_path, body);
        let answer = self
            .cancel
            .run_until_cancelled(Box::pin(self.call(&request)))
            .await
            .ok_or(CallFailure::Closed)
            .flatten()
            .map_err(|failure| failed(method, path, failure))?;
        let bytes = match answer {
            Answer::Raw(bytes) => bytes,
            Answer::Response(response) => {
                check_tunnel(&response)
                    .map_err(|refusal| failed(method, path, CallFailure::Refused(refusal)))?;
                decode_tunnel_bytes(&response)
                    .map_err(|source| failed(method, path, CallFailure::Bytes(source)))?
            }
        };
        if bytes.len() > limit {
            return Err(failed(
                method,
                path,
                CallFailure::TooLarge {
                    bytes: bytes.len(),
                    limit,
                },
            ));
        }
        Ok(bytes)
    }

    pub async fn subscribe(&self, path: &str) -> Result<RelayEventStream, RelayCallError> {
        self.subscribe_reusing(path, None).await
    }

    pub async fn subscribe_reusing(
        &self,
        path: &str,
        previous: Option<RelayEventStream>,
    ) -> Result<RelayEventStream, RelayCallError> {
        let method = artisan_api::METHOD_SUBSCRIBE;
        let previous = previous.filter(|stream| {
            stream.views
                && stream.conn.usable()
                && stream.origin.ptr_eq(&Arc::downgrade(&self.route))
        });
        let cancel = previous
            .as_ref()
            .map_or_else(|| self.cancel.child_token(), |stream| stream.cancel.clone());
        let wire_path = with_zstd_query(path);
        let open = async {
            let mut conn = match previous {
                Some(mut stream) => {
                    stream.unsubscribe().await.map_err(|error| *error.failure)?;
                    stream.conn.stream_decoder = None;
                    stream.conn
                }
                None => self
                    .route
                    .open("events", &cancel, Route::current)
                    .await
                    .map_err(CallFailure::Open)?,
            };
            let response = conn
                .call(&request(method, &wire_path, None))
                .await
                .map_err(CallFailure::Exchange)?;
            check_tunnel(&response).map_err(CallFailure::Refused)?;
            let subscribed: Subscribed =
                serde_json::from_value(response.body).map_err(CallFailure::Decode)?;
            Ok::<_, CallFailure>((conn, subscribed))
        };
        let (conn, subscribed) = cancel
            .run_until_cancelled(with_deadline(OPEN_DEADLINE, Box::pin(open)))
            .await
            .ok_or(CallFailure::Closed)
            .and_then(|answer| answer.map_err(|_elapsed| CallFailure::TimedOut))
            .flatten()
            .map_err(|failure| failed(method, path, failure))?;
        Ok(RelayEventStream {
            views: subscribed.views,
            push: subscribed.push,
            origin: Arc::downgrade(&self.route),
            conn,
            stream_id: subscribed.start.stream,
            liveness: Liveness::Unproven,
            cancel,
        })
    }

    async fn request(
        &self,
        method: &str,
        path: &str,
        body: Option<serde_json::Value>,
    ) -> Result<TunnelResponse, RelayCallError> {
        let wire_path = with_zstd_query(path);
        let request = request(method, &wire_path, body);
        let response = self
            .cancel
            .run_until_cancelled(Box::pin(self.call(&request)))
            .await
            .ok_or(CallFailure::Closed)
            .flatten()
            .and_then(|answer| {
                let response = answer.plain().map_err(CallFailure::Exchange)?;
                check_tunnel(&response).map_err(CallFailure::Refused)?;
                Ok(response)
            });
        response.map_err(|failure| failed(method, path, failure))
    }

    async fn call(&self, request: &TunnelRequest) -> Result<Answer, CallFailure> {
        let mut unary = self.unary.lock().await;
        let mut result = self.call_once(&mut unary, request).await;
        if matches!(request.method.as_str(), "GET" | "HEAD")
            && let Err(error) = &result
            && Redial::after(error.relay_close()) == Redial::Backoff
            && self.route.presence().is_none()
        {
            result = self.call_once(&mut unary, request).await;
        }
        drop(unary);
        result
    }

    async fn call_once(
        &self,
        unary: &mut Option<Conn>,
        request: &TunnelRequest,
    ) -> Result<Answer, CallFailure> {
        let mut conn = match unary.take().filter(Conn::usable) {
            Some(conn) => {
                self.route
                    .check_redial("unary")
                    .map_err(CallFailure::Open)?;
                conn
            }
            None => self
                .route
                .open("unary", &self.cancel, Route::current)
                .await
                .map_err(CallFailure::Open)?,
        };
        let response = with_deadline(self.exchange_deadline, conn.answer(request))
            .await
            .map_err(|_elapsed| CallFailure::TimedOut)?
            .map_err(CallFailure::Exchange)?;
        *unary = Some(conn);
        Ok(response)
    }
}

fn failed(method: &str, path: &str, failure: CallFailure) -> RelayCallError {
    RelayCallError {
        method: method.to_owned(),
        path: path.to_owned(),
        failure: Box::new(failure),
    }
}

#[derive(Deserialize)]
struct Subscribed {
    #[serde(default)]
    views: bool,
    #[serde(default)]
    push: bool,
    #[serde(rename = "$stream")]
    start: StreamStart,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Liveness {
    Unproven,
    Heartbeating,
    Ended,
}

#[derive(Debug)]
pub struct RelayEventStream {
    views: bool,
    push: bool,
    origin: std::sync::Weak<Route>,
    conn: Conn,
    stream_id: String,
    liveness: Liveness,
    cancel: CancellationToken,
}

impl RelayEventStream {
    #[must_use]
    pub const fn supports_views(&self) -> bool {
        self.views
    }

    #[must_use]
    pub const fn supports_push(&self) -> bool {
        self.push
    }

    pub async fn next_event(
        &mut self,
        silence: Duration,
    ) -> Result<Option<Envelope>, EventStreamError> {
        while self.liveness != Liveness::Ended {
            let read = self.cancel.run_until_cancelled(self.conn.next_plaintext());
            let read = match self.liveness {
                Liveness::Heartbeating => {
                    with_deadline(silence, read).await.map_err(|_elapsed| {
                        EventStreamError::Silent {
                            stream: self.stream_id.clone(),
                            silent_for: silence,
                        }
                    })?
                }
                Liveness::Unproven | Liveness::Ended => read.await,
            };
            let plaintext = read
                .ok_or(EventStreamError::Closed)?
                .map_err(|source| self.exchange(source))?;
            let Message::Event(event) =
                read_message(&plaintext).map_err(|source| self.exchange(source))?
            else {
                continue;
            };
            let StreamEvent {
                envelope,
                end,
                error,
                ..
            } = *event;
            if let Some(error) = error {
                return Err(EventStreamError::Ended {
                    stream: self.stream_id.clone(),
                    error,
                });
            }
            if let Some(envelope) = envelope {
                return Ok(Some(envelope));
            }
            self.liveness = match end {
                Some(_) => Liveness::Ended,
                None => Liveness::Heartbeating,
            };
        }
        Ok(None)
    }

    fn exchange(&self, source: ExchangeError) -> EventStreamError {
        EventStreamError::Exchange {
            stream: self.stream_id.clone(),
            source,
        }
    }

    pub async fn unsubscribe(&mut self) -> Result<(), RelayCallError> {
        let method = artisan_api::METHOD_UNSUBSCRIBE;
        let path = format!("/events/{}", self.stream_id);
        let request = request(method, &path, None);
        let response = self
            .cancel
            .run_until_cancelled(with_deadline(EXCHANGE_DEADLINE, self.conn.call(&request)))
            .await
            .ok_or(CallFailure::Closed)
            .and_then(|response| response.map_err(|_elapsed| CallFailure::TimedOut))
            .and_then(|response| response.map_err(CallFailure::Exchange));
        self.liveness = Liveness::Ended;
        response
            .and_then(|response| check_tunnel(&response).map_err(CallFailure::Refused))
            .map_err(|failure| failed(method, &path, failure))
    }
}

#[derive(Debug)]
struct Route {
    presence: std::sync::Mutex<Option<Socket>>,
    gate: RedialGate,
    #[cfg(not(target_arch = "wasm32"))]
    punched: std::sync::Mutex<Option<PunchedPath>>,
    carrier: Carrier,
    account: String,
    machine: String,
    forge_pub: [u8; 32],
    issuer: TicketIssuer,
}

#[derive(Debug)]
pub struct Presence(Socket);

impl Presence {
    pub async fn online(mut self) -> Result<(), SocketError> {
        match self.0.recv().await? {
            Inbound::Online => Ok(()),
            Inbound::Waiting
            | Inbound::Frame(_)
            | Inbound::Challenge { .. }
            | Inbound::Ready { .. } => Err(SocketError::UnexpectedPresence),
        }
    }
}

impl Route {
    fn presence(&self) -> std::sync::MutexGuard<'_, Option<Socket>> {
        self.presence
            .lock()
            .expect("invariant: updating Relay presence never panics")
    }
    #[cfg(not(target_arch = "wasm32"))]
    fn punched_slot(&self) -> std::sync::MutexGuard<'_, Option<PunchedPath>> {
        self.punched
            .lock()
            .expect("invariant: nothing panics while holding the punched path")
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn current(&self) -> Carrier {
        match self.punched_slot().as_ref() {
            Some(path) if path.alive() => Carrier::Punched { path: path.clone() },
            Some(_) | None => self.carrier.clone(),
        }
    }

    #[cfg(target_arch = "wasm32")]
    fn current(&self) -> Carrier {
        self.carrier.clone()
    }

    fn check_redial(&self, prefix: &'static str) -> Result<(), OpenChannelError> {
        match self.gate.blocked() {
            Some(close) => Err(OpenChannelError {
                prefix,
                failure: OpenFailure::Deferred(close),
            }),
            None => Ok(()),
        }
    }

    async fn open(
        &self,
        prefix: &'static str,
        parent: &CancellationToken,
        via: impl FnOnce(&Self) -> Carrier,
    ) -> Result<Conn, OpenChannelError> {
        self.check_redial(prefix)?;
        let opening = |failure| OpenChannelError { prefix, failure };
        let keypair =
            MachineKeypair::generate().map_err(|source| opening(OpenFailure::Key(source)))?;
        let ticket = self
            .issuer
            .ticket(&self.machine, &keypair.public_b64u())
            .await
            .map_err(|source| {
                if let Some(close) = RelayClose::of_ticket_refusal(&source) {
                    self.gate.observe(close);
                }
                opening(OpenFailure::Ticket(source))
            })?;
        self.open_with(prefix, &ticket.ticket, keypair.secret(), parent, via(self))
            .await
    }

    async fn open_with(
        &self,
        prefix: &'static str,
        ticket: &str,
        cnf_secret: &[u8; 32],
        parent: &CancellationToken,
        carrier: Carrier,
    ) -> Result<Conn, OpenChannelError> {
        self.check_redial(prefix)?;
        with_deadline(
            OPEN_DEADLINE,
            Box::pin(self.open_channel(ticket, cnf_secret, parent, carrier)),
        )
        .await
        .map_err(|_elapsed| OpenFailure::TimedOut)
        .flatten()
        .map_err(|failure| OpenChannelError { prefix, failure })
    }

    async fn open_channel(
        &self,
        ticket: &str,
        cnf_secret: &[u8; 32],
        parent: &CancellationToken,
        carrier: Carrier,
    ) -> Result<Conn, OpenFailure> {
        let channel = fresh_channel()?;
        let (socket, hop) = match carrier {
            Carrier::Relay { base_url } => {
                let base = ws_base(&base_url, &self.account, &self.machine)?;
                let mut socket = match &self.issuer {
                    TicketIssuer::Editor { fleet, .. } | TicketIssuer::Machine { fleet, .. } => {
                        let url = format!("{base}/v1/fleet/{}", self.account);
                        fleet
                            .open(
                                &url,
                                &self.machine,
                                ticket,
                                parent.child_token(),
                                self.gate.clone(),
                            )
                            .await?
                    }
                    TicketIssuer::Person { .. } => {
                        let url = format!("{base}/v1/route/{}/{}", self.account, self.machine);
                        connect_socket(
                            &url,
                            parent.child_token(),
                            self.gate.clone(),
                            SocketPeer::Relay,
                        )
                        .await?
                    }
                };
                let hop = admit(
                    &mut socket,
                    &self.account,
                    &self.machine,
                    ticket,
                    cnf_secret,
                )
                .await?;
                if hop.is_none() {
                    *self.presence() = Some(socket);
                    return Err(OpenFailure::Socket(SocketError::Offline));
                }
                self.presence().take();
                (socket, hop)
            }
            Carrier::Direct { endpoint } => (
                connect_socket(
                    &format!("ws://{}", endpoint.socket()),
                    parent.child_token(),
                    self.gate.clone(),
                    SocketPeer::Forge,
                )
                .await?,
                None,
            ),
            #[cfg(not(target_arch = "wasm32"))]
            Carrier::Punched { path } => (punched_socket(&path, parent.child_token()).await?, None),
        };
        socket
            .send_frame(&Frame {
                kind: FrameKind::Open,
                channel,
                payload: match hop {
                    Some(_) => Vec::new(),
                    None => crate::DirectTicketHash::from_ticket(ticket).into_payload(),
                },
            })
            .map_err(OpenFailure::Socket)?;
        let ctx = ChannelCtx {
            account: self.account.clone(),
            machine: self.machine.clone(),
            channel: channel.to_string(),
        };
        let mut conn = Conn {
            socket,
            hop,
            channel,
            noise: NoiseChannel::initiator(&random()?, None, ctx).map_err(OpenFailure::Noise)?,
            pending: VecDeque::new(),
            reassembly: Reassembly::new(),
            stream_decoder: None,
        };
        conn.handshake(cnf_secret, &self.forge_pub)
            .await
            .map_err(OpenFailure::Handshake)?;
        Ok(conn)
    }
}

async fn admit(
    socket: &mut Socket,
    account: &str,
    machine: &str,
    ticket: &str,
    cnf_secret: &[u8; 32],
) -> Result<Option<RelayHop>, OpenFailure> {
    if let Writer::Dedicated(out) = &socket.out {
        send_json(
            out,
            &HelloFrame {
                v: PROTOCOL_VERSION,
                ticket: ticket.to_owned(),
            },
        )
        .map_err(OpenFailure::Socket)?;
    }
    loop {
        match socket.recv().await.map_err(OpenFailure::Socket)? {
            Inbound::Challenge { nonce } => {
                let sig = sign_relay_admission(cnf_secret, account, machine, &nonce);
                let sig = URL_SAFE_NO_PAD.encode(sig);
                match &socket.out {
                    Writer::Dedicated(out) => send_json(
                        out,
                        &AuthenticateFrame {
                            v: PROTOCOL_VERSION,
                            sig,
                        },
                    ),
                    Writer::Shared(channel) => channel.authenticate(&sig),
                }
                .map_err(OpenFailure::Socket)?;
            }
            Inbound::Ready { hop } => return Ok(Some(hop)),
            Inbound::Waiting => return Ok(None),
            Inbound::Online => return Err(OpenFailure::Socket(SocketError::UnexpectedPresence)),
            Inbound::Frame(frame) => {
                return Err(OpenFailure::Admission {
                    channel: frame.channel,
                });
            }
        }
    }
}

#[derive(Debug)]
struct Conn {
    socket: Socket,
    hop: Option<RelayHop>,
    channel: ChannelId,
    noise: NoiseChannel,
    pending: VecDeque<Vec<u8>>,
    reassembly: Reassembly,
    stream_decoder: Option<StreamDecoder>,
}

impl Conn {
    fn usable(&self) -> bool {
        !self.socket.token.is_cancelled()
    }

    async fn handshake(
        &mut self,
        cnf_secret: &[u8; 32],
        forge_pub: &[u8; 32],
    ) -> Result<(), ExchangeError> {
        let mut first = Vec::new();
        self.noise.next_handshake_message(&mut first)?;
        self.send_raw(&first)?;
        let second = self.next_data().await?;
        self.noise.receive_handshake_message(&second)?;
        let mut third = Vec::new();
        self.noise.next_handshake_message(&mut third)?;
        self.send_raw(&third)?;
        let confirm = self.noise.emit_initiator_confirm(cnf_secret)?;
        self.send_raw(&confirm)?;
        let reply = self.next_data().await?;
        self.noise.receive_responder_confirm(&reply, forge_pub)?;
        Ok(())
    }

    async fn call(&mut self, request: &TunnelRequest) -> Result<TunnelResponse, ExchangeError> {
        self.answer(request).await?.plain()
    }

    async fn answer(&mut self, request: &TunnelRequest) -> Result<Answer, ExchangeError> {
        self.send_request(request)?;
        loop {
            let plaintext = self.next_plaintext().await?;
            if artisan_api::is_raw_answer(&plaintext) {
                let (id, bytes) =
                    artisan_api::read_raw_answer(&plaintext).ok_or(ExchangeError::CorruptRaw)?;
                if id == request.id {
                    return Ok(Answer::Raw(bytes.to_vec()));
                }
                continue;
            }
            if let Message::Response(response) = read_message(&plaintext)?
                && response.id == request.id
            {
                return Ok(Answer::Response(response));
            }
        }
    }

    fn send_request(&mut self, request: &TunnelRequest) -> Result<(), ExchangeError> {
        let bytes = serde_json::to_vec(request).map_err(ExchangeError::Encode)?;
        if bytes.len() <= artisan_api::TUNNEL_PLAINTEXT_BUDGET {
            return self.send(&bytes);
        }
        let mut chunk = Vec::with_capacity(artisan_api::TUNNEL_PLAINTEXT_BUDGET);
        for index in 0..artisan_api::chunk_count(bytes.len()) {
            TunnelChunk::write_json(&mut chunk, &request.id, &bytes, index)
                .map_err(ExchangeError::Encode)?;
            self.send(&chunk)?;
        }
        Ok(())
    }

    fn send(&mut self, plaintext: &[u8]) -> Result<(), ExchangeError> {
        let sealed = self.noise.seal(plaintext)?;
        self.send_raw(&sealed)?;
        Ok(())
    }

    fn send_raw(&self, bytes: &[u8]) -> Result<(), SocketError> {
        self.socket.send_frame(&Frame {
            kind: FrameKind::Noise,
            channel: self.channel,
            payload: bytes.to_vec(),
        })
    }

    async fn next_plaintext(&mut self) -> Result<Vec<u8>, ExchangeError> {
        loop {
            if let Some(plaintext) = self.pending.pop_front() {
                return Ok(plaintext);
            }
            let raw = self.next_data().await?;
            let plaintext = self.noise.receive_data(&raw)?;
            let whole = if let Some(part) = artisan_api::RawPart::read(&plaintext) {
                let Some(whole) = self
                    .reassembly
                    .feed_raw(&self.channel.to_string(), &part)
                    .map_err(ExchangeError::Reassembly)?
                else {
                    continue;
                };
                whole
            } else if artisan_api::is_raw_answer(&plaintext) {
                plaintext
            } else if let Ok(chunk) = TunnelChunk::from_slice(&plaintext) {
                let Some(whole) = self
                    .reassembly
                    .feed(&self.channel.to_string(), &chunk)
                    .map_err(ExchangeError::Reassembly)?
                else {
                    continue;
                };
                whole
            } else {
                plaintext
            };
            if whole.starts_with(&ZSTD_MAGIC) {
                return decompress_zstd(&whole);
            }
            if whole.first() == Some(&STREAM_ZSTD_PREFIX) {
                let decoder = match self.stream_decoder.as_mut() {
                    Some(decoder) => decoder,
                    None => self.stream_decoder.insert(StreamDecoder::new()?),
                };
                decoder.push(&whole[1..], &mut self.pending)?;
                continue;
            }
            return Ok(whole);
        }
    }

    async fn next_data(&mut self) -> Result<Vec<u8>, ExchangeError> {
        match self.socket.recv().await? {
            Inbound::Frame(frame) if frame.channel != self.channel => {
                Err(ExchangeError::StrayFrame {
                    expected: self.channel,
                    got: frame.channel,
                    kind: frame.kind,
                })
            }
            Inbound::Frame(Frame {
                kind: FrameKind::Noise,
                payload,
                ..
            }) => Ok(payload),
            Inbound::Frame(Frame {
                kind: FrameKind::Close,
                channel,
                ..
            }) => Err(ExchangeError::Socket(SocketError::ChannelClosed {
                channel,
            })),
            Inbound::Frame(Frame {
                kind: FrameKind::Open,
                channel,
                ..
            }) => Err(ExchangeError::StrayOpen { channel }),
            Inbound::Online | Inbound::Waiting => {
                Err(ExchangeError::StrayControl { frame: "presence" })
            }
            Inbound::Challenge { .. } => Err(ExchangeError::StrayControl { frame: "challenge" }),
            Inbound::Ready { .. } => Err(ExchangeError::StrayControl { frame: "ready" }),
        }
    }
}

enum Outbound {
    Text(String),
    Binary(Vec<u8>),
}

#[derive(Debug)]
enum Inbound {
    Waiting,
    Online,
    Challenge { nonce: String },
    Ready { hop: RelayHop },
    Frame(Frame),
}

const INBOX: usize = 1024;
const OUTBOX: usize = 2048;

#[derive(Debug)]
enum Writer {
    Dedicated(mpsc::Sender<Outbound>),
    Shared(fleet::Channel),
}

#[derive(Clone)]
enum Incoming {
    Dedicated {
        frames: mpsc::Sender<Result<Inbound, SocketError>>,
        gate: RedialGate,
        peer: SocketPeer,
    },
    Fleet(Arc<fleet::Router>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SocketPeer {
    Relay,
    Forge,
}

fn control(text: &str, shared: bool) -> Result<Option<Inbound>, SocketError> {
    match ServerFrame::read(text).map_err(SocketError::Control)? {
        ServerFrame::Ready {
            forge_online: false,
            ..
        } if shared => Ok(Some(Inbound::Waiting)),
        ServerFrame::Presence {
            forge_online: false,
        } if shared => Err(SocketError::Offline),
        ServerFrame::Presence { forge_online: true } if shared => Ok(Some(Inbound::Online)),
        ServerFrame::Presence { .. } | ServerFrame::Mcp { .. } => Ok(None),
        ServerFrame::Error { code, message } => Err(SocketError::Refused { code, message }),
        ServerFrame::Challenge { nonce } => Ok(Some(Inbound::Challenge { nonce })),
        ServerFrame::Ready { hop, .. } => Ok(Some(Inbound::Ready { hop })),
    }
}

impl Incoming {
    fn text(&self, text: &str) -> Result<(), SocketError> {
        match self {
            Self::Dedicated { frames, .. } => {
                if let Some(frame) = control(text, false)? {
                    enqueue(frames, Ok(frame))?;
                }
                Ok(())
            }
            Self::Fleet(router) => router.text(text),
        }
    }

    fn binary(&self, bytes: &[u8]) -> Result<(), SocketError> {
        match self {
            Self::Dedicated { frames, .. } => enqueue(
                frames,
                Ok(Inbound::Frame(
                    Frame::decode(bytes).map_err(SocketError::Frame)?,
                )),
            ),
            Self::Fleet(router) => router.binary(bytes),
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn ping(&self) -> Ws {
        match self {
            Self::Dedicated {
                peer: SocketPeer::Forge,
                ..
            } => Ws::Ping(Vec::new().into()),
            Self::Fleet(_)
            | Self::Dedicated {
                peer: SocketPeer::Relay,
                ..
            } => Ws::Text(RELAY_PING.into()),
        }
    }

    const fn answers_pings(&self) -> bool {
        matches!(
            self,
            Self::Fleet(_)
                | Self::Dedicated {
                    peer: SocketPeer::Forge,
                    ..
                }
        )
    }

    fn end(self, error: SocketError) {
        match self {
            Self::Dedicated { frames, gate, .. } => {
                gate.observe_failure(&error);
                if let Err(
                    mpsc::error::TrySendError::Closed(Err(error))
                    | mpsc::error::TrySendError::Full(Err(error)),
                ) = frames.try_send(Err(error))
                {
                    tracing::debug!(%error, "Relay reader left or its queue was full");
                }
            }
            Self::Fleet(router) => router.end(error),
        }
    }
}

#[derive(Debug)]
struct Socket {
    out: Writer,
    frames: mpsc::Receiver<Result<Inbound, SocketError>>,
    token: CancellationToken,
}

impl Drop for Socket {
    fn drop(&mut self) {
        self.token.cancel();
    }
}

fn enqueue<T>(sender: &mpsc::Sender<T>, message: T) -> Result<(), SocketError> {
    sender.try_send(message).map_err(|error| match error {
        mpsc::error::TrySendError::Full(_) => SocketError::Full,
        mpsc::error::TrySendError::Closed(_) => SocketError::Ended,
    })
}

fn send_json<T: serde::Serialize>(
    out: &mpsc::Sender<Outbound>,
    frame: &T,
) -> Result<(), SocketError> {
    let text = serde_json::to_string(frame).map_err(SocketError::Encode)?;
    enqueue(out, Outbound::Text(text))
}

impl Socket {
    fn send_frame(&self, frame: &Frame) -> Result<(), SocketError> {
        match &self.out {
            Writer::Dedicated(out) => enqueue(out, Outbound::Binary(frame.encode())),
            Writer::Shared(channel) => channel.send(&frame.encode()),
        }
    }

    async fn recv(&mut self) -> Result<Inbound, SocketError> {
        self.frames.recv().await.ok_or(SocketError::Ended)?
    }
}

async fn connect_socket(
    url: &str,
    token: CancellationToken,
    gate: RedialGate,
    peer: SocketPeer,
) -> Result<Socket, OpenFailure> {
    let (incoming, frames) = mpsc::channel(INBOX);
    let incoming = Incoming::Dedicated {
        frames: incoming,
        gate,
        peer,
    };
    let out = begin_socket(url, token.clone(), incoming).await?;
    Ok(Socket {
        out: Writer::Dedicated(out),
        frames,
        token,
    })
}

#[cfg(not(target_arch = "wasm32"))]
#[must_use]
pub fn tls_connector() -> tokio_tungstenite::Connector {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let roots = rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("invariant: ring supports the default TLS protocol versions")
        .with_root_certificates(roots)
        .with_no_client_auth();
    tokio_tungstenite::Connector::Rustls(Arc::new(config))
}

#[cfg(not(target_arch = "wasm32"))]
async fn begin_socket(
    url: &str,
    token: CancellationToken,
    incoming: Incoming,
) -> Result<mpsc::Sender<Outbound>, OpenFailure> {
    let (ws, _response) =
        tokio_tungstenite::connect_async_tls_with_config(url, None, false, Some(tls_connector()))
            .await
            .map_err(|source| OpenFailure::Connect {
                url: url.to_owned(),
                source,
            })?;
    let (out, outgoing) = mpsc::channel(OUTBOX);
    drop(tokio::spawn(async move {
        let outcome = token
            .run_until_cancelled(run_pump(ws, outgoing, &incoming))
            .await;
        if let Some(Err(error)) = outcome {
            incoming.end(error);
        }
        token.cancel();
    }));
    Ok(out)
}

#[cfg(not(target_arch = "wasm32"))]
async fn punched_socket(
    path: &PunchedPath,
    token: CancellationToken,
) -> Result<Socket, OpenFailure> {
    let (send, recv) = path
        .connection
        .open_bi()
        .await
        .map_err(|source| OpenFailure::Punched {
            forge: path.forge,
            source,
        })?;
    let (out, outgoing) = mpsc::channel(OUTBOX);
    let (incoming, frames) = mpsc::channel(INBOX);
    let pump_token = token.clone();
    drop(tokio::spawn(async move {
        let outcome = pump_token
            .run_until_cancelled(run_punched_pump(send, recv, outgoing, &incoming))
            .await;
        pump_token.cancel();
        if let Some(Err(error)) = outcome {
            Incoming::Dedicated {
                frames: incoming,
                gate: RedialGate::default(),
                peer: SocketPeer::Forge,
            }
            .end(error);
        }
    }));
    Ok(Socket {
        out: Writer::Dedicated(out),
        frames,
        token,
    })
}

#[cfg(not(target_arch = "wasm32"))]
async fn run_punched_pump(
    mut send: quinn::SendStream,
    mut recv: quinn::RecvStream,
    mut outgoing: mpsc::Receiver<Outbound>,
    frames: &mpsc::Sender<Result<Inbound, SocketError>>,
) -> Result<(), SocketError> {
    let writing = async {
        while let Some(item) = outgoing.recv().await {
            let Outbound::Binary(bytes) = item else {
                unreachable!(
                    "invariant: only Relay admission sends text, and a punched path skips it"
                )
            };
            crate::punch::write_frame(&mut send, &bytes)
                .await
                .map_err(SocketError::PunchedWrite)?;
        }
        Ok(())
    };
    let reading = async {
        loop {
            let Some(bytes) = crate::punch::read_frame(&mut recv).await? else {
                return Err(SocketError::PeerClosed);
            };
            let frame = Frame::decode(&bytes).map_err(SocketError::Frame)?;
            if frames.send(Ok(Inbound::Frame(frame))).await.is_err() {
                return Ok(());
            }
        }
    };
    tokio::select! {
        written = writing => written,
        read = reading => read,
    }
}

#[cfg(not(target_arch = "wasm32"))]
async fn run_pump<Stream>(
    ws: tokio_tungstenite::WebSocketStream<Stream>,
    mut outgoing: mpsc::Receiver<Outbound>,
    frames: &Incoming,
) -> Result<(), SocketError>
where
    Stream: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let (mut sink, mut source) = ws.split();
    let mut ping_ticks = tokio::time::interval(PING_INTERVAL);
    ping_ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    ping_ticks.tick().await;
    let mut awaiting_pong = false;
    loop {
        tokio::select! {
            _ = ping_ticks.tick() => {
                if awaiting_pong {
                    return Err(SocketError::NoPong { within: PING_INTERVAL });
                }
                awaiting_pong = frames.answers_pings();
                sink.send(frames.ping()).await.map_err(SocketError::Send)?;
            }
            item = outgoing.recv() => {
                let Some(item) = item else { return Ok(()) };
                let msg = match item {
                    Outbound::Text(text) => Ws::Text(text.into()),
                    Outbound::Binary(bytes) => Ws::Binary(bytes.into()),
                };
                sink.send(msg).await.map_err(SocketError::Send)?;
            }
            message = source.next() => {
                match message.ok_or(SocketError::PeerClosed)?.map_err(SocketError::Read)? {
                    Ws::Text(text) if text.as_str() == RELAY_PONG => awaiting_pong = false,
                    Ws::Text(text) => frames.text(&text)?,
                    Ws::Binary(bytes) => frames.binary(&bytes)?,
                    Ws::Ping(data) => sink.send(Ws::Pong(data)).await.map_err(SocketError::Send)?,
                    Ws::Close(Some(frame)) => {
                        return Err(SocketError::Closed(RelayClose::from_code(u16::from(frame.code))));
                    }
                    Ws::Close(None) => return Err(SocketError::PeerClosed),
                    Ws::Pong(_) => awaiting_pong = false,
                    Ws::Frame(_) => {}
                }
            }
        }
    }
}

enum Answer {
    Response(TunnelResponse),
    Raw(Vec<u8>),
}

impl Answer {
    fn plain(self) -> Result<TunnelResponse, ExchangeError> {
        match self {
            Self::Response(response) => Ok(response),
            Self::Raw(_) => Err(ExchangeError::UnaskedRaw),
        }
    }
}

enum Message {
    Response(TunnelResponse),
    Event(Box<StreamEvent>),
}

fn read_message(bytes: &[u8]) -> Result<Message, ExchangeError> {
    let mut value: serde_json::Value =
        serde_json::from_slice(bytes).map_err(ExchangeError::Answer)?;
    match value
        .get_mut(artisan_api::STREAM_EVENT_KEY)
        .map(serde_json::Value::take)
    {
        Some(event) => Ok(Message::Event(Box::new(
            serde_json::from_value(event).map_err(ExchangeError::Event)?,
        ))),
        None => Ok(Message::Response(
            serde_json::from_value(value).map_err(ExchangeError::Answer)?,
        )),
    }
}

fn check_tunnel(response: &TunnelResponse) -> Result<(), ApiError> {
    if (200..300).contains(&response.status) {
        return Ok(());
    }
    if let Ok(refusal) = ApiError::deserialize(&response.body) {
        return Err(refusal);
    }
    let detail = |key: &str| {
        response
            .body
            .pointer(&format!("/error/{key}"))
            .and_then(serde_json::Value::as_str)
    };
    let code = if matches!(response.status, 401 | 403) {
        ErrorCode::Unauthorized
    } else {
        detail("code")
            .and_then(|code| ErrorCode::deserialize(serde_json::Value::from(code)).ok())
            .unwrap_or(ErrorCode::Internal)
    };
    let message = detail("message").map_or_else(
        || format!("Forge answered {}", response.status),
        str::to_owned,
    );
    Err(ApiError::legacy(code, message))
}

fn decode_tunnel_bytes(response: &TunnelResponse) -> Result<Vec<u8>, TunnelBytesError> {
    if let Some(envelope) = response.body.get(artisan_api::BYTES_ENVELOPE_KEY) {
        let bytes = artisan_api::TunnelBytes::<&str>::deserialize(envelope)
            .map_err(TunnelBytesError::Envelope)?;
        return URL_SAFE_NO_PAD
            .decode(bytes.b64u)
            .map_err(TunnelBytesError::Base64);
    }
    serde_json::to_vec(&response.body).map_err(TunnelBytesError::Json)
}

fn with_zstd_query(path: &str) -> String {
    match path.split_once('?') {
        Some((_, query)) if query.split('&').any(|pair| pair == "zstd=1") => path.to_owned(),
        Some((_, "")) => format!("{path}zstd=1"),
        Some(_) => format!("{path}&zstd=1"),
        None => format!("{path}?zstd=1"),
    }
}

struct BoundedWriter {
    buf: Vec<u8>,
    limit: usize,
    limit_exceeded: bool,
}

impl BoundedWriter {
    const fn new(limit: usize) -> Self {
        Self {
            buf: Vec::new(),
            limit,
            limit_exceeded: false,
        }
    }
}

impl std::io::Write for BoundedWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if self.buf.len().saturating_add(buf.len()) > self.limit {
            self.limit_exceeded = true;
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "decompressed payload exceeds limit",
            ));
        }
        self.buf.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

struct StreamDecoder {
    decoder: zstd::stream::write::Decoder<'static, BoundedWriter>,
}

impl std::fmt::Debug for StreamDecoder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("StreamDecoder")
    }
}

impl StreamDecoder {
    fn new() -> Result<Self, ExchangeError> {
        let decoder = zstd::stream::write::Decoder::new(BoundedWriter::new(MAX_DECOMPRESSED_BYTES))
            .map_err(ExchangeError::Decompress)?;
        Ok(Self { decoder })
    }

    fn push(&mut self, chunk: &[u8], out: &mut VecDeque<Vec<u8>>) -> Result<(), ExchangeError> {
        let write_result = self
            .decoder
            .write_all(chunk)
            .and_then(|()| self.decoder.flush());
        if self.decoder.get_ref().limit_exceeded {
            return Err(ExchangeError::DecompressedTooLarge {
                limit: MAX_DECOMPRESSED_BYTES,
            });
        }
        write_result.map_err(ExchangeError::Decompress)?;
        let buf = &mut self.decoder.get_mut().buf;
        while buf.len() >= 4 {
            let len = u32::from_be_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
            if len > MAX_DECOMPRESSED_BYTES {
                return Err(ExchangeError::DecompressedTooLarge {
                    limit: MAX_DECOMPRESSED_BYTES,
                });
            }
            if buf.len() < 4 + len {
                return Err(ExchangeError::CorruptStreamFrame);
            }
            let message = buf[4..4 + len].to_vec();
            buf.drain(..4 + len);
            out.push_back(message);
        }
        if !buf.is_empty() {
            return Err(ExchangeError::CorruptStreamFrame);
        }
        Ok(())
    }
}

fn decompress_zstd(bytes: &[u8]) -> Result<Vec<u8>, ExchangeError> {
    use std::io::Read as _;
    let decoder = zstd::stream::read::Decoder::new(bytes).map_err(ExchangeError::Decompress)?;
    let mut out = Vec::new();
    decoder
        .take((MAX_DECOMPRESSED_BYTES + 1) as u64)
        .read_to_end(&mut out)
        .map_err(ExchangeError::Decompress)?;
    if out.len() > MAX_DECOMPRESSED_BYTES {
        return Err(ExchangeError::DecompressedTooLarge {
            limit: MAX_DECOMPRESSED_BYTES,
        });
    }
    Ok(out)
}

fn request(method: &str, path: &str, body: Option<serde_json::Value>) -> TunnelRequest {
    use std::sync::atomic::{AtomicU64, Ordering};
    static IDS: AtomicU64 = AtomicU64::new(1);
    TunnelRequest {
        id: format!("e{}", IDS.fetch_add(1, Ordering::Relaxed)),
        method: method.to_owned(),
        path: path.to_owned(),
        body,
    }
}

fn ws_base(relay_base: &str, account: &str, machine: &str) -> Result<String, OpenFailure> {
    if !is_valid_id(account) || !is_valid_id(machine) {
        return Err(OpenFailure::Route {
            account: account.to_owned(),
            machine: machine.to_owned(),
        });
    }
    let base = relay_base.trim_end_matches('/');
    let base = [("https://", "wss://"), ("http://", "ws://")]
        .into_iter()
        .find_map(|(from, to)| base.strip_prefix(from).map(|rest| format!("{to}{rest}")))
        .unwrap_or_else(|| base.to_owned());
    if !base.starts_with("ws://") && !base.starts_with("wss://") {
        return Err(OpenFailure::RelayUrl {
            url: relay_base.to_owned(),
        });
    }
    Ok(base)
}

fn fresh_channel() -> Result<ChannelId, OpenFailure> {
    loop {
        if let Some(channel) = ChannelId::new(u16::from_be_bytes(random()?)) {
            return Ok(channel);
        }
    }
}

fn random<const N: usize>() -> Result<[u8; N], OpenFailure> {
    let mut bytes = [0_u8; N];
    getrandom::fill(&mut bytes).map_err(OpenFailure::Random)?;
    Ok(bytes)
}

#[cfg(test)]
#[path = "../tests/account/relay_client.rs"]
mod tests;
