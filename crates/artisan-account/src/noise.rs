use crate::ml_dsa::{self, MlDsaKey, MlDsaPair};
use ml_kem::kem::{Decapsulate as _, Encapsulate as _, Kem as _, KeyExport as _};
use ml_kem::{MlKem768, ml_kem_768};

const CLASSICAL_PROTOCOL: &str = "Noise_XX_25519_ChaChaPoly_BLAKE2b";
const HYBRID_PROTOCOL: &str = "Noise_XXpsk3_25519_ChaChaPoly_BLAKE2b";
const HYBRID_PSK_SLOT: usize = 3;
const CLASSICAL_FIRST_MESSAGE: usize = 32;
const CLASSICAL_SECOND_MESSAGE: usize = 96;
const PROLOGUE_DOMAIN: &str = "ast-relay-noise-v1";
const BIND_DOMAIN: &str = "ast-relay-bind-v1";
const ROLE_INITIATOR: u8 = 0x01;
const ROLE_RESPONDER: u8 = 0x02;
const APP_MAGIC: &[u8] = b"AR1";
const APP_VERSION: u8 = 0x01;
const KIND_CONFIRM: u8 = 0x00;
const KIND_DATA: u8 = 0x01;
const MAX_APP_PLAINTEXT: usize = 60_000;
const HASH_LEN: usize = 64;
const MAX_MESSAGE: usize = 65_535;

#[derive(Debug, thiserror::Error)]
#[error("Noise channel {channel}")]
pub struct NoiseError {
    channel: String,
    #[source]
    failure: NoiseFailure,
}

#[derive(Debug, thiserror::Error)]
pub enum NoiseFailure {
    #[error("the channel name is not 1 to 64 bytes")]
    ChannelName,
    #[error("set up the Noise handshake")]
    Setup(#[source] snow::Error),
    #[error("the frame header is not AR1 version 1")]
    FrameHeader,
    #[error("the frame is cut short")]
    ShortFrame,
    #[error("the frame is for another channel")]
    OtherChannel,
    #[error("the frame kind {kind} is unknown")]
    UnknownKind { kind: u8 },
    #[error("encrypt a Noise message")]
    Encrypt(#[source] snow::Error),
    #[error("decrypt a Noise message")]
    Decrypt(#[source] snow::Error),
    #[error("the Noise handshake is over")]
    HandshakeOver,
    #[error("write a Noise handshake message")]
    WriteHandshake(#[source] snow::Error),
    #[error("read a Noise handshake message")]
    ReadHandshake(#[source] snow::Error),
    #[error("the peer only speaks the classical Noise handshake")]
    ClassicalPeer,
    #[error("the peer's ML-KEM-768 key has {bytes} bytes")]
    EncapsulationKeyLength { bytes: usize },
    #[error("the peer's ML-KEM-768 key is not valid")]
    EncapsulationKey(#[source] ml_kem::InvalidKey),
    #[error("the peer's ML-KEM-768 ciphertext has {bytes} bytes")]
    CiphertextLength { bytes: usize },
    #[error("mix the ML-KEM-768 secret into the handshake")]
    MixSecret(#[source] snow::Error),
    #[error("it is the peer's turn to send the first handshake message")]
    PeerSpeaksFirst,
    #[error("the peer's Noise key is not the expected one")]
    PeerKeyMismatch,
    #[error("finish the Noise handshake")]
    FinishHandshake(#[source] snow::Error),
    #[error("the Noise session is not open")]
    NotOpen,
    #[error("the Noise session is not confirmed")]
    NotConfirmed,
    #[error("this side's confirm was already sent")]
    ConfirmAlreadySent,
    #[error("the peer already confirmed")]
    ConfirmAlreadyReceived,
    #[error("expected the peer's confirm, got data")]
    ExpectedConfirm,
    #[error("the confirm is cut short")]
    ShortConfirm,
    #[error("the confirm is for another handshake")]
    ConfirmForAnotherHandshake,
    #[error("the initiator confirm is not signed by the client key it names")]
    InitiatorSignature,
    #[error("the Forge confirm is not signed by its enrolled key")]
    ForgeSignature,
    #[error("read the client's ML-DSA-65 key")]
    ClientKey(#[source] ml_dsa::MlDsaKeyError),
    #[error("the initiator confirm is not signed by the ML-DSA-65 key it names")]
    InitiatorMlDsaSignature,
    #[error("the Forge confirm is not signed by its registered ML-DSA-65 key")]
    ForgeMlDsaSignature,
    #[error("a confirm arrived on an open session")]
    UnexpectedConfirm,
    #[error("a message of {bytes} bytes is too large for one Noise frame")]
    TooLarge { bytes: usize },
}

impl NoiseError {
    #[must_use]
    pub const fn peer_is_classical(&self) -> bool {
        matches!(self.failure, NoiseFailure::ClassicalPeer)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyExchange {
    Hybrid,
    Classical,
}

impl KeyExchange {
    const fn protocol(self) -> &'static str {
        match self {
            Self::Hybrid => HYBRID_PROTOCOL,
            Self::Classical => CLASSICAL_PROTOCOL,
        }
    }

    const fn opened_by(first_message: &[u8]) -> Self {
        if first_message.len() == CLASSICAL_FIRST_MESSAGE {
            Self::Classical
        } else {
            Self::Hybrid
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForgeKeys {
    pub ed25519: [u8; 32],
    pub ml_dsa: Option<MlDsaKey>,
}

impl ForgeKeys {
    #[must_use]
    pub const fn attestation(&self) -> Attestation {
        match self.ml_dsa {
            Some(_) => Attestation::WithMlDsa,
            None => Attestation::Ed25519,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChannelCtx {
    pub account: String,
    pub machine: String,
    pub channel: String,
}

fn prologue_bytes(ctx: &ChannelCtx) -> Vec<u8> {
    [
        PROLOGUE_DOMAIN.as_bytes(),
        b"\0",
        ctx.account.as_bytes(),
        b"\0",
        ctx.machine.as_bytes(),
        b"\0",
        ctx.channel.as_bytes(),
    ]
    .concat()
}

fn frame(kind: u8, channel: &str, body: &[u8]) -> Result<Vec<u8>, NoiseFailure> {
    let channel_len = u8::try_from(channel.len())
        .ok()
        .filter(|len| (1..=64).contains(len))
        .ok_or(NoiseFailure::ChannelName)?;
    Ok([
        APP_MAGIC,
        &[APP_VERSION, channel_len],
        channel.as_bytes(),
        &[kind],
        body,
    ]
    .concat())
}

fn parse_frame<'a>(plaintext: &'a [u8], channel: &str) -> Result<(u8, &'a [u8]), NoiseFailure> {
    let rest = plaintext
        .strip_prefix(APP_MAGIC)
        .and_then(|rest| rest.strip_prefix(&[APP_VERSION]))
        .ok_or(NoiseFailure::FrameHeader)?;
    let (&channel_len, rest) = rest.split_first().ok_or(NoiseFailure::ShortFrame)?;
    let (name, rest) = rest
        .split_at_checked(usize::from(channel_len))
        .ok_or(NoiseFailure::ShortFrame)?;
    if name != channel.as_bytes() {
        return Err(NoiseFailure::OtherChannel);
    }
    let (&kind, body) = rest.split_first().ok_or(NoiseFailure::ShortFrame)?;
    if kind != KIND_CONFIRM && kind != KIND_DATA {
        return Err(NoiseFailure::UnknownKind { kind });
    }
    Ok((kind, body))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Attestation {
    Ed25519,
    WithMlDsa,
}

#[derive(Debug)]
struct MlDsaBinding {
    key: MlDsaKey,
    signature: Vec<u8>,
}

impl MlDsaBinding {
    fn parse(extension: &[u8]) -> Result<Option<Self>, NoiseFailure> {
        if extension.is_empty() {
            return Ok(None);
        }
        let (key, signature) = extension
            .split_at_checked(ml_dsa::KEY_BYTES)
            .ok_or(NoiseFailure::ShortConfirm)?;
        Ok(Some(Self {
            key: MlDsaKey::from_bytes(key).map_err(NoiseFailure::ClientKey)?,
            signature: signature.to_vec(),
        }))
    }
}

fn bind_message(role: u8, handshake_hash: &[u8]) -> Vec<u8> {
    [BIND_DOMAIN.as_bytes(), &[role], handshake_hash].concat()
}

fn bind_sign(ed_secret: &[u8; 32], role: u8, handshake_hash: &[u8]) -> [u8; 64] {
    use ed25519_dalek::Signer as _;
    ed25519_dalek::SigningKey::from_bytes(ed_secret)
        .sign(&bind_message(role, handshake_hash))
        .to_bytes()
}

fn bind_verify(ed_public: &[u8; 32], role: u8, handshake_hash: &[u8], signature: &[u8]) -> bool {
    let (Ok(key), Ok(signature)) = (
        ed25519_dalek::VerifyingKey::from_bytes(ed_public),
        ed25519_dalek::Signature::try_from(signature),
    ) else {
        return false;
    };
    key.verify_strict(&bind_message(role, handshake_hash), &signature)
        .is_ok()
}

#[derive(Debug)]
pub struct InitiatorConfirm {
    client_key: [u8; 32],
    signature: [u8; 64],
    ml_dsa: Option<MlDsaBinding>,
}

impl InitiatorConfirm {
    #[must_use]
    pub const fn client_key(&self) -> &[u8; 32] {
        &self.client_key
    }

    #[must_use]
    pub fn ml_dsa_hash(&self) -> Option<String> {
        self.ml_dsa.as_ref().map(|binding| binding.key.hash())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Handshake,
    Confirm,
    Open,
    Closed,
}

struct Open {
    exchange: KeyExchange,
    transport: snow::TransportState,
    handshake_hash: Vec<u8>,
    confirm_sent: bool,
    confirm_received: bool,
    attestation: Attestation,
}

impl Open {
    const fn confirmed(&self) -> bool {
        self.confirm_sent && self.confirm_received
    }

    fn seal(&mut self, channel: &str, kind: u8, body: &[u8]) -> Result<Vec<u8>, NoiseFailure> {
        let framed = frame(kind, channel, body)?;
        let mut buf = vec![0_u8; framed.len() + 16];
        let len = self
            .transport
            .write_message(&framed, &mut buf)
            .map_err(NoiseFailure::Encrypt)?;
        buf.truncate(len);
        Ok(buf)
    }

    fn open(&mut self, channel: &str, ciphertext: &[u8]) -> Result<(u8, Vec<u8>), NoiseFailure> {
        let mut buf = vec![0_u8; ciphertext.len()];
        let len = self
            .transport
            .read_message(ciphertext, &mut buf)
            .map_err(NoiseFailure::Decrypt)?;
        let (kind, body) = parse_frame(&buf[..len], channel)?;
        Ok((kind, body.to_vec()))
    }
}

enum Encapsulation {
    Unused,
    Offered(Box<ml_kem_768::DecapsulationKey>),
    Answering(Box<ml_kem_768::Ciphertext>),
    Mixed,
}

struct Handshake {
    exchange: KeyExchange,
    noise: snow::HandshakeState,
    encapsulation: Encapsulation,
}

impl Handshake {
    fn write(&mut self) -> Result<Vec<u8>, NoiseFailure> {
        let payload = match &self.encapsulation {
            Encapsulation::Offered(key) => key.encapsulation_key().to_bytes().to_vec(),
            Encapsulation::Answering(ciphertext) => ciphertext.to_vec(),
            Encapsulation::Unused | Encapsulation::Mixed => Vec::new(),
        };
        let mut message = vec![0_u8; MAX_MESSAGE];
        let written = self
            .noise
            .write_message(&payload, &mut message)
            .map_err(NoiseFailure::WriteHandshake)?;
        message.truncate(written);
        if matches!(self.encapsulation, Encapsulation::Answering(_)) {
            self.encapsulation = Encapsulation::Mixed;
        }
        Ok(message)
    }

    fn read(&mut self, message: &[u8]) -> Result<(), NoiseFailure> {
        if matches!(self.encapsulation, Encapsulation::Offered(_))
            && message.len() == CLASSICAL_SECOND_MESSAGE
        {
            return Err(NoiseFailure::ClassicalPeer);
        }
        let payload = self.read_payload(message)?;
        let Encapsulation::Offered(key) = &self.encapsulation else {
            return Ok(());
        };
        let ciphertext = ml_kem_768::Ciphertext::try_from(payload.as_slice()).map_err(
            |_length: core::array::TryFromSliceError| NoiseFailure::CiphertextLength {
                bytes: payload.len(),
            },
        )?;
        let secret = key.decapsulate(&ciphertext);
        self.mix(&secret)?;
        self.encapsulation = Encapsulation::Mixed;
        Ok(())
    }

    fn answer(&mut self, first_message: &[u8]) -> Result<(), NoiseFailure> {
        let payload = self.read_payload(first_message)?;
        let encoded =
            payload
                .as_slice()
                .try_into()
                .map_err(|_length: core::array::TryFromSliceError| {
                    NoiseFailure::EncapsulationKeyLength {
                        bytes: payload.len(),
                    }
                })?;
        let key =
            ml_kem_768::EncapsulationKey::new(encoded).map_err(NoiseFailure::EncapsulationKey)?;
        let (ciphertext, secret) = key.encapsulate();
        self.mix(&secret)?;
        self.encapsulation = Encapsulation::Answering(Box::new(ciphertext));
        Ok(())
    }

    fn read_payload(&mut self, message: &[u8]) -> Result<Vec<u8>, NoiseFailure> {
        let mut payload = vec![0_u8; message.len()];
        let read = self
            .noise
            .read_message(message, &mut payload)
            .map_err(NoiseFailure::ReadHandshake)?;
        payload.truncate(read);
        Ok(payload)
    }

    fn mix(&mut self, secret: &[u8]) -> Result<(), NoiseFailure> {
        self.noise
            .set_psk(HYBRID_PSK_SLOT, secret)
            .map_err(NoiseFailure::MixSecret)
    }
}

struct Keys {
    static_secret: zeroize::Zeroizing<[u8; 32]>,
    prologue: Vec<u8>,
    fixed_ephemeral: Option<[u8; 32]>,
}

impl Keys {
    fn build(
        &self,
        exchange: KeyExchange,
        initiator: bool,
    ) -> Result<snow::HandshakeState, NoiseFailure> {
        let protocol = exchange.protocol().parse().map_err(NoiseFailure::Setup)?;
        let mut builder = snow::Builder::new(protocol)
            .prologue(&self.prologue)
            .and_then(|builder| builder.local_private_key(self.static_secret.as_slice()))
            .map_err(NoiseFailure::Setup)?;
        if let Some(ephemeral) = &self.fixed_ephemeral {
            builder = builder.fixed_ephemeral_key_for_testing_only(ephemeral);
        }
        if initiator {
            builder.build_initiator()
        } else {
            builder.build_responder()
        }
        .map_err(NoiseFailure::Setup)
    }
}

enum State {
    Listening(Box<Keys>),
    Handshake(Box<Handshake>),
    Open(Box<Open>),
    Closed,
}

pub struct NoiseChannel {
    state: State,
    channel: String,
    expected_peer_static: Option<[u8; 32]>,
}

impl std::fmt::Debug for NoiseChannel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NoiseChannel")
            .field("channel", &self.channel)
            .field("phase", &self.phase())
            .finish_non_exhaustive()
    }
}

impl NoiseChannel {
    pub fn initiator(
        exchange: KeyExchange,
        static_secret: &[u8; 32],
        peer_static: Option<[u8; 32]>,
        ctx: ChannelCtx,
    ) -> Result<Self, NoiseError> {
        Self::dial(exchange, static_secret, peer_static, ctx, None)
    }

    #[must_use]
    pub fn responder(
        static_secret: &[u8; 32],
        peer_static: Option<[u8; 32]>,
        ctx: ChannelCtx,
    ) -> Self {
        Self::listen(static_secret, peer_static, ctx, None)
    }

    fn dial(
        exchange: KeyExchange,
        static_secret: &[u8; 32],
        expected_peer_static: Option<[u8; 32]>,
        ctx: ChannelCtx,
        fixed_ephemeral: Option<[u8; 32]>,
    ) -> Result<Self, NoiseError> {
        let keys = Keys {
            static_secret: zeroize::Zeroizing::new(*static_secret),
            prologue: prologue_bytes(&ctx),
            fixed_ephemeral,
        };
        let noise = keys.build(exchange, true).map_err(|failure| NoiseError {
            channel: ctx.channel.clone(),
            failure,
        })?;
        let encapsulation = match exchange {
            KeyExchange::Hybrid => Encapsulation::Offered(Box::new(MlKem768::generate_keypair().0)),
            KeyExchange::Classical => Encapsulation::Unused,
        };
        Ok(Self {
            state: State::Handshake(Box::new(Handshake {
                exchange,
                noise,
                encapsulation,
            })),
            channel: ctx.channel,
            expected_peer_static,
        })
    }

    fn listen(
        static_secret: &[u8; 32],
        expected_peer_static: Option<[u8; 32]>,
        ctx: ChannelCtx,
        fixed_ephemeral: Option<[u8; 32]>,
    ) -> Self {
        Self {
            state: State::Listening(Box::new(Keys {
                static_secret: zeroize::Zeroizing::new(*static_secret),
                prologue: prologue_bytes(&ctx),
                fixed_ephemeral,
            })),
            channel: ctx.channel,
            expected_peer_static,
        }
    }

    #[must_use]
    pub fn phase(&self) -> Phase {
        match &self.state {
            State::Listening(_) | State::Handshake(_) => Phase::Handshake,
            State::Open(open) if open.confirmed() => Phase::Open,
            State::Open(_) => Phase::Confirm,
            State::Closed => Phase::Closed,
        }
    }

    #[must_use]
    pub fn exchange(&self) -> Option<KeyExchange> {
        match &self.state {
            State::Handshake(handshake) => Some(handshake.exchange),
            State::Open(open) => Some(open.exchange),
            State::Listening(_) | State::Closed => None,
        }
    }

    fn failed(&self, failure: NoiseFailure) -> NoiseError {
        NoiseError {
            channel: self.channel.clone(),
            failure,
        }
    }

    pub fn next_handshake_message(&mut self, out: &mut Vec<u8>) -> Result<(), NoiseError> {
        let written = match &mut self.state {
            State::Listening(_) => Err(NoiseFailure::PeerSpeaksFirst),
            State::Handshake(handshake) => handshake
                .write()
                .map(|message| out.extend_from_slice(&message)),
            State::Open(_) | State::Closed => Err(NoiseFailure::HandshakeOver),
        };
        written
            .and_then(|()| self.finish_handshake())
            .map_err(|failure| self.failed(failure))
    }

    pub fn receive_handshake_message(&mut self, message: &[u8]) -> Result<(), NoiseError> {
        let read = match &mut self.state {
            State::Listening(keys) => Self::accept(keys, message).map(|handshake| {
                self.state = State::Handshake(Box::new(handshake));
            }),
            State::Handshake(handshake) => handshake.read(message).and_then(|()| {
                match (
                    self.expected_peer_static,
                    handshake.noise.get_remote_static(),
                ) {
                    (Some(expected), Some(remote)) if remote != expected.as_slice() => {
                        Err(NoiseFailure::PeerKeyMismatch)
                    }
                    (Some(_) | None, Some(_) | None) => Ok(()),
                }
            }),
            State::Open(_) | State::Closed => Err(NoiseFailure::HandshakeOver),
        };
        if matches!(
            read,
            Err(NoiseFailure::PeerKeyMismatch | NoiseFailure::ClassicalPeer)
        ) {
            self.state = State::Closed;
        }
        read.and_then(|()| self.finish_handshake())
            .map_err(|failure| self.failed(failure))
    }

    fn accept(keys: &Keys, first_message: &[u8]) -> Result<Handshake, NoiseFailure> {
        let exchange = KeyExchange::opened_by(first_message);
        let mut handshake = Handshake {
            exchange,
            noise: keys.build(exchange, false)?,
            encapsulation: Encapsulation::Unused,
        };
        match exchange {
            KeyExchange::Hybrid => handshake.answer(first_message)?,
            KeyExchange::Classical => handshake.read(first_message)?,
        }
        Ok(handshake)
    }

    fn finish_handshake(&mut self) -> Result<(), NoiseFailure> {
        let State::Handshake(handshake) = &self.state else {
            return Ok(());
        };
        if !handshake.noise.is_handshake_finished() {
            return Ok(());
        }
        let State::Handshake(handshake) = std::mem::replace(&mut self.state, State::Closed) else {
            return Ok(());
        };
        let exchange = handshake.exchange;
        let handshake_hash = handshake.noise.get_handshake_hash().to_vec();
        let transport = handshake
            .noise
            .into_transport_mode()
            .map_err(NoiseFailure::FinishHandshake)?;
        self.state = State::Open(Box::new(Open {
            exchange,
            transport,
            handshake_hash,
            confirm_sent: false,
            confirm_received: false,
            attestation: Attestation::Ed25519,
        }));
        Ok(())
    }

    fn with_open<T>(
        &mut self,
        step: impl FnOnce(&mut Open, &str) -> Result<T, NoiseFailure>,
    ) -> Result<T, NoiseError> {
        let outcome = match &mut self.state {
            State::Open(open) => step(open, &self.channel),
            State::Listening(_) | State::Handshake(_) | State::Closed => Err(NoiseFailure::NotOpen),
        };
        outcome.map_err(|failure| self.failed(failure))
    }

    fn closing_on_error<T>(
        &mut self,
        step: impl FnOnce(&mut Open, &str) -> Result<T, NoiseFailure>,
    ) -> Result<T, NoiseError> {
        let opened = matches!(self.state, State::Open(_));
        let outcome = self.with_open(step);
        if opened && outcome.is_err() {
            self.state = State::Closed;
        }
        outcome
    }

    pub fn emit_initiator_confirm(
        &mut self,
        own_cnf_secret: &[u8; 32],
        attestation: Attestation,
    ) -> Result<Vec<u8>, NoiseError> {
        self.with_open(|open, channel| {
            if open.confirm_sent {
                return Err(NoiseFailure::ConfirmAlreadySent);
            }
            let client_key = ed25519_dalek::SigningKey::from_bytes(own_cnf_secret)
                .verifying_key()
                .to_bytes();
            let signature = bind_sign(own_cnf_secret, ROLE_INITIATOR, &open.handshake_hash);
            let mut body = [open.handshake_hash.as_slice(), &client_key, &signature].concat();
            if attestation == Attestation::WithMlDsa {
                let pair = MlDsaPair::beside_ed25519(own_cnf_secret);
                body.extend_from_slice(pair.key().as_bytes());
                body.extend(pair.sign(&bind_message(ROLE_INITIATOR, &open.handshake_hash)));
            }
            let sealed = open.seal(channel, KIND_CONFIRM, &body)?;
            open.confirm_sent = true;
            Ok(sealed)
        })
    }

    pub fn receive_initiator_confirm(
        &mut self,
        ciphertext: &[u8],
    ) -> Result<InitiatorConfirm, NoiseError> {
        self.closing_on_error(|open, channel| {
            let (kind, body) = open.open(channel, ciphertext)?;
            if kind != KIND_CONFIRM {
                return Err(NoiseFailure::ExpectedConfirm);
            }
            let (hash, rest) = body
                .split_at_checked(HASH_LEN)
                .ok_or(NoiseFailure::ShortConfirm)?;
            if hash != open.handshake_hash.as_slice() {
                return Err(NoiseFailure::ConfirmForAnotherHandshake);
            }
            let (client_key, signature) = rest
                .split_first_chunk::<32>()
                .ok_or(NoiseFailure::ShortConfirm)?;
            let (signature, extension) = signature
                .split_first_chunk::<64>()
                .ok_or(NoiseFailure::ShortConfirm)?;
            Ok(InitiatorConfirm {
                client_key: *client_key,
                signature: *signature,
                ml_dsa: MlDsaBinding::parse(extension)?,
            })
        })
    }

    pub fn accept_initiator_confirm(
        &mut self,
        confirm: &InitiatorConfirm,
    ) -> Result<(), NoiseError> {
        self.closing_on_error(|open, _| {
            if open.confirm_received {
                return Err(NoiseFailure::ConfirmAlreadyReceived);
            }
            if !bind_verify(
                &confirm.client_key,
                ROLE_INITIATOR,
                &open.handshake_hash,
                &confirm.signature,
            ) {
                return Err(NoiseFailure::InitiatorSignature);
            }
            if let Some(binding) = &confirm.ml_dsa {
                let message = bind_message(ROLE_INITIATOR, &open.handshake_hash);
                if !binding.key.verify(&message, &binding.signature) {
                    return Err(NoiseFailure::InitiatorMlDsaSignature);
                }
                open.attestation = Attestation::WithMlDsa;
            }
            open.confirm_received = true;
            Ok(())
        })
    }

    pub fn emit_responder_confirm(
        &mut self,
        own_cnf_secret: &[u8; 32],
    ) -> Result<Vec<u8>, NoiseError> {
        self.with_open(|open, channel| {
            if open.confirm_sent {
                return Err(NoiseFailure::ConfirmAlreadySent);
            }
            let signature = bind_sign(own_cnf_secret, ROLE_RESPONDER, &open.handshake_hash);
            let mut body = [open.handshake_hash.as_slice(), &signature].concat();
            if open.attestation == Attestation::WithMlDsa {
                body.extend(
                    MlDsaPair::beside_ed25519(own_cnf_secret)
                        .sign(&bind_message(ROLE_RESPONDER, &open.handshake_hash)),
                );
            }
            let sealed = open.seal(channel, KIND_CONFIRM, &body)?;
            open.confirm_sent = true;
            Ok(sealed)
        })
    }

    pub fn receive_responder_confirm(
        &mut self,
        ciphertext: &[u8],
        forge: &ForgeKeys,
    ) -> Result<(), NoiseError> {
        self.closing_on_error(|open, channel| {
            if open.confirm_received {
                return Err(NoiseFailure::ConfirmAlreadyReceived);
            }
            let (kind, body) = open.open(channel, ciphertext)?;
            if kind != KIND_CONFIRM {
                return Err(NoiseFailure::ExpectedConfirm);
            }
            let (hash, signature) = body
                .split_at_checked(HASH_LEN)
                .ok_or(NoiseFailure::ShortConfirm)?;
            if hash != open.handshake_hash.as_slice() {
                return Err(NoiseFailure::ConfirmForAnotherHandshake);
            }
            let (signature, ml_dsa_signature) = signature
                .split_at_checked(64)
                .ok_or(NoiseFailure::ShortConfirm)?;
            if !bind_verify(
                &forge.ed25519,
                ROLE_RESPONDER,
                &open.handshake_hash,
                signature,
            ) {
                return Err(NoiseFailure::ForgeSignature);
            }
            if let Some(key) = &forge.ml_dsa {
                let message = bind_message(ROLE_RESPONDER, &open.handshake_hash);
                if !key.verify(&message, ml_dsa_signature) {
                    return Err(NoiseFailure::ForgeMlDsaSignature);
                }
            }
            open.confirm_received = true;
            Ok(())
        })
    }

    pub fn seal(&mut self, plaintext: &[u8]) -> Result<Vec<u8>, NoiseError> {
        self.with_open(|open, channel| {
            if plaintext.len() > MAX_APP_PLAINTEXT {
                return Err(NoiseFailure::TooLarge {
                    bytes: plaintext.len(),
                });
            }
            if !open.confirmed() {
                return Err(NoiseFailure::NotConfirmed);
            }
            open.seal(channel, KIND_DATA, plaintext)
        })
    }

    pub fn receive_data(&mut self, ciphertext: &[u8]) -> Result<Vec<u8>, NoiseError> {
        self.closing_on_error(|open, channel| {
            if !open.confirmed() {
                return Err(NoiseFailure::NotConfirmed);
            }
            let (kind, body) = open.open(channel, ciphertext)?;
            if kind != KIND_DATA {
                return Err(NoiseFailure::UnexpectedConfirm);
            }
            Ok(body)
        })
    }
}

#[cfg(test)]
#[path = "../tests/account/noise.rs"]
mod tests;
