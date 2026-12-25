use ring::hmac;
use serde::{Deserialize, Serialize};

#[derive(Debug, thiserror::Error)]
#[error("create a desktop connection ticket")]
pub struct TicketError(#[source] getrandom::Error);

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Ticket([u8; 32]);

impl std::fmt::Debug for Ticket {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Ticket(redacted)")
    }
}

#[derive(Clone, Copy)]
pub(super) enum Prover {
    Forge,
    Helper,
}

impl Prover {
    const fn label(self) -> &'static [u8] {
        match self {
            Self::Forge => b"artisan desktop forge",
            Self::Helper => b"artisan desktop helper",
        }
    }
}

pub(super) fn random() -> Result<[u8; 32], getrandom::Error> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes)?;
    Ok(bytes)
}

fn context(prover: Prover, forge: &[u8; 32], helper: &[u8; 32]) -> Vec<u8> {
    [prover.label(), forge.as_slice(), helper.as_slice()].concat()
}

impl Ticket {
    pub fn issue() -> Result<Self, TicketError> {
        random().map(Self).map_err(TicketError)
    }

    fn key(&self) -> hmac::Key {
        hmac::Key::new(hmac::HMAC_SHA256, &self.0)
    }

    pub(super) fn prove(&self, prover: Prover, forge: &[u8; 32], helper: &[u8; 32]) -> Vec<u8> {
        hmac::sign(&self.key(), &context(prover, forge, helper))
            .as_ref()
            .to_vec()
    }

    pub(super) fn proves(
        &self,
        prover: Prover,
        forge: &[u8; 32],
        helper: &[u8; 32],
        proof: &[u8],
    ) -> bool {
        hmac::verify(&self.key(), &context(prover, forge, helper), proof).is_ok()
    }
}
