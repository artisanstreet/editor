use aws_lc_rs::signature::{
    KeyPair as _, ML_DSA_65, ML_DSA_65_SIGNING, PqdsaKeyPair, UnparsedPublicKey,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use zeroize::Zeroizing;

const COMPILED_KEY: &str = include_str!("../release.ml-dsa-65.pub");
const DOMAIN: &[u8] = b"artisan-release-ml-dsa-65-v1\0";
const FIELD: &[u8] = b",\n\"ml_dsa_65\":\"";
const END: &[u8] = b"\"}\n";
const KEY_BYTES: usize = 1952;
const SIGNATURE_BYTES: usize = 3309;
const ENCODED_SIGNATURE_BYTES: usize = SIGNATURE_BYTES / 3 * 4;
pub const KEY_OVERRIDE: &str = "ARTISAN_RELEASE_ML_DSA_KEY";

#[derive(Debug, thiserror::Error)]
pub enum ReleaseKeyError {
    #[error("the ML-DSA-65 release key isn't base64")]
    Encoding(#[source] base64::DecodeError),
    #[error("the ML-DSA-65 release key has {bytes} bytes, not {KEY_BYTES}")]
    Length { bytes: usize },
}

#[derive(Debug, thiserror::Error)]
pub enum SealError {
    #[error("release.json carries no ML-DSA-65 signature")]
    Missing,
    #[error("the ML-DSA-65 signature in release.json isn't base64")]
    Encoding(#[source] base64::DecodeError),
    #[error("release.json is not signed by Artisan's ML-DSA-65 release key")]
    Forged,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseKey(Vec<u8>);

impl ReleaseKey {
    #[must_use]
    pub fn compiled() -> Self {
        Self::parse(COMPILED_KEY).expect("invariant: the compiled release key is ML-DSA-65")
    }

    pub fn trusted() -> Result<Self, ReleaseKeyError> {
        match std::env::var(KEY_OVERRIDE) {
            Ok(key) if cfg!(debug_assertions) => Self::parse(&key),
            Ok(_) | Err(_) => Ok(Self::compiled()),
        }
    }

    pub fn parse(text: &str) -> Result<Self, ReleaseKeyError> {
        let key = STANDARD
            .decode(text.trim())
            .map_err(ReleaseKeyError::Encoding)?;
        if key.len() == KEY_BYTES {
            Ok(Self(key))
        } else {
            Err(ReleaseKeyError::Length { bytes: key.len() })
        }
    }

    #[must_use]
    pub fn encoded(&self) -> String {
        STANDARD.encode(&self.0)
    }

    pub fn verify(&self, manifest: &[u8]) -> Result<(), SealError> {
        let (signed, signature) = split(manifest).ok_or(SealError::Missing)?;
        let signature = STANDARD.decode(signature).map_err(SealError::Encoding)?;
        UnparsedPublicKey::new(&ML_DSA_65, &self.0)
            .verify(&message(signed), &signature)
            .map_err(|_unspecified| SealError::Forged)
    }
}

fn split(manifest: &[u8]) -> Option<(&[u8], &[u8])> {
    let sealed = manifest.strip_suffix(END)?;
    let (rest, signature) =
        sealed.split_at_checked(sealed.len().checked_sub(ENCODED_SIGNATURE_BYTES)?)?;
    Some((rest.strip_suffix(FIELD)?, signature))
}

fn message(signed: &[u8]) -> Vec<u8> {
    [DOMAIN, signed].concat()
}

#[derive(Debug, thiserror::Error)]
pub enum SignerError {
    #[error("draw a release seed")]
    Random(#[source] getrandom::Error),
    #[error("the release seed isn't 32 bytes of hex")]
    Seed(#[source] hex::FromHexError),
    #[error("make the release key from its seed")]
    Key(#[source] aws_lc_rs::error::KeyRejected),
}

#[derive(Debug, thiserror::Error)]
pub enum SignError {
    #[error("the manifest is already sealed")]
    AlreadySealed,
    #[error("the manifest is not a JSON object with fields")]
    NotAManifest,
    #[error("sign the manifest")]
    Sign(#[source] aws_lc_rs::error::Unspecified),
}

#[derive(Debug)]
pub struct Signer(PqdsaKeyPair);

impl Signer {
    pub fn draw_seed() -> Result<Zeroizing<String>, SignerError> {
        let mut seed = Zeroizing::new([0_u8; 32]);
        getrandom::fill(seed.as_mut_slice()).map_err(SignerError::Random)?;
        Ok(Zeroizing::new(hex::encode(seed.as_slice())))
    }

    pub fn from_hex_seed(text: &str) -> Result<Self, SignerError> {
        let mut seed = Zeroizing::new([0_u8; 32]);
        hex::decode_to_slice(text.trim(), seed.as_mut_slice()).map_err(SignerError::Seed)?;
        Self::from_seed(&seed)
    }

    pub fn from_seed(seed: &[u8; 32]) -> Result<Self, SignerError> {
        PqdsaKeyPair::from_seed(&ML_DSA_65_SIGNING, seed)
            .map(Self)
            .map_err(SignerError::Key)
    }

    #[must_use]
    pub fn key(&self) -> ReleaseKey {
        ReleaseKey(self.0.public_key().as_ref().to_vec())
    }

    pub fn seal(&self, manifest: &[u8]) -> Result<Vec<u8>, SignError> {
        if split(manifest).is_some() {
            return Err(SignError::AlreadySealed);
        }
        let signed = manifest
            .trim_ascii_end()
            .strip_suffix(b"}")
            .map(<[u8]>::trim_ascii_end)
            .filter(|fields| fields.len() > 1 && fields.starts_with(b"{"))
            .ok_or(SignError::NotAManifest)?;
        let mut signature = vec![0; SIGNATURE_BYTES];
        self.0
            .sign(&message(signed), &mut signature)
            .map_err(SignError::Sign)?;
        Ok([signed, FIELD, STANDARD.encode(signature).as_bytes(), END].concat())
    }
}
