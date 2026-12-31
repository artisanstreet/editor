pub use crate::pin::ForgePin;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, WebPkiSupportedAlgorithms};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::server::{ClientHello, ResolvesServerCert};
use rustls::sign::CertifiedKey;
use rustls::{DistinguishedName, SignatureScheme};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Debug, thiserror::Error)]
#[error("generate a self-signed certificate for {name}")]
pub struct GenerateIdentityError {
    name: String,
    #[source]
    source: rcgen::Error,
}

#[derive(Debug, thiserror::Error)]
pub enum DecodeIdentityError {
    #[error("decode the certificate's base64")]
    Certificate(#[source] base64::DecodeError),
    #[error("decode the private key's base64")]
    Key(#[source] base64::DecodeError),
}

#[derive(Debug, thiserror::Error)]
pub enum TlsConfigError {
    #[error("choose TLS 1.3")]
    Versions(#[source] rustls::Error),
    #[error("decode this device's identity")]
    Decode(#[source] DecodeIdentityError),
    #[error("load this device's certificate and key")]
    LoadIdentity(#[source] rustls::Error),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Identity {
    pub certificate: String,
    pub key: crate::Secret,
}

#[derive(Clone, Debug)]
pub struct Identities {
    pub classical: Identity,
    pub ml_dsa: Identity,
}

impl Identities {
    pub fn generate(name: &str) -> Result<Self, GenerateIdentityError> {
        Ok(Self {
            classical: Identity::generate(name)?,
            ml_dsa: Identity::generate_ml_dsa(name)?,
        })
    }

    #[must_use]
    pub const fn facing(&self, pin: &ForgePin) -> &Identity {
        match pin {
            ForgePin::Classical(_) => &self.classical,
            ForgePin::MlDsa(_) => &self.ml_dsa,
        }
    }
}

impl Identity {
    pub fn generate(name: &str) -> Result<Self, GenerateIdentityError> {
        Self::signed_with(&rcgen::PKCS_ECDSA_P256_SHA256, name)
    }

    pub fn generate_ml_dsa(name: &str) -> Result<Self, GenerateIdentityError> {
        Self::signed_with(&rcgen::PKCS_ML_DSA_65, name)
    }

    fn signed_with(
        algorithm: &'static rcgen::SignatureAlgorithm,
        name: &str,
    ) -> Result<Self, GenerateIdentityError> {
        let failed = |source| GenerateIdentityError {
            name: name.to_owned(),
            source,
        };
        let key = rcgen::KeyPair::generate_for(algorithm).map_err(failed)?;
        let certificate = rcgen::CertificateParams::new(vec![name.to_owned()])
            .and_then(|params| params.self_signed(&key))
            .map_err(failed)?;
        Ok(Self {
            certificate: STANDARD.encode(certificate.der()),
            key: crate::Secret::new(STANDARD.encode(key.serialize_der())),
        })
    }

    pub fn certificate_der(&self) -> Result<CertificateDer<'static>, DecodeIdentityError> {
        Ok(CertificateDer::from(
            STANDARD
                .decode(&self.certificate)
                .map_err(DecodeIdentityError::Certificate)?,
        ))
    }

    pub fn key_der(&self) -> Result<PrivateKeyDer<'static>, DecodeIdentityError> {
        Ok(PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(
            STANDARD
                .decode(self.key.expose())
                .map_err(DecodeIdentityError::Key)?,
        )))
    }

    fn ders(
        &self,
    ) -> Result<(Vec<CertificateDer<'static>>, PrivateKeyDer<'static>), TlsConfigError> {
        let certificate = self.certificate_der().map_err(TlsConfigError::Decode)?;
        let key = self.key_der().map_err(TlsConfigError::Decode)?;
        Ok((vec![certificate], key))
    }
}

#[must_use]
pub fn certificate_id(certificate: &CertificateDer<'_>) -> String {
    STANDARD.encode(certificate.as_ref())
}

#[must_use]
pub fn provider() -> Arc<CryptoProvider> {
    Arc::new(hybrid_provider())
}

pub fn use_hybrid_key_exchange_by_default() {
    hybrid_provider().install_default().expect(
        "invariant: each program chooses its TLS provider once, before its first connection",
    );
}

fn hybrid_provider() -> CryptoProvider {
    let mut provider = rustls::crypto::ring::default_provider();
    provider.key_provider = rustls::crypto::aws_lc_rs::default_provider().key_provider;
    provider
        .kx_groups
        .insert(0, rustls::crypto::aws_lc_rs::kx_group::X25519MLKEM768);
    provider
}

#[must_use]
pub fn fingerprint(certificate_der: &[u8]) -> String {
    use sha2::Digest;
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let digest = sha2::Sha256::digest(certificate_der);
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        hex.push(char::from(HEX[usize::from(byte >> 4)]));
        hex.push(char::from(HEX[usize::from(byte & 0x0f)]));
    }
    hex
}

#[derive(Debug, thiserror::Error)]
#[error("decode the certificate's base64")]
pub struct DecodeCertificateError(#[source] base64::DecodeError);

pub fn fingerprint_of(certificate: &str) -> Result<String, DecodeCertificateError> {
    Ok(fingerprint(
        &STANDARD
            .decode(certificate)
            .map_err(DecodeCertificateError)?,
    ))
}

pub fn ml_dsa_pin(certificate: &str) -> Result<ForgePin, DecodeCertificateError> {
    fingerprint_of(certificate).map(ForgePin::MlDsa)
}

const ALPN: [&[u8]; 2] = [b"h2", b"http/1.1"];

pub fn client_config(
    identity: &Identity,
    pin: impl Into<ForgePin>,
) -> Result<rustls::ClientConfig, TlsConfigError> {
    let pin = pin.into();
    let verifier = Arc::new(PinnedServer {
        pinned: pin.digest().to_owned(),
        signatures: HandshakeSignatures::new(Accepted::from_forge(&pin)),
    });
    client_with(provider(), verifier, identity, &ALPN)
}

pub fn relay_carrier_config(identity: &Identity) -> Result<rustls::ClientConfig, TlsConfigError> {
    let verifier = Arc::new(NoiseAuthenticatedServer(HandshakeSignatures::new(
        Accepted::Either,
    )));
    client_with(provider(), verifier, identity, &[b"http/1.1"])
}

fn client_with(
    provider: Arc<CryptoProvider>,
    verifier: Arc<dyn ServerCertVerifier>,
    identity: &Identity,
    alpn: &[&[u8]],
) -> Result<rustls::ClientConfig, TlsConfigError> {
    let (certificates, key) = identity.ders()?;
    let mut config = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(TlsConfigError::Versions)?
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_client_auth_cert(certificates, key)
        .map_err(TlsConfigError::LoadIdentity)?;
    config.alpn_protocols = alpn.iter().map(|protocol| protocol.to_vec()).collect();
    Ok(config)
}

#[derive(Debug)]
struct ForgeCertificates {
    classical: Arc<CertifiedKey>,
    ml_dsa: Arc<CertifiedKey>,
}

impl ResolvesServerCert for ForgeCertificates {
    fn resolve(&self, client_hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        let certified = if client_hello
            .signature_schemes()
            .contains(&SignatureScheme::ML_DSA_65)
        {
            &self.ml_dsa
        } else {
            &self.classical
        };
        Some(Arc::clone(certified))
    }
}

fn certified(
    provider: &CryptoProvider,
    identity: &Identity,
) -> Result<Arc<CertifiedKey>, TlsConfigError> {
    let (certificates, key) = identity.ders()?;
    CertifiedKey::from_der(certificates, key, provider)
        .map(Arc::new)
        .map_err(TlsConfigError::LoadIdentity)
}

pub fn server_config(identities: &Identities) -> Result<rustls::ServerConfig, TlsConfigError> {
    let provider = provider();
    let verifier = Arc::new(AnyClientCertificate(HandshakeSignatures::new(
        Accepted::Either,
    )));
    let certificates = Arc::new(ForgeCertificates {
        classical: certified(&provider, &identities.classical)?,
        ml_dsa: certified(&provider, &identities.ml_dsa)?,
    });
    let mut config = rustls::ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(TlsConfigError::Versions)?
        .with_client_cert_verifier(verifier)
        .with_cert_resolver(certificates);
    config.alpn_protocols = ALPN.iter().map(|protocol| protocol.to_vec()).collect();
    Ok(config)
}

const QUIC_ALPN: &[u8] = b"artisan-frames/1";

pub fn quic_client_config(forge_fingerprint: &str) -> Result<rustls::ClientConfig, TlsConfigError> {
    let verifier = Arc::new(PinnedServer {
        pinned: forge_fingerprint.to_ascii_lowercase(),
        signatures: HandshakeSignatures::new(Accepted::Either),
    });
    let mut config = rustls::ClientConfig::builder_with_provider(provider())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(TlsConfigError::Versions)?
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_no_client_auth();
    config.alpn_protocols = vec![QUIC_ALPN.to_vec()];
    Ok(config)
}

pub fn quic_server_config(identity: &Identity) -> Result<rustls::ServerConfig, TlsConfigError> {
    let (certificates, key) = identity.ders()?;
    let mut config = rustls::ServerConfig::builder_with_provider(provider())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(TlsConfigError::Versions)?
        .with_no_client_auth()
        .with_single_cert(certificates, key)
        .map_err(TlsConfigError::LoadIdentity)?;
    config.alpn_protocols = vec![QUIC_ALPN.to_vec()];
    Ok(config)
}

#[derive(Clone, Copy, Debug)]
enum Accepted {
    Classical,
    MlDsa,
    Either,
}

impl Accepted {
    const fn from_forge(pin: &ForgePin) -> Self {
        match pin {
            ForgePin::Classical(_) => Self::Classical,
            ForgePin::MlDsa(_) => Self::MlDsa,
        }
    }
}

#[derive(Debug)]
struct HandshakeSignatures {
    algorithms: WebPkiSupportedAlgorithms,
    accepted: Accepted,
}

impl HandshakeSignatures {
    fn new(accepted: Accepted) -> Self {
        Self {
            algorithms: rustls::crypto::aws_lc_rs::default_provider()
                .signature_verification_algorithms,
            accepted,
        }
    }

    fn tls12(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.algorithms)
    }

    fn tls13(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.algorithms)
    }

    fn schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms
            .supported_schemes()
            .into_iter()
            .filter(|scheme| {
                let ml_dsa = *scheme == SignatureScheme::ML_DSA_65;
                match self.accepted {
                    Accepted::Classical => !ml_dsa,
                    Accepted::MlDsa => ml_dsa,
                    Accepted::Either => true,
                }
            })
            .collect()
    }
}

#[derive(Debug)]
struct PinnedServer {
    pinned: String,
    signatures: HandshakeSignatures,
}

impl ServerCertVerifier for PinnedServer {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        if fingerprint(end_entity.as_ref()) == self.pinned {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::General(
                "this is not the paired Forge".into(),
            ))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.signatures.tls12(message, cert, dss)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.signatures.tls13(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.signatures.schemes()
    }
}

#[derive(Debug)]
struct NoiseAuthenticatedServer(HandshakeSignatures);

impl ServerCertVerifier for NoiseAuthenticatedServer {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.0.tls12(message, cert, dss)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.0.tls13(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.schemes()
    }
}

#[derive(Debug)]
struct AnyClientCertificate(HandshakeSignatures);

impl ClientCertVerifier for AnyClientCertificate {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _now: UnixTime,
    ) -> Result<ClientCertVerified, rustls::Error> {
        Ok(ClientCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.0.tls12(message, cert, dss)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.0.tls13(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.schemes()
    }
}
