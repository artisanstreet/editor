use super::{AbortOnDropHandle, Account, AccountPhase, Message, plain_failure, runtime};
use crate::core::runtime::BoxFuture;
use artisan_account::network::{
    CoreSessionClient, NetworkError, SessionToken,
    passkeys::{Assertion, CreationChallenge, Registration, SignInChallenge},
};
use std::{error::Error, sync::Arc};

#[cfg(any(
    target_os = "linux",
    target_os = "macos",
    windows,
    target_arch = "wasm32"
))]
mod bridge;
#[cfg(target_arch = "wasm32")]
mod browser;
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
pub mod desktop;
#[cfg(target_arch = "wasm32")]
mod preview;
#[cfg(target_os = "ios")]
mod system;

#[derive(Debug, thiserror::Error)]
pub enum PromptError {
    #[error("the passkey prompt was dismissed")]
    Dismissed,
    #[error("this device already holds a passkey for the account")]
    AlreadyRegistered,
    #[error("the passkey prompt closed without an answer")]
    Interrupted(#[source] tokio::sync::oneshot::error::RecvError),
    #[error("the system passkey prompt failed")]
    System(#[source] Box<dyn Error + Send + Sync>),
}

pub trait PromptPasskeys: Send + Sync {
    fn create(
        &self,
        challenge: &CreationChallenge,
    ) -> BoxFuture<'static, Result<Registration, PromptError>>;

    fn sign(
        &self,
        challenge: &SignInChallenge,
    ) -> BoxFuture<'static, Result<Assertion, PromptError>>;
}

#[derive(Clone)]
pub enum PasskeyPrompt {
    Available(Arc<dyn PromptPasskeys>),
    Unsupported,
}

impl PasskeyPrompt {
    pub fn available(prompt: impl PromptPasskeys + 'static) -> Self {
        Self::Available(Arc::new(prompt))
    }

    #[cfg(target_os = "ios")]
    pub(crate) fn installed() -> Self {
        Self::available(system::SystemPrompt)
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn installed() -> Self {
        browser::installed()
    }

    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    pub(crate) fn installed() -> Self {
        Self::available(desktop::Desktop::system())
    }

    #[cfg(not(any(
        target_os = "ios",
        target_os = "linux",
        target_os = "macos",
        windows,
        target_arch = "wasm32"
    )))]
    pub(crate) const fn installed() -> Self {
        Self::Unsupported
    }
}

impl std::fmt::Debug for PasskeyPrompt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Available(_) => "Available",
            Self::Unsupported => "Unsupported",
        })
    }
}

#[derive(Debug, thiserror::Error)]
pub(super) enum PasskeySignInError {
    #[error("ask Core for a passkey challenge")]
    Challenge(#[source] NetworkError),
    #[error("ask for a passkey")]
    Prompt(#[source] PromptError),
    #[error("send the passkey to Core")]
    Finish(#[source] NetworkError),
}

#[derive(Debug, thiserror::Error)]
pub(super) enum AddPasskeyError {
    #[error("ask Core to start a new passkey")]
    Challenge(#[source] NetworkError),
    #[error("create the passkey")]
    Prompt(#[source] PromptError),
    #[error("save the passkey to the account")]
    Save(#[source] NetworkError),
}

async fn sign_in(
    http: &CoreSessionClient,
    prompt: &dyn PromptPasskeys,
) -> Result<SessionToken, PasskeySignInError> {
    let challenge = http
        .passkey_sign_in_challenge()
        .await
        .map_err(PasskeySignInError::Challenge)?;
    let assertion = prompt
        .sign(&challenge)
        .await
        .map_err(PasskeySignInError::Prompt)?;
    http.passkey_sign_in(&challenge, &assertion)
        .await
        .map(|(_, token)| token)
        .map_err(PasskeySignInError::Finish)
}

async fn add(
    http: &CoreSessionClient,
    session: &SessionToken,
    prompt: &dyn PromptPasskeys,
    name: &str,
    totp_code: Option<&str>,
) -> Result<(), AddPasskeyError> {
    let challenge = http
        .passkey_creation_challenge(session, totp_code)
        .await
        .map_err(AddPasskeyError::Challenge)?;
    let registration = prompt
        .create(&challenge)
        .await
        .map_err(AddPasskeyError::Prompt)?;
    http.add_passkey(session, &challenge, name, &registration)
        .await
        .map_err(AddPasskeyError::Save)
}

impl Account {
    #[must_use]
    pub const fn passkeys_supported(&self) -> bool {
        matches!(self.services.passkeys, PasskeyPrompt::Available(_))
    }

    pub fn sign_in_with_passkey(&mut self) {
        let PasskeyPrompt::Available(prompt) = self.services.passkeys.clone() else {
            unreachable!("invariant: passkey sign-in is offered only where a prompt exists")
        };
        self.sign_generation += 1;
        let generation = self.sign_generation;
        let http = self.http.clone();
        let sender = self.delivery.sender();
        self.phase = AccountPhase::Passkey;
        self.last_error = None;
        self.changed();
        self.sign_in = Some(AbortOnDropHandle::new(runtime().spawn(async move {
            let message = match sign_in(&http, &*prompt).await {
                Ok(token) => Message::Finalized(generation, Ok(token)),
                Err(error) => Message::PasskeyFailed(generation, error),
            };
            sender.offer(message).await;
        })));
    }

    pub(super) fn passkey_failed(&mut self, error: &PasskeySignInError) {
        self.sign_in = None;
        self.phase = match sign_in_failure(error) {
            None => AccountPhase::SignedOut,
            Some(message) => {
                tracing::warn!(error = %::diagnostics::chain(error), "passkey sign-in failed");
                AccountPhase::Error { message }
            }
        };
        self.changed();
    }

    pub fn add_passkey(&mut self, name: String, totp_code: Option<String>) {
        let PasskeyPrompt::Available(prompt) = self.services.passkeys.clone() else {
            unreachable!("invariant: adding a passkey is offered only where a prompt exists")
        };
        let Some((session, generation)) = self.begin_management() else {
            return;
        };
        let http = self.http.clone();
        let sender = self.delivery.sender();
        self.management.run(async move {
            let result = add(&http, &session, &*prompt, &name, totp_code.as_deref()).await;
            sender
                .offer(Message::PasskeyAdded(generation, result))
                .await;
        });
        self.changed();
    }
}

fn sign_in_failure(error: &PasskeySignInError) -> Option<String> {
    Some(match error {
        PasskeySignInError::Prompt(PromptError::Dismissed) => return None,
        PasskeySignInError::Prompt(
            PromptError::AlreadyRegistered | PromptError::Interrupted(_) | PromptError::System(_),
        ) => "Couldn’t use a passkey. Try again, or sign in another way.".to_owned(),
        PasskeySignInError::Challenge(source) => plain_failure(source),
        PasskeySignInError::Finish(source) => match source.core_code() {
            Some("unauthorized" | "not_found") => {
                "That passkey isn’t linked to an account. Sign in another way, then add a passkey in Settings.".to_owned()
            }
            Some("gone") => "That took too long. Try your passkey again.".to_owned(),
            Some(_) | None => plain_failure(source),
        },
    })
}

pub(super) fn add_failure(error: &AddPasskeyError) -> Option<&'static str> {
    Some(match error {
        AddPasskeyError::Prompt(PromptError::Dismissed) => return None,
        AddPasskeyError::Prompt(PromptError::AlreadyRegistered) => {
            "This device already has a passkey for your account."
        }
        AddPasskeyError::Prompt(PromptError::Interrupted(_) | PromptError::System(_)) => {
            "Couldn’t create the passkey. Try again."
        }
        AddPasskeyError::Challenge(source) | AddPasskeyError::Save(source) => {
            match source.core_code() {
                Some("forbidden") => "Check your authenticator code and try again.",
                Some("conflict") => "That passkey is already on your account.",
                Some("gone") => "That took too long. Add the passkey again.",
                Some("rate_limited") => "Too many requests. Wait a moment and try again.",
                Some(_) => "Couldn’t add the passkey. Try again.",
                None => "Couldn’t reach your account. Check your connection and try again.",
            }
        }
    })
}
