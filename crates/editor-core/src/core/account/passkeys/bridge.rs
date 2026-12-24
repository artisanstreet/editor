#[cfg(not(target_arch = "wasm32"))]
use super::desktop::Desktop as Provider;
#[cfg(target_arch = "wasm32")]
use super::preview::Preview as Provider;
use super::{
    Assertion, BoxFuture, CreationChallenge, PromptError, PromptPasskeys, Registration,
    SignInChallenge,
};
use artisan_account::network::passkeys::{Bytes, PasskeyUser};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use std::time::Duration;

pub(super) const LIMIT: Duration = Duration::from_secs(180);
pub(super) const MAX_REPLY: usize = 128 * 1024;

#[derive(Debug, thiserror::Error)]
pub(super) enum BuildError {
    #[error("could not generate the passkey request state")]
    Random(#[source] getrandom::Error),
    #[error("could not encode the passkey challenge on port {port}")]
    Encode {
        port: u16,
        #[source]
        source: serde_json::Error,
    },
}

#[derive(Debug, thiserror::Error)]
pub(super) enum DecodeError {
    #[error("the passkey reply is longer than {MAX_REPLY} bytes")]
    TooLong,
    #[error("invalid passkey reply encoding")]
    Encoding(#[source] base64::DecodeError),
    #[error("invalid passkey reply structure")]
    Json(#[source] serde_json::Error),
    #[error("the reply belongs to a different passkey request")]
    Mismatched,
}

#[derive(Serialize)]
#[serde(tag = "_tag")]
pub(super) enum Request<'a> {
    Sign {
        challenge: &'a Bytes,
        rp_id: &'a str,
    },
    Create {
        challenge: &'a Bytes,
        rp_id: &'a str,
        user: &'a PasskeyUser,
        exclude: &'a [Bytes],
    },
}

#[derive(Serialize)]
struct Offer<'a> {
    state: &'a str,
    port: u16,
    #[serde(flatten)]
    request: Request<'a>,
}

#[derive(Deserialize)]
#[serde(tag = "_tag", deny_unknown_fields)]
pub(super) enum Reply {
    Signed {
        state: String,
        credential: Assertion,
    },
    Created {
        state: String,
        credential: Registration,
    },
    Dismissed {
        state: String,
    },
}

#[derive(Clone, Copy)]
enum Ceremony {
    Sign,
    Create,
}

pub(super) struct Bridge {
    token: String,
    ceremony: Ceremony,
    destination: String,
}

impl Bridge {
    pub(super) fn new(port: u16, request: Request<'_>) -> Result<Self, BuildError> {
        let mut random = [0u8; 32];
        getrandom::fill(&mut random).map_err(BuildError::Random)?;
        let token = URL_SAFE_NO_PAD.encode(random);
        let ceremony = match request {
            Request::Sign { .. } => Ceremony::Sign,
            Request::Create { .. } => Ceremony::Create,
        };
        let offer = Offer {
            state: &token,
            port,
            request,
        };
        let encoded = URL_SAFE_NO_PAD.encode(
            serde_json::to_vec(&offer).map_err(|source| BuildError::Encode { port, source })?,
        );
        let destination = format!("{}/desktop/passkey#{encoded}", crate::core::AUTH_ORIGIN);
        Ok(Self {
            token,
            ceremony,
            destination,
        })
    }

    pub(super) fn token(&self) -> &str {
        &self.token
    }

    pub(super) fn destination(&self) -> &str {
        &self.destination
    }

    pub(super) fn decode(&self, body: &[u8]) -> Result<Reply, DecodeError> {
        if body.len() > MAX_REPLY {
            return Err(DecodeError::TooLong);
        }
        let bytes = URL_SAFE_NO_PAD
            .decode(body)
            .map_err(DecodeError::Encoding)?;
        let reply = serde_json::from_slice(&bytes).map_err(DecodeError::Json)?;
        if self.accepts(&reply) {
            Ok(reply)
        } else {
            Err(DecodeError::Mismatched)
        }
    }

    fn accepts(&self, answer: &Reply) -> bool {
        match (self.ceremony, answer) {
            (_, Reply::Dismissed { state })
            | (Ceremony::Sign, Reply::Signed { state, .. })
            | (Ceremony::Create, Reply::Created { state, .. }) => *state == self.token,
            (Ceremony::Create, Reply::Signed { .. }) | (Ceremony::Sign, Reply::Created { .. }) => {
                false
            }
        }
    }
}

impl PromptPasskeys for Provider {
    fn create(
        &self,
        challenge: &CreationChallenge,
    ) -> BoxFuture<'static, Result<Registration, PromptError>> {
        let this = self.clone();
        let challenge = challenge.clone();
        Box::pin(async move {
            let request = Request::Create {
                challenge: &challenge.challenge,
                rp_id: &challenge.rp_id,
                user: &challenge.user,
                exclude: &challenge.exclude,
            };
            match this.prompt(request).await? {
                Reply::Created { credential, .. } => Ok(credential),
                Reply::Dismissed { .. } => Err(PromptError::Dismissed),
                Reply::Signed { .. } => {
                    unreachable!("invariant: enrollment only accepts a registration")
                }
            }
        })
    }

    fn sign(
        &self,
        challenge: &SignInChallenge,
    ) -> BoxFuture<'static, Result<Assertion, PromptError>> {
        let this = self.clone();
        let challenge = challenge.clone();
        Box::pin(async move {
            let request = Request::Sign {
                challenge: &challenge.challenge,
                rp_id: &challenge.rp_id,
            };
            match this.prompt(request).await? {
                Reply::Signed { credential, .. } => Ok(credential),
                Reply::Dismissed { .. } => Err(PromptError::Dismissed),
                Reply::Created { .. } => {
                    unreachable!("invariant: sign-in only accepts an assertion")
                }
            }
        })
    }
}
