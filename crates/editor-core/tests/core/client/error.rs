use artisan_api::{ApiError, AuthFailure, ErrorCode, Failure, ThreadFailure, ThreadId};
use editor_core::client::{CallError, CallFailure, ForgeFault, ForgeName, Outdated, ResponseError};
use editor_core::{HostId, LoadThreadError, ThreadUnavailable};
use std::sync::Arc;

fn call(failure: CallFailure) -> CallError {
    CallError {
        forge: ForgeName::Unnamed,
        method: reqwest::Method::GET,
        path: "/threads/missing".to_owned(),
        failure: Box::new(failure),
    }
}

fn typed(status: reqwest::StatusCode, failure: Failure) -> CallError {
    let message = failure.to_string();
    call(CallFailure::Answer(ResponseError::Refused {
        status,
        error: ApiError::new(failure, message),
    }))
}

fn refused(status: reqwest::StatusCode, code: ErrorCode) -> CallError {
    call(CallFailure::Answer(ResponseError::Refused {
        status,
        error: ApiError::legacy(code, "thread missing not found".to_owned()),
    }))
}

#[test]
fn forge_failures_map_to_what_went_wrong_for_the_reader() {
    let cases = [
        (
            typed(
                reqwest::StatusCode::NOT_FOUND,
                Failure::Thread(ThreadFailure::NotFound {
                    thread: ThreadId("missing".into()),
                }),
            ),
            ForgeFault::Unrecognised,
        ),
        (
            typed(
                reqwest::StatusCode::UNAUTHORIZED,
                Failure::Auth(AuthFailure::NotPaired),
            ),
            ForgeFault::Unauthorized,
        ),
        (
            typed(reqwest::StatusCode::FORBIDDEN, Failure::Internal),
            ForgeFault::Failed,
        ),
        (
            refused(reqwest::StatusCode::NOT_FOUND, ErrorCode::NotFound),
            ForgeFault::Unrecognised,
        ),
        (
            refused(reqwest::StatusCode::FORBIDDEN, ErrorCode::Internal),
            ForgeFault::Unauthorized,
        ),
        (
            refused(reqwest::StatusCode::CONFLICT, ErrorCode::VersionMismatch),
            ForgeFault::Incompatible(Outdated::Unclear),
        ),
        (
            refused(
                reqwest::StatusCode::INTERNAL_SERVER_ERROR,
                ErrorCode::Internal,
            ),
            ForgeFault::Failed,
        ),
        (
            call(CallFailure::Answer(ResponseError::Unexplained {
                status: reqwest::StatusCode::BAD_GATEWAY,
                body: "upstream".to_owned(),
            })),
            ForgeFault::Failed,
        ),
        (
            call(CallFailure::Incompatible {
                forge_version: "0.1.0".to_owned(),
                protocol: 1,
            }),
            ForgeFault::Incompatible(Outdated::Forge),
        ),
        (
            call(CallFailure::Incompatible {
                forge_version: "99.0.0".to_owned(),
                protocol: artisan_api::PROTOCOL_VERSION + 1,
            }),
            ForgeFault::Incompatible(Outdated::Editor),
        ),
        (
            call(CallFailure::Inconsistent { check: "head" }),
            ForgeFault::Unreadable,
        ),
    ];
    for (error, fault) in cases {
        assert_eq!(error.fault(), fault, "{error:?}");
    }
}

#[test]
fn a_thread_forge_does_not_know_keeps_the_error_chain_out_of_the_headline() {
    let unavailable = ThreadUnavailable::Failed(Arc::new(LoadThreadError {
        host: HostId("mch_capture0000000000000000".to_owned()),
        thread: ThreadId("missing".into()),
        source: refused(reqwest::StatusCode::NOT_FOUND, ErrorCode::NotFound),
    }));
    let problem = unavailable.problem();
    assert!(
        !problem.headline().contains("load thread"),
        "the technical chain stays out of the headline: {problem:?}"
    );
    assert!(
        problem
            .detail()
            .is_some_and(|detail| detail.contains("load thread missing")),
        "the technical chain stays available as the detail: {problem:?}"
    );
}

#[test]
fn a_relay_close_tells_a_removed_computer_and_a_spent_quota_from_a_dropped_connection() {
    use artisan_account::relay_client::{
        CallFailure as Relay, ExchangeError, RelayCallError, RelayClose, SocketError,
    };
    let closed = |socket: SocketError| {
        call(CallFailure::Relay(RelayCallError {
            method: "GET".to_owned(),
            path: "/state".to_owned(),
            failure: Box::new(Relay::Exchange(ExchangeError::Socket(socket))),
        }))
    };
    let cases = [
        (
            SocketError::Closed(RelayClose::Revoked),
            ForgeFault::Removed,
        ),
        (
            SocketError::Closed(RelayClose::Forbidden),
            ForgeFault::Removed,
        ),
        (
            SocketError::Closed(RelayClose::OverQuota),
            ForgeFault::OverQuota,
        ),
        (
            SocketError::Closed(RelayClose::Replaced),
            ForgeFault::Unreachable,
        ),
        (
            SocketError::Closed(RelayClose::Other { code: 1001 }),
            ForgeFault::Unreachable,
        ),
        (SocketError::PeerClosed, ForgeFault::Unreachable),
    ];
    for (socket, fault) in cases {
        let error = closed(socket);
        assert_eq!(error.fault(), fault, "{error:?}");
    }
}
