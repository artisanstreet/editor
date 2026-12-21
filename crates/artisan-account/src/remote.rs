#[cfg(not(target_arch = "wasm32"))]
mod approval;
#[cfg(not(target_arch = "wasm32"))]
pub use approval::ApprovalError;

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use sha2::{Digest as _, Sha256};

pub const AUTH_ORIGIN: &str = "https://artisan.st/auth";

#[derive(Debug, thiserror::Error)]
#[error("gather randomness for the sign-in link")]
pub struct LinkSecretError(#[source] getrandom::Error);

#[derive(Clone, Eq, PartialEq)]
pub struct RemoteSignIn {
    verifier: String,
    challenge: String,
}

impl std::fmt::Debug for RemoteSignIn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RemoteSignIn")
            .field("verifier", &"redacted")
            .field("challenge", &self.challenge)
            .finish()
    }
}

impl RemoteSignIn {
    pub fn generate() -> Result<Self, LinkSecretError> {
        let mut secret = [0_u8; 32];
        getrandom::fill(&mut secret).map_err(LinkSecretError)?;
        Ok(Self::from_secret(secret))
    }

    #[must_use]
    pub fn from_secret(secret: [u8; 32]) -> Self {
        let verifier = URL_SAFE_NO_PAD.encode(secret);
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        Self {
            verifier,
            challenge,
        }
    }

    #[must_use]
    pub fn verifier(&self) -> &str {
        &self.verifier
    }

    #[must_use]
    pub fn link(&self, auth_origin: &str, device: &str) -> String {
        format!(
            "{}/device?challenge={}&name={}",
            auth_origin.trim_end_matches('/'),
            self.challenge,
            utf8_percent_encode(device, NON_ALPHANUMERIC)
        )
    }

    #[must_use]
    pub fn code(&self) -> String {
        confirmation_code(&self.challenge)
    }
}

#[must_use]
pub fn confirmation_code(challenge: &str) -> String {
    let digest = Sha256::digest(challenge.as_bytes());
    let number = u32::from_be_bytes([digest[0], digest[1], digest[2], digest[3]]) % 1_000_000;
    format!("{:03} {:03}", number / 1000, number % 1000)
}
