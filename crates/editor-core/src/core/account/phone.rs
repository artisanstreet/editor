use super::{
    AbortOnDropHandle, Account, AccountPhase, Challenge, Message, NetworkError, PhoneWait,
    SecondFactor, runtime,
};
use artisan_account::network::{PhoneApprovalState, PhoneSignInResponse};
use std::time::Duration;

const POLL: Duration = Duration::from_secs(2);
const SHOWN_CODE_CHARS: usize = 12;

fn wait_of(result: Result<PhoneSignInResponse, NetworkError>) -> Result<PhoneWait, SecondFactor> {
    match result {
        Ok(PhoneSignInResponse {
            active: Some(approval),
        }) => match approval.state {
            PhoneApprovalState::Approved => Err(SecondFactor::Phone(approval.id)),
            PhoneApprovalState::Pending => Ok(PhoneWait::Showing {
                code: approval.id.chars().take(SHOWN_CODE_CHARS).collect(),
                label: approval.label,
                authenticator: approval.authenticator,
            }),
            PhoneApprovalState::Declined => Ok(PhoneWait::Declined),
            PhoneApprovalState::Expired | PhoneApprovalState::Consumed => Ok(PhoneWait::Expired),
        },
        Ok(PhoneSignInResponse { active: None }) => Ok(PhoneWait::Unreachable),
        Err(error) if error.core_code() == Some("gone") => Ok(PhoneWait::Expired),
        Err(error) => {
            tracing::warn!(
                error = %::diagnostics::chain(&error),
                "couldn't check the phone approval"
            );
            Ok(PhoneWait::Unreachable)
        }
    }
}

fn keeps_asking(result: &Result<PhoneSignInResponse, NetworkError>) -> bool {
    match result {
        Ok(PhoneSignInResponse {
            active: Some(approval),
        }) => approval.state == PhoneApprovalState::Pending,
        Ok(PhoneSignInResponse { active: None }) => true,
        Err(error) => error.core_code() != Some("gone"),
    }
}

impl Account {
    pub(super) fn watch_phone(&mut self) {
        let AccountPhase::EmailApproved { approval, .. } = &self.phase else {
            return;
        };
        if !matches!(approval.challenge, Challenge::Phone(_)) {
            return;
        }
        let (id, secret) = (approval.request_id.clone(), approval.request_secret.clone());
        self.sign_generation += 1;
        let generation = self.sign_generation;
        let http = self.http.clone();
        let sender = self.delivery.sender();
        self.sign_in = Some(AbortOnDropHandle::new(runtime().spawn(async move {
            loop {
                let result = http.phone_sign_in(&id, &secret).await;
                let keeps_asking = keeps_asking(&result);
                let (applied, acknowledged) = tokio::sync::oneshot::channel();
                if sender
                    .send(Message::Phone(generation, result, applied))
                    .await
                    .is_err()
                {
                    return;
                }
                if !keeps_asking || acknowledged.await.is_err() {
                    return;
                }
                if let Err(error) = artisan_runtime::sleep(POLL).await {
                    tracing::warn!(generation, %error, "couldn't schedule the phone approval check");
                    return;
                }
            }
        })));
    }

    pub(super) fn phone_answered(&mut self, result: Result<PhoneSignInResponse, NetworkError>) {
        match wait_of(result) {
            Err(factor) => self.finish_sign_in(Some(factor)),
            Ok(wait) => {
                if let AccountPhase::EmailApproved { approval, .. } = &mut self.phase
                    && let Challenge::Phone(shown) = &mut approval.challenge
                    && *shown != wait
                {
                    *shown = wait;
                    self.changed();
                }
            }
        }
    }
}
