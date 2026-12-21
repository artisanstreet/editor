use super::{NetworkError, SessionEnd};
use artisan_account::network::{Refusal, settings::Change};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Proof {
    Code,
    Missing,
}

impl Proof {
    const fn of(code: Option<&String>) -> Self {
        match code {
            Some(_) => Self::Code,
            None => Self::Missing,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Attempt {
    Load,
    Name,
    Username,
    Phone,
    Picture,
    EnableEmail,
    Unlink(Proof),
    SetUpAuthenticator,
    ConfirmAuthenticator,
    TurnOffAuthenticator,
    SignOutDevice,
    AddPasskey(Proof),
    RemovePasskey(Proof),
    Disable,
    Delete(Proof),
    KeepAccount,
}

impl Attempt {
    #[must_use]
    pub const fn of(change: &Change) -> Self {
        match change {
            Change::Reload => Self::Load,
            Change::Name(_) => Self::Name,
            Change::Username(_) => Self::Username,
            Change::Phone(_) => Self::Phone,
            Change::Avatar(_) => Self::Picture,
            Change::EnableEmail => Self::EnableEmail,
            Change::Unlink(_, code) => Self::Unlink(Proof::of(code.as_ref())),
            Change::Enroll => Self::SetUpAuthenticator,
            Change::Confirm(_) => Self::ConfirmAuthenticator,
            Change::DisableTotp(_) => Self::TurnOffAuthenticator,
            Change::Revoke(_) => Self::SignOutDevice,
            Change::RemovePasskey(_, code) => Self::RemovePasskey(Proof::of(code.as_ref())),
            Change::DisableAccount => Self::Disable,
            Change::Delete(code) => Self::Delete(Proof::of(code.as_ref())),
            Change::CancelDeletion => Self::KeepAccount,
        }
    }

    #[must_use]
    pub const fn add_passkey(code: Option<&String>) -> Self {
        Self::AddPasskey(Proof::of(code))
    }

    const fn sent_code(self) -> bool {
        match self {
            Self::ConfirmAuthenticator
            | Self::TurnOffAuthenticator
            | Self::Unlink(Proof::Code)
            | Self::AddPasskey(Proof::Code)
            | Self::RemovePasskey(Proof::Code)
            | Self::Delete(Proof::Code) => true,
            Self::Load
            | Self::Name
            | Self::Username
            | Self::Phone
            | Self::Picture
            | Self::EnableEmail
            | Self::Unlink(Proof::Missing)
            | Self::SetUpAuthenticator
            | Self::SignOutDevice
            | Self::AddPasskey(Proof::Missing)
            | Self::RemovePasskey(Proof::Missing)
            | Self::Disable
            | Self::Delete(Proof::Missing)
            | Self::KeepAccount => false,
        }
    }

    #[must_use]
    pub fn ended_session(self, error: &NetworkError) -> Option<SessionEnd> {
        match (self, error.refusal()) {
            (Self::AddPasskey(_) | Self::KeepAccount, Some(Refusal::Gone)) => None,
            _ => SessionEnd::of(error),
        }
    }

    #[must_use]
    pub fn failure(self, error: &NetworkError) -> &'static str {
        error
            .refusal()
            .map_or_else(|| unanswered(error), |refusal| self.refused(refusal))
    }

    const fn refused(self, refusal: Refusal) -> &'static str {
        match (refusal, self) {
            (Refusal::Forbidden, _) if self.sent_code() => {
                "That code didn’t match. Try the latest one from your authenticator app."
            }
            (Refusal::Forbidden | Refusal::Unauthorized, _) => {
                "Sign out and in again to confirm it’s you, then try once more."
            }
            (Refusal::Conflict, Self::Username) => "That username is taken. Try another.",
            (Refusal::Conflict, Self::Unlink(_)) => "Keep at least one way to sign in.",
            (Refusal::Conflict, Self::SetUpAuthenticator | Self::ConfirmAuthenticator) => {
                "Two-step sign-in is already on."
            }
            (Refusal::Conflict, Self::AddPasskey(_)) => "That passkey is already on your account.",
            (Refusal::BadRequest, Self::Name | Self::Username | Self::Phone) => {
                "Check the value you entered and try again."
            }
            (Refusal::BadRequest, Self::Picture) => "That picture can’t be used. Choose another.",
            (Refusal::BadRequest, Self::Unlink(_)) => "That sign-in method is already removed.",
            (Refusal::BadRequest, Self::ConfirmAuthenticator) => {
                "Start setting up two-step sign-in again."
            }
            (Refusal::BadRequest, Self::TurnOffAuthenticator) => "Two-step sign-in is already off.",
            (Refusal::NotFound, Self::RemovePasskey(_)) => "That passkey is already removed.",
            (Refusal::NotFound, Self::SignOutDevice) => "That device is already signed out.",
            (Refusal::Gone, Self::KeepAccount) => "Your account isn’t scheduled for deletion.",
            (Refusal::Gone, Self::AddPasskey(_)) => "That took too long. Add the passkey again.",
            (Refusal::Gone, _) => SessionEnd::AccountGone.message(),
            (Refusal::PayloadTooLarge, Self::Picture) => {
                "That picture is too large. Choose a smaller one."
            }
            (
                Refusal::Conflict
                | Refusal::BadRequest
                | Refusal::NotFound
                | Refusal::PayloadTooLarge,
                _,
            ) => "Couldn’t make that change. Try again.",
            (Refusal::RateLimited, _) => RATE_LIMITED,
            (Refusal::QuotaExceeded, _) => QUOTA,
            (Refusal::Unavailable | Refusal::Internal | Refusal::Unknown, _) => UNAVAILABLE,
        }
    }
}

const RATE_LIMITED: &str = "Too many attempts. Wait a while and try again.";
const QUOTA: &str = "You’ve used this month’s limit on your plan.";
const UNAVAILABLE: &str = "Your account isn’t available right now. Try again in a moment.";

const fn unanswered(error: &NetworkError) -> &'static str {
    if error.no_connection() {
        "Couldn’t reach your account. Check your connection and try again."
    } else {
        UNAVAILABLE
    }
}

pub(super) fn sign_in_failure(error: &NetworkError) -> &'static str {
    match error.refusal() {
        Some(Refusal::BadRequest) => "Check your email address and try again.",
        Some(Refusal::Unauthorized) => "That sign-in link is invalid or already used.",
        Some(Refusal::Forbidden) => {
            "That sign-in wasn’t approved, or it’s already finished. Start again."
        }
        Some(Refusal::Gone) => "That sign-in request expired. Start again.",
        Some(Refusal::RateLimited) => RATE_LIMITED,
        Some(Refusal::QuotaExceeded) => QUOTA,
        None if error.no_connection() => {
            "Couldn’t reach Artisan. Check your connection and try again."
        }
        Some(
            Refusal::NotFound
            | Refusal::Conflict
            | Refusal::PayloadTooLarge
            | Refusal::Unavailable
            | Refusal::Internal
            | Refusal::Unknown,
        )
        | None => "Signing in isn’t available right now. Try again in a moment.",
    }
}
