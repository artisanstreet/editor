use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use num_bigint::BigUint;
use ring::rand::SystemRandom;
use ring::{aead, agreement, digest, hkdf, hmac, signature};
use serde::{Deserialize, Serialize};

const POINT_BYTES: usize = 65;
const P256_FIELD: [u8; 32] = [
    0xff, 0xff, 0xff, 0xff, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
];
const P256_B: [u8; 32] = [
    0x5a, 0xc6, 0x35, 0xd8, 0xaa, 0x3a, 0x93, 0xe7, 0xb3, 0xeb, 0xbd, 0x55, 0x76, 0x98, 0x86, 0xbc,
    0x65, 0x1d, 0x06, 0xb0, 0xcc, 0x53, 0xb0, 0xf6, 0x3b, 0xce, 0x3c, 0x3e, 0x27, 0xd2, 0x60, 0x4b,
];
const SIGNATURE_BYTES: usize = 64;
const FORGE_TO_BROWSER: &[u8] = b"artisan-browser/2 forge to browser";
const BROWSER_TO_FORGE: &[u8] = b"artisan-browser/2 browser to forge";
pub(crate) const FORGE_SIGNS: &[u8] = b"artisan-browser/2 forge\n";
pub(crate) const BROWSER_SIGNS: &[u8] = b"artisan-browser/2 browser\n";

#[derive(Debug, thiserror::Error)]
#[error("the system's random source failed")]
pub(crate) struct RandomError;

#[derive(Debug, thiserror::Error)]
pub(crate) enum KeyShapeError {
    #[error("isn't base64url")]
    Encoding(#[source] base64::DecodeError),
    #[error("is {got} bytes, not {wanted}")]
    Length { got: usize, wanted: usize },
    #[error("isn't an uncompressed P-256 point")]
    Point,
    #[error("isn't 64 hex digits")]
    Hex,
}

fn decode_exact(text: &str, wanted: usize) -> Result<Vec<u8>, KeyShapeError> {
    let bytes = URL_SAFE_NO_PAD
        .decode(text)
        .map_err(KeyShapeError::Encoding)?;
    if bytes.len() == wanted {
        Ok(bytes)
    } else {
        Err(KeyShapeError::Length {
            got: bytes.len(),
            wanted,
        })
    }
}

fn decode_point(text: &str) -> Result<Vec<u8>, KeyShapeError> {
    let bytes = decode_exact(text, POINT_BYTES)?;
    match bytes.split_first() {
        Some((0x04, coordinates)) if on_p256(coordinates) => Ok(bytes),
        Some(_) | None => Err(KeyShapeError::Point),
    }
}

fn on_p256(coordinates: &[u8]) -> bool {
    let field = BigUint::from_bytes_be(&P256_FIELD);
    let (x, y) = coordinates.split_at(POINT_BYTES / 2);
    let x = BigUint::from_bytes_be(x);
    let y = BigUint::from_bytes_be(y);
    if x >= field || y >= field {
        return false;
    }
    let b = BigUint::from_bytes_be(&P256_B);
    let three_x = (&x * 3_u32) % &field;
    let right = ((&x * &x * &x) % &field + &field - three_x + b) % &field;
    (&y * &y) % &field == right
}

fn encode(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub(crate) struct BrowserIdentity(Vec<u8>);

impl TryFrom<String> for BrowserIdentity {
    type Error = KeyShapeError;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        decode_point(&text).map(Self)
    }
}

impl From<BrowserIdentity> for String {
    fn from(identity: BrowserIdentity) -> Self {
        encode(&identity.0)
    }
}

impl BrowserIdentity {
    pub(crate) fn parse(text: &str) -> Result<Self, KeyShapeError> {
        decode_point(text).map(Self)
    }

    fn signed(&self, message: &[u8], given: &Signature) -> bool {
        signature::UnparsedPublicKey::new(&signature::ECDSA_P256_SHA256_FIXED, &self.0)
            .verify(message, &given.0)
            .is_ok()
    }

    fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PeerShare(Vec<u8>);

impl PeerShare {
    pub(crate) fn parse(text: &str) -> Result<Self, KeyShapeError> {
        decode_point(text).map(Self)
    }

    fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Signature(Vec<u8>);

impl Signature {
    pub(crate) fn parse(text: &str) -> Result<Self, KeyShapeError> {
        decode_exact(text, SIGNATURE_BYTES).map(Self)
    }

    pub(crate) fn encoded(&self) -> String {
        encode(&self.0)
    }
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum IdentityError {
    #[error("make Forge's browser identity")]
    Generate(#[source] RandomError),
    #[error("Forge's stored browser identity isn't base64url")]
    Encoding(#[source] base64::DecodeError),
    #[error("Forge's stored browser identity isn't a P-256 signing key")]
    Rejected,
}

pub(crate) struct ForgeIdentity {
    pair: signature::EcdsaKeyPair,
    public: String,
}

impl std::fmt::Debug for ForgeIdentity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ForgeIdentity")
            .field("public", &self.public)
            .finish_non_exhaustive()
    }
}

impl ForgeIdentity {
    pub(crate) fn generate() -> Result<String, IdentityError> {
        signature::EcdsaKeyPair::generate_pkcs8(
            &signature::ECDSA_P256_SHA256_FIXED_SIGNING,
            &SystemRandom::new(),
        )
        .map(|document| encode(document.as_ref()))
        .map_err(|_unspecified| IdentityError::Generate(RandomError))
    }

    pub(crate) fn from_stored(text: &str) -> Result<Self, IdentityError> {
        let pkcs8 = URL_SAFE_NO_PAD
            .decode(text)
            .map_err(IdentityError::Encoding)?;
        let pair = signature::EcdsaKeyPair::from_pkcs8(
            &signature::ECDSA_P256_SHA256_FIXED_SIGNING,
            &pkcs8,
            &SystemRandom::new(),
        )
        .map_err(|_rejected| IdentityError::Rejected)?;
        let public = encode(signature::KeyPair::public_key(&pair).as_ref());
        Ok(Self { pair, public })
    }

    pub(crate) fn public(&self) -> &str {
        &self.public
    }

    fn public_bytes(&self) -> &[u8] {
        signature::KeyPair::public_key(&self.pair).as_ref()
    }

    fn sign(&self, message: &[u8]) -> Result<Signature, RandomError> {
        self.pair
            .sign(&SystemRandom::new(), message)
            .map(|signed| Signature(signed.as_ref().to_vec()))
            .map_err(|_unspecified| RandomError)
    }
}

pub(crate) struct Share {
    private: agreement::EphemeralPrivateKey,
    public: Vec<u8>,
}

impl Share {
    pub(crate) fn fresh() -> Result<Self, RandomError> {
        let private =
            agreement::EphemeralPrivateKey::generate(&agreement::ECDH_P256, &SystemRandom::new())
                .map_err(|_unspecified| RandomError)?;
        let public = private
            .compute_public_key()
            .map_err(|_unspecified| RandomError)?
            .as_ref()
            .to_vec();
        Ok(Self { private, public })
    }

    pub(crate) fn encoded(&self) -> String {
        encode(&self.public)
    }

    fn agree(self, peer: &PeerShare, salt: &Transcript) -> Result<Session, SessionError> {
        agreement::agree_ephemeral(
            self.private,
            &agreement::UnparsedPublicKey::new(&agreement::ECDH_P256, &peer.0),
            |secret| Session::derive(secret, salt, Side::Forge),
        )
        .map_err(|_unspecified| SessionError::Share)
    }
}

fn direction(prk: &hkdf::Prk, info: &'static [u8]) -> aead::LessSafeKey {
    let infos = [info];
    let okm = prk
        .expand(&infos, &aead::AES_256_GCM)
        .expect("invariant: AES-256 keys are well within HKDF-SHA256's output limit");
    aead::LessSafeKey::new(okm.into())
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum SessionError {
    #[error("the browser's key share isn't a point on P-256")]
    Share,
}

pub(crate) struct Transcript([u8; 32]);

impl Transcript {
    #[cfg(test)]
    pub(crate) fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    pub(crate) fn of(label: &str, fields: &[&[u8]]) -> Self {
        let mut context = digest::Context::new(&digest::SHA256);
        let mut add = |bytes: &[u8]| {
            let length = u32::try_from(bytes.len())
                .expect("invariant: transcript fields are far below 4 GiB");
            context.update(&length.to_be_bytes());
            context.update(bytes);
        };
        add(label.as_bytes());
        for field in fields {
            add(field);
        }
        let mut out = [0_u8; 32];
        out.copy_from_slice(context.finish().as_ref());
        Self(out)
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub(crate) struct CodeKey([u8; 32]);

impl std::fmt::Debug for CodeKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("CodeKey(..)")
    }
}

impl TryFrom<String> for CodeKey {
    type Error = KeyShapeError;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        let nibble = |digit: u8| char::from(digit).to_digit(16);
        let digits = text.as_bytes();
        if digits.len() != 64 {
            return Err(KeyShapeError::Hex);
        }
        let mut key = [0_u8; 32];
        let (pairs, _) = digits.as_chunks::<2>();
        for (byte, &[high, low]) in key.iter_mut().zip(pairs) {
            let (Some(high), Some(low)) = (nibble(high), nibble(low)) else {
                return Err(KeyShapeError::Hex);
            };
            *byte = u8::try_from(high * 16 + low).expect("invariant: two hex digits fit in a byte");
        }
        Ok(Self(key))
    }
}

impl From<CodeKey> for String {
    fn from(key: CodeKey) -> Self {
        use std::fmt::Write as _;
        key.0
            .iter()
            .fold(Self::with_capacity(64), |mut text, byte| {
                write!(text, "{byte:02x}").expect("invariant: writing to a String never fails");
                text
            })
    }
}

impl CodeKey {
    pub(crate) const fn new(key: [u8; 32]) -> Self {
        Self(key)
    }

    fn mac(&self, transcript: &Transcript) -> String {
        encode(hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, &self.0), &transcript.0).as_ref())
    }
}

fn same(given: &str, expected: &str) -> bool {
    given.len() == expected.len()
        && given
            .bytes()
            .zip(expected.bytes())
            .fold(0_u8, |differs, (a, b)| differs | (a ^ b))
            == 0
}

pub(crate) struct PairOffer<'a> {
    pub(crate) share: &'a PeerShare,
    pub(crate) identity: &'a BrowserIdentity,
}

impl PairOffer<'_> {
    fn transcript(&self) -> Transcript {
        Transcript::of(
            "artisan-browser/2 pair",
            &[self.share.as_bytes(), self.identity.as_bytes()],
        )
    }

    pub(crate) fn proven_by(&self, code: &CodeKey, given: &str) -> bool {
        same(given, &code.mac(&self.transcript()))
    }

    pub(crate) fn accept(
        &self,
        code: &CodeKey,
        browser: &artisan_api::BrowserId,
        forge: &ForgeIdentity,
        share: Share,
    ) -> Result<(String, Session), SessionError> {
        let transcript = Transcript::of(
            "artisan-browser/2 paired",
            &[
                self.share.as_bytes(),
                self.identity.as_bytes(),
                browser.as_str().as_bytes(),
                forge.public_bytes(),
                &share.public,
            ],
        );
        let proof = code.mac(&transcript);
        Ok((proof, share.agree(self.share, &transcript)?))
    }
}

pub(crate) struct Greeting {
    transcript: Transcript,
}

impl Greeting {
    pub(crate) fn new(
        browser: &artisan_api::BrowserId,
        identity: &BrowserIdentity,
        theirs: &PeerShare,
        forge: &ForgeIdentity,
        ours: &Share,
    ) -> Self {
        Self {
            transcript: Transcript::of(
                "artisan-browser/2 hello",
                &[
                    browser.as_str().as_bytes(),
                    identity.as_bytes(),
                    theirs.as_bytes(),
                    forge.public_bytes(),
                    &ours.public,
                ],
            ),
        }
    }

    pub(crate) fn forge_signature(&self, forge: &ForgeIdentity) -> Result<Signature, RandomError> {
        forge.sign(&[FORGE_SIGNS, &self.transcript.0].concat())
    }

    pub(crate) fn browser_signed(&self, identity: &BrowserIdentity, given: &Signature) -> bool {
        identity.signed(&[BROWSER_SIGNS, &self.transcript.0].concat(), given)
    }

    pub(crate) fn agree(self, ours: Share, theirs: &PeerShare) -> Result<Session, SessionError> {
        ours.agree(theirs, &self.transcript)
    }
}

pub(crate) struct Session {
    seal: aead::LessSafeKey,
    sealed: u64,
    open: aead::LessSafeKey,
    opened: u64,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum OpenError {
    #[error("frame {frame} from the browser was forged, replayed or reordered")]
    Forged { frame: u64 },
    #[error("frame {frame} from the browser isn't UTF-8 text")]
    NotText {
        frame: u64,
        #[source]
        source: std::string::FromUtf8Error,
    },
}

fn frame_nonce(counter: u64) -> aead::Nonce {
    let mut bytes = [0_u8; aead::NONCE_LEN];
    bytes[aead::NONCE_LEN - 8..].copy_from_slice(&counter.to_be_bytes());
    aead::Nonce::assume_unique_for_key(bytes)
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Side {
    Forge,
    #[cfg(test)]
    Browser,
}

impl Session {
    pub(crate) fn derive(secret: &[u8], transcript: &Transcript, side: Side) -> Self {
        let prk = hkdf::Salt::new(hkdf::HKDF_SHA256, &transcript.0).extract(secret);
        let (seal, open) = match side {
            Side::Forge => (FORGE_TO_BROWSER, BROWSER_TO_FORGE),
            #[cfg(test)]
            Side::Browser => (BROWSER_TO_FORGE, FORGE_TO_BROWSER),
        };
        Self {
            seal: direction(&prk, seal),
            sealed: 0,
            open: direction(&prk, open),
            opened: 0,
        }
    }

    pub(crate) fn seal(&mut self, text: &str) -> Vec<u8> {
        let mut sealed = text.as_bytes().to_vec();
        self.seal
            .seal_in_place_append_tag(frame_nonce(self.sealed), aead::Aad::empty(), &mut sealed)
            .expect("invariant: AES-GCM seals any frame below its 64 GiB limit");
        self.sealed = self
            .sealed
            .checked_add(1)
            .expect("invariant: a session never sends 2^64 frames");
        sealed
    }

    pub(crate) fn open(&mut self, mut sealed: Vec<u8>) -> Result<String, OpenError> {
        let frame = self.opened;
        let length = self
            .open
            .open_in_place(frame_nonce(frame), aead::Aad::empty(), &mut sealed)
            .map_err(|_unspecified| OpenError::Forged { frame })?
            .len();
        sealed.truncate(length);
        self.opened = frame
            .checked_add(1)
            .expect("invariant: a session never receives 2^64 frames");
        String::from_utf8(sealed).map_err(|source| OpenError::NotText { frame, source })
    }
}
