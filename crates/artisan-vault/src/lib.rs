use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as BASE64};
use ml_dsa::{Keypair, MlDsa87, Signature, SigningKey, VerifyingKey};
use ml_kem::{Decapsulate, DecapsulationKey1024, Encapsulate, EncapsulationKey1024, KeyExport};
use ring::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256, Sha512};
use zeroize::{Zeroize, Zeroizing};

const SUITE: &str = "artisan-passwords-v1";

#[derive(Debug, thiserror::Error)]
pub enum CryptoError {
    #[error("derive an Editor vault key")]
    Derive(#[from] hkdf::InvalidLength),
    #[error("generate fresh Editor vault randomness")]
    Random(#[from] getrandom::Error),
    #[error("encode an Editor vault message")]
    Encode(#[from] serde_json::Error),
    #[error("invalid Editor vault encoding")]
    Encoding(#[from] base64::DecodeError),
    #[error("invalid Editor vault field length")]
    Length(#[from] std::array::TryFromSliceError),
    #[error("invalid Editor vault recipient")]
    Recipient(#[from] ml_kem::InvalidKey),
    #[error("invalid Editor vault identity")]
    Identity,
    #[error("invalid Editor vault signature")]
    Signature(#[from] ml_dsa::Error),
    #[error("Editor vault signature does not match")]
    Mismatch,
    #[error("Editor vault encryption or authentication failed")]
    Cipher(#[from] ring::error::Unspecified),
    #[error("truncated Editor vault ciphertext")]
    Truncated,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub id: String,
    kem: String,
    signer: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Envelope {
    pub encapsulation: String,
    pub body: String,
}

pub struct Identity {
    pub profile: Profile,
    signing: SigningKey<MlDsa87>,
    decryption: DecapsulationKey1024,
}

impl std::fmt::Debug for Identity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Identity")
            .field("id", &self.profile.id)
            .finish_non_exhaustive()
    }
}

#[must_use]
pub fn digest(value: &str) -> String {
    BASE64.encode(Sha256::digest(value.as_bytes()))
}

fn context(purpose: &str) -> String {
    format!("{SUITE}/{purpose}")
}

fn derive<const N: usize>(input: &[u8], purpose: &str) -> Result<Zeroizing<[u8; N]>, CryptoError> {
    let mut bytes = Zeroizing::new([0; N]);
    hkdf::Hkdf::<Sha512>::new(Some(SUITE.as_bytes()), input)
        .expand(purpose.as_bytes(), bytes.as_mut())?;
    Ok(bytes)
}

fn wrapping_key(
    shared: &[u8],
    purpose: &str,
    recipient: &str,
    encapsulation: &str,
) -> Result<Zeroizing<[u8; 32]>, CryptoError> {
    let info = serde_json::to_vec(&("wrap", purpose, recipient, encapsulation))?;
    let binding = BASE64.encode(Sha512::digest(info));
    derive(shared, &format!("wrap/{binding}"))
}

pub fn random_key() -> Result<Zeroizing<[u8; 32]>, CryptoError> {
    let mut key = Zeroizing::new([0; 32]);
    getrandom::fill(key.as_mut())?;
    Ok(key)
}

pub fn encrypt(secret: &[u8; 32], purpose: &str, plaintext: &[u8]) -> Result<String, CryptoError> {
    let mut nonce = [0u8; 12];
    getrandom::fill(&mut nonce)?;
    let cipher = LessSafeKey::new(UnboundKey::new(&AES_256_GCM, secret)?);
    let mut ciphertext = Zeroizing::new(plaintext.to_vec());
    cipher.seal_in_place_append_tag(
        Nonce::assume_unique_for_key(nonce),
        Aad::from(context(purpose).as_bytes()),
        &mut *ciphertext,
    )?;
    Ok(BASE64.encode([nonce.as_slice(), ciphertext.as_slice()].concat()))
}

pub fn decrypt(
    secret: &[u8; 32],
    purpose: &str,
    packet: &str,
) -> Result<Zeroizing<Vec<u8>>, CryptoError> {
    let encoded = BASE64.decode(packet)?;
    let (nonce, msg) = encoded
        .split_first_chunk::<12>()
        .ok_or(CryptoError::Truncated)?;
    let cipher = LessSafeKey::new(UnboundKey::new(&AES_256_GCM, secret)?);
    let mut plaintext = Zeroizing::new(msg.to_vec());
    let length = cipher
        .open_in_place(
            Nonce::assume_unique_for_key(*nonce),
            Aad::from(context(purpose).as_bytes()),
            &mut plaintext,
        )?
        .len();
    plaintext.truncate(length);
    Ok(plaintext)
}

impl Profile {
    pub fn validate(&self) -> Result<(), CryptoError> {
        if self.id != digest(&format!("{SUITE}:{}:{}", self.kem, self.signer)) {
            return Err(CryptoError::Identity);
        }
        Ok(())
    }

    pub fn verify(&self, purpose: &str, body: &[u8], signature: &str) -> Result<(), CryptoError> {
        self.validate()?;
        let bytes = BASE64.decode(&self.signer)?;
        let verifier = VerifyingKey::<MlDsa87>::decode(bytes.as_slice().try_into()?);
        let signature = Signature::try_from(BASE64.decode(signature)?.as_slice())?;
        if !verifier.verify_with_context(body, context(purpose).as_bytes(), &signature) {
            return Err(CryptoError::Mismatch);
        }
        Ok(())
    }

    pub fn wrap(&self, purpose: &str, key: &[u8; 32]) -> Result<Envelope, CryptoError> {
        self.validate()?;
        let bytes = BASE64.decode(&self.kem)?;
        let recipient = EncapsulationKey1024::new(bytes.as_slice().try_into()?)?;
        let (ciphertext, mut shared) = recipient.encapsulate();
        let encapsulation = BASE64.encode(ciphertext);
        let wrapping = wrapping_key(&shared, purpose, &self.kem, &encapsulation);
        shared.zeroize();
        let body = encrypt(&*wrapping?, purpose, key)?;
        Ok(Envelope {
            encapsulation,
            body,
        })
    }
}

impl Identity {
    pub fn machine(
        account_id: &str,
        machine_id: &str,
        secret: &[u8; 32],
    ) -> Result<Self, CryptoError> {
        let binding = serde_json::to_string(&("editor-device", account_id, machine_id))?;
        Self::from_seed(&*derive::<32>(secret, &binding)?)
    }

    pub fn from_seed(seed: &[u8; 32]) -> Result<Self, CryptoError> {
        let decryption =
            DecapsulationKey1024::from_seed((*derive::<64>(seed, "identity/kem")?).into());
        let signing =
            SigningKey::<MlDsa87>::from_seed(&(*derive::<32>(seed, "identity/signature")?).into());
        let kem = BASE64.encode(decryption.encapsulation_key().to_bytes());
        let signer = BASE64.encode(signing.verifying_key().encode());
        let id = digest(&format!("{SUITE}:{kem}:{signer}"));
        Ok(Self {
            profile: Profile { id, kem, signer },
            signing,
            decryption,
        })
    }

    pub fn sign(&self, purpose: &str, body: &[u8]) -> Result<String, CryptoError> {
        let signature = self
            .signing
            .expanded_key()
            .sign_deterministic(body, context(purpose).as_bytes())?;
        Ok(BASE64.encode(signature.encode()))
    }

    pub fn unwrap_key(
        &self,
        purpose: &str,
        envelope: &Envelope,
    ) -> Result<Zeroizing<[u8; 32]>, CryptoError> {
        let encapsulation = BASE64.decode(&envelope.encapsulation)?;
        let mut shared = self
            .decryption
            .decapsulate(encapsulation.as_slice().try_into()?);
        let wrapping = wrapping_key(&shared, purpose, &self.profile.kem, &envelope.encapsulation);
        shared.zeroize();
        let key = decrypt(&*wrapping?, purpose, &envelope.body)?;
        Ok(Zeroizing::new(key.as_slice().try_into()?))
    }
}
