use super::*;

fn refused(code: &str) -> NetworkError {
    NetworkError::Core {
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

#[test]
fn an_unapproved_sign_in_keeps_waiting_until_its_window_closes() {
    assert!(matches!(
        after_poll(Ok(RemoteRedeemed::Pending), 3, Duration::from_secs(30)),
        Waiting::Again { unreachable: 0 }
    ));
    assert!(matches!(
        after_poll(Ok(RemoteRedeemed::Pending), 0, APPROVAL_WINDOW),
        Waiting::Failed(LoginError::Unapproved)
    ));
}

#[test]
fn an_approval_ends_the_wait_with_its_session() {
    let session = SessionToken::new("session-secret".to_owned());
    assert!(matches!(
        after_poll(Ok(RemoteRedeemed::SignedIn(session.clone())), 0, Duration::ZERO),
        Waiting::Approved(opened) if opened == session
    ));
}

#[test]
fn an_approval_that_ran_out_stops_the_wait_instead_of_polling_on() {
    assert!(matches!(
        after_poll(Err(refused("unauthorized")), 0, Duration::ZERO),
        Waiting::Failed(LoginError::Lapsed(_))
    ));
}

#[test]
fn an_unreachable_core_is_retried_a_bounded_number_of_times() {
    assert!(matches!(
        after_poll(Err(unreachable()), 4, Duration::ZERO),
        Waiting::Again { unreachable: 5 }
    ));
    assert!(matches!(
        after_poll(Err(unreachable()), UNREACHABLE_POLLS, Duration::ZERO),
        Waiting::Failed(LoginError::Poll(_))
    ));
    assert!(matches!(
        after_poll(Err(refused("rate_limited")), 0, Duration::ZERO),
        Waiting::Failed(LoginError::Poll(_))
    ));
}
