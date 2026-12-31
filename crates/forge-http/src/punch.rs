use artisan_account::KeyExchange;
use artisan_account::punch::{self, MAX_CANDIDATES, PunchAnswer, PunchOffer};
use artisan_api::tls::Identity;
use std::net::SocketAddr;

const CONCURRENT_PUNCHES: usize = 4;

static PUNCHES: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(CONCURRENT_PUNCHES);

#[derive(Debug, thiserror::Error)]
pub(crate) enum OpenPunchError {
    #[error("the punch offer lists {count} addresses, more than {MAX_CANDIDATES}")]
    TooMany { count: usize },
    #[error("the punch offer lists no IPv4 address")]
    NoCandidate,
    #[error("{CONCURRENT_PUNCHES} punches are already in progress")]
    Busy,
    #[error("learn Forge's public UDP address")]
    Reflect(#[from] punch::ReflectError),
    #[error("make a certificate for the punched path")]
    Identity(#[from] artisan_api::tls::GenerateIdentityError),
    #[error("read the punched path's certificate")]
    Certificate(#[from] artisan_api::tls::DecodeIdentityError),
    #[error(transparent)]
    Quic(#[from] punch::QuicConfigError),
    #[error(transparent)]
    Punch(#[from] punch::PunchError),
}

pub(crate) struct Opened {
    pub(crate) answer: PunchAnswer,
    pub(crate) endpoint: quinn::Endpoint,
    pub(crate) _slot: tokio::sync::SemaphorePermit<'static>,
}

pub(crate) async fn open(
    offer: PunchOffer,
    exchange: KeyExchange,
    stun_server: &str,
) -> Result<Opened, OpenPunchError> {
    if offer.editor.len() > MAX_CANDIDATES {
        return Err(OpenPunchError::TooMany {
            count: offer.editor.len(),
        });
    }
    let editor: Vec<SocketAddr> = offer
        .editor
        .into_iter()
        .filter(SocketAddr::is_ipv4)
        .collect();
    if editor.is_empty() {
        return Err(OpenPunchError::NoCandidate);
    }
    let slot = PUNCHES
        .try_acquire()
        .map_err(|_no_permit| OpenPunchError::Busy)?;
    let socket = punch::bind().await?;
    let mapped = punch::reflect(&socket, stun_server).await?;
    let identity = match exchange {
        KeyExchange::Hybrid => Identity::generate_ml_dsa(punch::SERVER_NAME)?,
        KeyExchange::Classical => Identity::generate(punch::SERVER_NAME)?,
    };
    let fingerprint = artisan_api::tls::fingerprint(identity.certificate_der()?.as_ref());
    let server = punch::server_config(&identity)?;
    punch::punch(&socket, &editor).await?;
    let endpoint = punch::endpoint(socket, Some(server))?;
    Ok(Opened {
        answer: PunchAnswer {
            forge: vec![mapped],
            fingerprint,
        },
        endpoint,
        _slot: slot,
    })
}
