use crate::stun;
use serde::{Deserialize, Serialize};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::UdpSocket;

pub const METHOD: &str = "PUNCH";
pub(crate) const PATH: &str = "/punch";
pub const MAX_CANDIDATES: usize = 4;
pub const SERVER_NAME: &str = "forge";

const STUN_TRIES: u32 = 3;
const STUN_WAIT: Duration = Duration::from_millis(600);
const PUNCHES: u32 = 5;
const PUNCH_GAP: Duration = Duration::from_millis(40);
const PUNCH_PAYLOAD: &[u8] = b"artisan-punch";
const KEEP_ALIVE: Duration = Duration::from_secs(10);
const IDLE_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_FRAME_BYTES: u32 = 1 << 20;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PunchOffer {
    pub editor: Vec<SocketAddr>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PunchAnswer {
    pub forge: Vec<SocketAddr>,
    pub fingerprint: String,
}

#[derive(Debug, thiserror::Error)]
pub enum ReflectError {
    #[error("bind a UDP socket")]
    Bind(#[source] std::io::Error),
    #[error("resolve the STUN server {server}")]
    Resolve {
        server: String,
        #[source]
        source: std::io::Error,
    },
    #[error("the STUN server {server} has no IPv4 address")]
    NoAddress { server: String },
    #[error("draw a STUN transaction id")]
    Random(#[source] getrandom::Error),
    #[error("send a STUN request to {server}")]
    Send {
        server: SocketAddr,
        #[source]
        source: std::io::Error,
    },
    #[error("read a STUN answer from {server}")]
    Receive {
        server: SocketAddr,
        #[source]
        source: std::io::Error,
    },
    #[error("the STUN server {server} didn't answer {tries} requests")]
    Silent { server: SocketAddr, tries: u32 },
}

#[derive(Debug, thiserror::Error)]
#[error("send a hole-punching packet to {target}")]
pub struct PunchError {
    target: SocketAddr,
    #[source]
    source: std::io::Error,
}

#[derive(Debug, thiserror::Error)]
pub enum QuicConfigError {
    #[error(transparent)]
    Tls(#[from] artisan_api::tls::TlsConfigError),
    #[error("use the TLS configuration for QUIC")]
    Cipher(#[source] quinn::crypto::rustls::NoInitialCipherSuite),
    #[error("set the QUIC idle timeout")]
    Idle(#[source] quinn::VarIntBoundsExceeded),
    #[error("hand the punched UDP socket to QUIC")]
    Endpoint(#[source] std::io::Error),
}

#[derive(Debug, thiserror::Error)]
pub enum ReadFrameError {
    #[error("read a frame from the punched path")]
    Read(#[source] quinn::ReadExactError),
    #[error("a frame on the punched path claims {bytes} bytes, more than {MAX_FRAME_BYTES}")]
    TooLarge { bytes: u32 },
}

pub async fn bind() -> Result<UdpSocket, ReflectError> {
    UdpSocket::bind(SocketAddr::from(([0, 0, 0, 0], 0)))
        .await
        .map_err(ReflectError::Bind)
}

pub async fn reflect(socket: &UdpSocket, server: &str) -> Result<SocketAddr, ReflectError> {
    let target = tokio::net::lookup_host(server)
        .await
        .map_err(|source| ReflectError::Resolve {
            server: server.to_owned(),
            source,
        })?
        .find(SocketAddr::is_ipv4)
        .ok_or_else(|| ReflectError::NoAddress {
            server: server.to_owned(),
        })?;
    let mut transaction: stun::TransactionId = [0; 12];
    getrandom::fill(&mut transaction).map_err(ReflectError::Random)?;
    let request = stun::binding_request(&transaction);
    let mut answer = [0_u8; 576];
    for _ in 0..STUN_TRIES {
        socket
            .send_to(&request, target)
            .await
            .map_err(|source| ReflectError::Send {
                server: target,
                source,
            })?;
        let deadline = tokio::time::Instant::now() + STUN_WAIT;
        while let Ok(received) =
            tokio::time::timeout_at(deadline, socket.recv_from(&mut answer)).await
        {
            let (bytes, from) = received.map_err(|source| ReflectError::Receive {
                server: target,
                source,
            })?;
            if from != target {
                continue;
            }
            match stun::mapped_address(&answer[..bytes], &transaction) {
                Ok(mapped) => return Ok(mapped),
                Err(error) => tracing::debug!(%target, %error, "ignored a STUN answer"),
            }
        }
    }
    Err(ReflectError::Silent {
        server: target,
        tries: STUN_TRIES,
    })
}

pub async fn punch(socket: &UdpSocket, targets: &[SocketAddr]) -> Result<(), PunchError> {
    for _ in 0..PUNCHES {
        for target in targets {
            socket
                .send_to(PUNCH_PAYLOAD, target)
                .await
                .map_err(|source| PunchError {
                    target: *target,
                    source,
                })?;
        }
        tokio::time::sleep(PUNCH_GAP).await;
    }
    Ok(())
}

fn transport() -> Result<Arc<quinn::TransportConfig>, QuicConfigError> {
    let mut transport = quinn::TransportConfig::default();
    transport
        .keep_alive_interval(Some(KEEP_ALIVE))
        .max_idle_timeout(Some(
            quinn::IdleTimeout::try_from(IDLE_TIMEOUT).map_err(QuicConfigError::Idle)?,
        ));
    Ok(Arc::new(transport))
}

pub fn endpoint(
    socket: UdpSocket,
    server: Option<quinn::ServerConfig>,
) -> Result<quinn::Endpoint, QuicConfigError> {
    let socket = socket.into_std().map_err(QuicConfigError::Endpoint)?;
    quinn::Endpoint::new(
        quinn::EndpointConfig::default(),
        server,
        socket,
        Arc::new(quinn::TokioRuntime),
    )
    .map_err(QuicConfigError::Endpoint)
}

pub(crate) fn client_config(
    forge_fingerprint: &str,
) -> Result<quinn::ClientConfig, QuicConfigError> {
    let tls = artisan_api::tls::quic_client_config(forge_fingerprint)?;
    let crypto =
        quinn::crypto::rustls::QuicClientConfig::try_from(tls).map_err(QuicConfigError::Cipher)?;
    let mut config = quinn::ClientConfig::new(Arc::new(crypto));
    config.transport_config(transport()?);
    Ok(config)
}

pub fn server_config(
    identity: &artisan_api::tls::Identity,
) -> Result<quinn::ServerConfig, QuicConfigError> {
    let tls = artisan_api::tls::quic_server_config(identity)?;
    let crypto =
        quinn::crypto::rustls::QuicServerConfig::try_from(tls).map_err(QuicConfigError::Cipher)?;
    let mut config = quinn::ServerConfig::with_crypto(Arc::new(crypto));
    config.transport_config(transport()?);
    Ok(config)
}

pub async fn write_frame(
    send: &mut quinn::SendStream,
    bytes: &[u8],
) -> Result<(), quinn::WriteError> {
    let length =
        u32::try_from(bytes.len()).expect("invariant: Relay frames are far smaller than 4 GiB");
    send.write_all(&length.to_be_bytes()).await?;
    send.write_all(bytes).await
}

pub async fn read_frame(recv: &mut quinn::RecvStream) -> Result<Option<Vec<u8>>, ReadFrameError> {
    let mut length = [0_u8; 4];
    match recv.read_exact(&mut length).await {
        Ok(()) => {}
        Err(quinn::ReadExactError::FinishedEarly(0)) => return Ok(None),
        Err(error) => return Err(ReadFrameError::Read(error)),
    }
    let bytes = u32::from_be_bytes(length);
    if bytes > MAX_FRAME_BYTES {
        return Err(ReadFrameError::TooLarge { bytes });
    }
    let mut frame = vec![0_u8; bytes as usize];
    recv.read_exact(&mut frame)
        .await
        .map_err(ReadFrameError::Read)?;
    Ok(Some(frame))
}
