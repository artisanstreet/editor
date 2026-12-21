use artisan_account::network::NetworkError;
use artisan_account::relay_client::{HELD_REDIAL, Redial, RelayClose};
use std::time::Duration;

const SENT_BY_THE_RELAY: [(u16, RelayClose); 8] = [
    (4001, RelayClose::Replaced),
    (4002, RelayClose::Revoked),
    (4401, RelayClose::Unauthenticated),
    (4403, RelayClose::Forbidden),
    (4408, RelayClose::Protocol),
    (4429, RelayClose::OverQuota),
    (1011, RelayClose::SendFailed),
    (1013, RelayClose::RoomFull),
];

#[test]
fn every_code_the_relay_sends_decodes_to_its_own_reason() {
    for (code, reason) in SENT_BY_THE_RELAY {
        assert_eq!(RelayClose::from_code(code), reason, "code {code}");
    }
}

#[test]
fn codes_the_relay_never_sends_keep_their_number() {
    for code in [1000, 1001, 1006, 4000, 4003, 4400, 4999] {
        assert_eq!(
            RelayClose::from_code(code),
            RelayClose::Other { code },
            "code {code}"
        );
    }
}

#[test]
fn a_removed_machine_is_never_redialed() {
    for code in [4002, 4403] {
        let redial = RelayClose::from_code(code).redial();
        assert_eq!(redial, Redial::Stop, "code {code}");
        assert_eq!(
            redial.delay(Duration::from_millis(250)),
            None,
            "code {code}"
        );
    }
}

#[test]
fn quota_replacement_and_protocol_closes_wait_out_the_hold_whatever_the_backoff() {
    for code in [4429, 4001, 4408] {
        let redial = RelayClose::from_code(code).redial();
        assert_eq!(
            redial.delay(Duration::from_millis(250)),
            Some(HELD_REDIAL),
            "code {code}"
        );
        assert_eq!(
            redial.delay(HELD_REDIAL * 2),
            Some(HELD_REDIAL * 2),
            "code {code}"
        );
    }
}

#[test]
fn ordinary_drops_redial_after_the_callers_backoff() {
    let backoff = Duration::from_millis(500);
    assert_eq!(Redial::after(None).delay(backoff), Some(backoff));
    for code in [4401, 1011, 1013, 1001, 4999] {
        assert_eq!(
            Redial::after(Some(RelayClose::from_code(code))).delay(backoff),
            Some(backoff),
            "code {code}"
        );
    }
}

#[test]
fn a_ticket_core_refuses_reads_as_the_close_the_relay_would_have_sent() {
    let refused = |status, code: &str| NetworkError::Core {
        status,
        action: "issue a Relay ticket",
        code: code.to_owned(),
        message: String::new(),
        request_id: "request".to_owned(),
    };
    assert_eq!(
        RelayClose::of_ticket_refusal(&refused(429, "quota_exceeded")),
        Some(RelayClose::OverQuota)
    );
    assert_eq!(
        RelayClose::of_ticket_refusal(&refused(403, "forbidden")),
        Some(RelayClose::Forbidden)
    );
    for (status, code) in [
        (401, "unauthorized"),
        (429, "rate_limited"),
        (500, "internal"),
    ] {
        assert_eq!(
            RelayClose::of_ticket_refusal(&refused(status, code)),
            None,
            "{code}"
        );
    }
    let unreachable = NetworkError::UnexpectedStatus {
        action: "issue a Relay ticket",
        status: 502,
    };
    assert_eq!(RelayClose::of_ticket_refusal(&unreachable), None);
}
