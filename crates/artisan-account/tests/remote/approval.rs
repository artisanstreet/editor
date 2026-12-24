use super::*;
use std::future::{pending, ready};
use tokio::time::Instant;

fn refused(status: u16, code: &str) -> NetworkError {
    NetworkError::Core {
        status,
        action: "collect the approved sign-in",
        code: code.to_owned(),
        message: code.to_owned(),
        request_id: "req_1".to_owned(),
    }
}

fn unreachable() -> NetworkError {
    NetworkError::UnexpectedStatus {
        action: "collect the approved sign-in",
        status: 502,
    }
}

#[tokio::test(start_paused = true)]
async fn pending_and_stalled_requests_both_stop_at_the_deadline() {
    let start = Instant::now();
    assert!(matches!(
        wait(|| ready(Ok(RemoteRedeemed::Pending))).await,
        Err(ApprovalError::TimedOut(_))
    ));
    assert_eq!(start.elapsed(), RemoteSignIn::APPROVAL_WINDOW);
    let start = Instant::now();
    assert!(matches!(
        wait(pending).await,
        Err(ApprovalError::TimedOut(_))
    ));
    assert_eq!(start.elapsed(), RemoteSignIn::APPROVAL_WINDOW);
}

#[tokio::test(start_paused = true)]
async fn a_pending_reply_resets_retries_and_approval_returns_the_session() {
    let start = Instant::now();
    let session = SessionToken::new("session-secret".to_owned());
    let mut replies = (0..RETRIES).map(|_| Err(unreachable())).chain([
        Ok(RemoteRedeemed::Pending),
        Err(unreachable()),
        Ok(RemoteRedeemed::SignedIn(session.clone())),
    ]);
    let approved = wait(|| ready(replies.next().expect("no more calls after approval")))
        .await
        .unwrap();
    assert_eq!(approved, session);
    assert_eq!(start.elapsed(), POLL * (RETRIES + 2));
}

#[tokio::test(start_paused = true)]
async fn expired_or_refused_requests_and_missing_cookies_are_not_redeemed_twice() {
    let start = Instant::now();
    assert!(matches!(
        wait(|| ready(Err(refused(401, "unauthorized")))).await,
        Err(ApprovalError::Lapsed(_))
    ));
    assert!(matches!(
        wait(|| ready(Err(refused(429, "rate_limited")))).await,
        Err(ApprovalError::Check(_))
    ));
    assert!(matches!(
        wait(|| ready(Err(NetworkError::NoSession {
            action: "open the session"
        })))
        .await,
        Err(ApprovalError::Check(_))
    ));
    assert_eq!(start.elapsed(), Duration::ZERO);
}

#[tokio::test(start_paused = true)]
async fn network_failures_exhaust_the_retry_budget_and_preserve_the_last_error() {
    let start = Instant::now();
    let Err(ApprovalError::Check(error)) = wait(|| ready(Err(unreachable()))).await else {
        panic!("a prolonged outage must surface its cause");
    };
    assert!(matches!(
        *error,
        NetworkError::UnexpectedStatus { status: 502, .. }
    ));
    assert_eq!(start.elapsed(), POLL * RETRIES);
}
