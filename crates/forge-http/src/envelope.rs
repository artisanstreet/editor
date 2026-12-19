use artisan_api::Secret;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as BASE64};
use ring::aead::{self, Aad, LessSafeKey, Nonce, UnboundKey};
use zeroize::Zeroizing;

#[derive(Debug, thiserror::Error)]
pub enum EnvelopeError {
    #[error("decode the protected value")]
    Decode(#[from] base64::DecodeError),
    #[error("generate a nonce")]
    Nonce(#[source] getrandom::Error),
    #[error("authenticate the protected value")]
    Cipher,
}

pub(crate) struct Envelope(LessSafeKey);

impl Envelope {
    pub(crate) fn new(key: &[u8]) -> Result<Self, EnvelopeError> {
        UnboundKey::new(&aead::AES_256_GCM, key)
            .map(|key| Self(LessSafeKey::new(key)))
            .map_err(|_invalid| EnvelopeError::Cipher)
    }

    pub(crate) fn seal(&self, context: &[u8], contents: &[u8]) -> Result<Secret, EnvelopeError> {
        let mut nonce = [0_u8; aead::NONCE_LEN];
        getrandom::fill(&mut nonce).map_err(EnvelopeError::Nonce)?;
        let mut bytes = Zeroizing::new(contents.to_vec());
        self.0
            .seal_in_place_append_tag(
                Nonce::assume_unique_for_key(nonce),
                Aad::from(context),
                &mut *bytes,
            )
            .map_err(|_failed| EnvelopeError::Cipher)?;
        let mut envelope = nonce.to_vec();
        envelope.extend_from_slice(&bytes);
        Ok(Secret::new(BASE64.encode(envelope)))
    }

    pub(crate) fn open(
        &self,
        context: &[u8],
        envelope: &Secret,
    ) -> Result<Zeroizing<Vec<u8>>, EnvelopeError> {
        let mut bytes = Zeroizing::new(BASE64.decode(envelope.expose())?);
        let (nonce, ciphertext) = bytes
            .split_at_mut_checked(aead::NONCE_LEN)
            .ok_or(EnvelopeError::Cipher)?;
        let nonce =
            Nonce::try_assume_unique_for_key(nonce).map_err(|_invalid| EnvelopeError::Cipher)?;
        self.0
            .open_in_place(nonce, Aad::from(context), ciphertext)
            .map(|opened| Zeroizing::new(opened.to_vec()))
            .map_err(|_invalid| EnvelopeError::Cipher)
    }
}
