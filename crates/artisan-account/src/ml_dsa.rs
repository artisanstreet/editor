use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ml_dsa::{EncodedVerifyingKey, KeyExport as _, MlDsa65, Signature, SigningKey, VerifyingKey};
use sha2::Digest as _;

const SEED_DOMAIN: &[u8] = b"artisan-ml-dsa-65-from-ed25519-seed-v1\0";
pub(crate) const KEY_BYTES: usize = 1952;

#[derive(Debug, thiserror::Error)]
pub enum MlDsaKeyError {
    #[error("the ML-DSA-65 key is not base64url")]
    Encoding(#[source] base64::DecodeError),
    #[error("the ML-DSA-65 key has {bytes} bytes, not {KEY_BYTES}")]
    Length { bytes: usize },
}

#[derive(Clone, PartialEq, Eq)]
pub struct MlDsaKey(std::sync::Arc<[u8]>);

impl std::fmt::Debug for MlDsaKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "MlDsaKey({})", self.hash())
    }
}

impl MlDsaKey {
    pub fn parse(text: &str) -> Result<Self, MlDsaKeyError> {
        let bytes = URL_SAFE_NO_PAD
            .decode(text)
            .map_err(MlDsaKeyError::Encoding)?;
        Self::from_bytes(&bytes)
    }

    pub(crate) fn from_bytes(bytes: &[u8]) -> Result<Self, MlDsaKeyError> {
        if bytes.len() == KEY_BYTES {
            Ok(Self(bytes.into()))
        } else {
            Err(MlDsaKeyError::Length { bytes: bytes.len() })
        }
    }

    #[must_use]
    pub fn encoded(&self) -> String {
        URL_SAFE_NO_PAD.encode(&self.0)
    }

    #[must_use]
    pub fn hash(&self) -> String {
        hex::encode(sha2::Sha256::digest(&self.0))
    }

    pub(crate) fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    #[must_use]
    pub fn verify(&self, message: &[u8], signature: &[u8]) -> bool {
        let Ok(signature) = Signature::<MlDsa65>::try_from(signature) else {
            return false;
        };
        let key = EncodedVerifyingKey::<MlDsa65>::try_from(&*self.0)
            .expect("invariant: an ML-DSA-65 key holds exactly its encoded length");
        VerifyingKey::<MlDsa65>::decode(&key).verify_with_context(message, b"", &signature)
    }
}

#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MlDsaRegistration {
    pub ml_dsa_key: String,
    pub proof: String,
}

impl MlDsaRegistration {
    #[must_use]
    pub fn new(machine_id: &str, ed25519_seed: &[u8; 32]) -> Self {
        let pair = MlDsaPair::beside_ed25519(ed25519_seed);
        let ml_dsa_key = pair.key().encoded();
        let ed25519 = URL_SAFE_NO_PAD.encode(
            ed25519_dalek::SigningKey::from_bytes(ed25519_seed)
                .verifying_key()
                .as_bytes(),
        );
        let possession = format!("machine-ml-dsa-key\n{machine_id}\n{ed25519}\n{ml_dsa_key}");
        let proof = URL_SAFE_NO_PAD.encode(pair.sign(possession.as_bytes()));
        Self { ml_dsa_key, proof }
    }
}

pub struct MlDsaPair(SigningKey<MlDsa65>);

impl std::fmt::Debug for MlDsaPair {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("MlDsaPair").field(&self.key()).finish()
    }
}

impl MlDsaPair {
    #[must_use]
    pub fn beside_ed25519(seed: &[u8; 32]) -> Self {
        let mut derived = sha2::Sha256::new();
        derived.update(SEED_DOMAIN);
        derived.update(seed);
        let derived = zeroize::Zeroizing::new(<[u8; 32]>::from(derived.finalize()));
        Self(SigningKey::from_seed(&(*derived).into()))
    }

    #[must_use]
    pub fn key(&self) -> MlDsaKey {
        MlDsaKey(self.0.as_ref().to_bytes().as_slice().into())
    }

    #[must_use]
    pub fn sign(&self, message: &[u8]) -> Vec<u8> {
        self.0
            .expanded_key()
            .sign_deterministic(message, b"")
            .expect("invariant: signing without a context never fails")
            .encode()
            .to_vec()
    }
}

#[cfg(test)]
#[path = "../tests/account/ml_dsa.rs"]
mod tests;
