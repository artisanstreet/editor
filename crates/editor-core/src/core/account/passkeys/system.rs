use super::{PromptError, PromptPasskeys};
use crate::core::runtime::BoxFuture;
use aqua::platform::passkeys::{self, NewPasskey, PasskeyChallenge, PasskeyError};
use artisan_account::network::passkeys::{
    Assertion, Bytes, CreationChallenge, Registration, SignInChallenge,
};
use tokio::sync::oneshot;

pub(super) struct SystemPrompt;

struct Prompt {
    answered: bool,
}

impl Drop for Prompt {
    fn drop(&mut self) {
        if !self.answered {
            passkeys::cancel();
        }
    }
}

impl From<PasskeyError> for PromptError {
    fn from(error: PasskeyError) -> Self {
        match error {
            PasskeyError::Cancelled => Self::Dismissed,
            PasskeyError::AlreadyRegistered => Self::AlreadyRegistered,
            error @ (PasskeyError::Busy
            | PasskeyError::UnexpectedCredential
            | PasskeyError::Failed { .. }) => Self::System(Box::new(error)),
        }
    }
}

async fn answered<T>(answer: oneshot::Receiver<Result<T, PasskeyError>>) -> Result<T, PromptError> {
    let mut prompt = Prompt { answered: false };
    let answer = answer.await;
    prompt.answered = true;
    answer
        .map_err(PromptError::Interrupted)?
        .map_err(PromptError::from)
}

fn deliver<T>(
    answer: oneshot::Sender<Result<T, PasskeyError>>,
) -> impl FnOnce(Result<T, PasskeyError>) {
    move |result| {
        if answer.send(result).is_err() {
            tracing::debug!("the passkey prompt answered after its request was cancelled");
        }
    }
}

impl PromptPasskeys for SystemPrompt {
    fn create(
        &self,
        challenge: &CreationChallenge,
    ) -> BoxFuture<'static, Result<Registration, PromptError>> {
        let (answer, waiting) = oneshot::channel();
        passkeys::create(
            NewPasskey {
                relying_party: challenge.rp_id.clone(),
                challenge: challenge.challenge.0.clone(),
                user_handle: challenge.user.id.0.clone(),
                user_name: challenge.user.name.clone(),
                display_name: challenge.user.display_name.clone(),
                existing: challenge.exclude.iter().map(|id| id.0.clone()).collect(),
            },
            deliver(answer),
        );
        Box::pin(async move {
            let created = answered(waiting).await?;
            Ok(Registration {
                id: Bytes(created.credential_id),
                client_data_json: Bytes(created.client_data),
                attestation_object: Bytes(created.attestation),
            })
        })
    }

    fn sign(
        &self,
        challenge: &SignInChallenge,
    ) -> BoxFuture<'static, Result<Assertion, PromptError>> {
        let (answer, waiting) = oneshot::channel();
        passkeys::sign(
            PasskeyChallenge {
                relying_party: challenge.rp_id.clone(),
                challenge: challenge.challenge.0.clone(),
            },
            deliver(answer),
        );
        Box::pin(async move {
            let signed = answered(waiting).await?;
            Ok(Assertion {
                id: Bytes(signed.credential_id),
                client_data_json: Bytes(signed.client_data),
                authenticator_data: Bytes(signed.authenticator_data),
                signature: Bytes(signed.signature),
                user_handle: Bytes(signed.user_handle),
            })
        })
    }
}
