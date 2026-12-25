use super::RemoteSignIn;
use crate::{
    CoreSessionClient, RemoteRedeemed, SessionToken,
    network::{NetworkError, Refusal},
};
use std::time::Duration;

const POLL: Duration = Duration::from_secs(2);
const RETRIES: u32 = 20;

#[derive(Debug, thiserror::Error)]
pub enum ApprovalError {
    #[error("no sign-in approval within {} minutes", RemoteSignIn::APPROVAL_WINDOW.as_secs() / 60)]
    TimedOut(#[source] tokio::time::error::Elapsed),
    #[error("the approval expired before it was collected")]
    Lapsed(#[source] Box<NetworkError>),
    #[error("check whether the sign-in was approved")]
    Check(#[source] Box<NetworkError>),
}

impl RemoteSignIn {
    pub const APPROVAL_WINDOW: Duration = Duration::from_mins(10);

    pub async fn wait_for_approval(
        &self,
        http: &CoreSessionClient,
    ) -> Result<SessionToken, ApprovalError> {
        wait(|| http.remote_redeem(self.verifier())).await
    }
}

async fn wait<F: Future<Output = Result<RemoteRedeemed, NetworkError>>>(
    mut redeem: impl FnMut() -> F,
) -> Result<SessionToken, ApprovalError> {
    tokio::time::timeout(RemoteSignIn::APPROVAL_WINDOW, async {
        let mut retries = 0;
        loop {
            match redeem().await {
                Ok(RemoteRedeemed::SignedIn(session)) => return Ok(session),
                Ok(RemoteRedeemed::Pending) => retries = 0,
                Err(error) if error.refusal() == Some(Refusal::Unauthorized) => {
                    return Err(ApprovalError::Lapsed(Box::new(error)));
                }
                Err(
                    error @ (NetworkError::Transport { .. }
                    | NetworkError::UnexpectedStatus {
                        status: 500..=599, ..
                    }),
                ) if retries < RETRIES => {
                    retries += 1;
                    let cause: &dyn std::error::Error = &error;
                    tracing::debug!(retries, error = cause, "sign-in approval check will retry");
                }
                Err(error) => return Err(ApprovalError::Check(Box::new(error))),
            }
            tokio::time::sleep(POLL).await;
        }
    })
    .await
    .map_err(ApprovalError::TimedOut)?
}

#[cfg(test)]
#[path = "../../tests/remote/approval.rs"]
mod tests;
