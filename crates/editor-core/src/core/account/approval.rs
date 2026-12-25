use super::{AbortOnDropHandle, Account, AccountPhase, BrowserFailure, Message, failure, runtime};
use artisan_account::{RemoteSignIn, remote::ApprovalError};

impl Account {
    pub(super) fn sign_in_from_browser(&mut self, auth_origin: &str) -> Option<String> {
        let request = match RemoteSignIn::generate() {
            Ok(request) => request,
            Err(error) => {
                tracing::warn!(error = %::diagnostics::chain(&error), "couldn't start device sign-in");
                self.reject_sign_in("Couldn't start browser sign-in. Try again.".to_owned());
                return None;
            }
        };
        let link = request.link(auth_origin, "Artisan Editor");
        self.sign_generation += 1;
        let generation = self.sign_generation;
        let http = self.http.clone();
        let sender = self.delivery.sender();
        self.phase = AccountPhase::DeviceApproval {
            code: request.code(),
        };
        self.last_error = None;
        self.changed();
        self.sign_in = Some(AbortOnDropHandle::new(runtime().spawn(async move {
            let result = match request.wait_for_approval(&http).await {
                Ok(token) => Message::Finalized(generation, Ok(token)),
                Err(error) => Message::BrowserFailed(generation, BrowserFailure::Approval(error)),
            };
            sender.offer(result).await;
        })));
        Some(link)
    }

    pub fn browser_launch_failed(&mut self, error: &dyn std::error::Error) {
        tracing::warn!(error = %::diagnostics::chain(error), "couldn't open the sign-in page");
        if matches!(
            self.phase,
            AccountPhase::DeviceApproval { .. } | AccountPhase::Browser { .. }
        ) {
            self.sign_generation += 1;
            self.reject_sign_in(
                "Couldn't open your browser. Check your default browser and try again.".to_owned(),
            );
        }
    }
}

pub(super) fn message(error: &ApprovalError) -> String {
    tracing::warn!(error = %::diagnostics::chain(error), "browser sign-in failed");
    match error {
        ApprovalError::TimedOut(_) | ApprovalError::Lapsed(_) => {
            "That browser sign-in expired. Start again."
        }
        ApprovalError::Check(error) => failure::sign_in_failure(error),
    }
    .to_owned()
}
