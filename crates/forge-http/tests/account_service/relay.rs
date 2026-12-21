use super::{RELAY_BACKOFF_MAX, RELAY_BACKOFF_MIN, RELAY_HEALTHY_AFTER, RelayPace, RelayTurnError};
use crate::core::CoreCallError;
use artisan_account::relay_client::{HELD_REDIAL, RelayClose};
use std::time::Duration;

const SHORT: Duration = Duration::from_secs(2);

fn waits(turns: &[(Duration, Option<RelayClose>)]) -> Vec<Option<Duration>> {
    let mut pace = RelayPace::START;
    turns
        .iter()
        .map(|(lasted, close)| {
            let (wait, next) = pace.after_turn(*lasted, *close);
            pace = next;
            wait
        })
        .collect()
}

#[test]
fn ordinary_drops_reconnect_with_a_doubling_wait_that_a_healthy_turn_resets() {
    let drops = waits(&[
        (SHORT, None),
        (SHORT, Some(RelayClose::SendFailed)),
        (SHORT, Some(RelayClose::Other { code: 1001 })),
        (RELAY_HEALTHY_AFTER, None),
        (SHORT, Some(RelayClose::Unauthenticated)),
    ]);
    assert_eq!(
        drops,
        [
            Some(RELAY_BACKOFF_MIN),
            Some(RELAY_BACKOFF_MIN * 2),
            Some(RELAY_BACKOFF_MIN * 4),
            Some(RELAY_BACKOFF_MIN),
            Some(RELAY_BACKOFF_MIN * 2),
        ]
    );
    let long_outage = waits(&[(SHORT, None); 12]);
    assert_eq!(long_outage.last(), Some(&Some(RELAY_BACKOFF_MAX)));
}

#[test]
fn a_revoked_machine_stops_dialing_even_after_a_long_healthy_connection() {
    for close in [RelayClose::Revoked, RelayClose::Forbidden] {
        assert_eq!(waits(&[(SHORT, Some(close))]), [None], "{close:?}");
        assert_eq!(
            waits(&[(RELAY_HEALTHY_AFTER * 60, Some(close))]),
            [None],
            "{close:?}"
        );
    }
}

#[test]
fn quota_and_replacement_never_redial_sooner_than_the_hold() {
    for close in [RelayClose::OverQuota, RelayClose::Replaced] {
        let repeated = waits(&[
            (RELAY_HEALTHY_AFTER * 60, Some(close)),
            (SHORT, Some(close)),
            (SHORT, Some(close)),
        ]);
        assert_eq!(repeated, [Some(HELD_REDIAL); 3], "{close:?}");
    }
}

#[test]
fn a_ticket_refused_for_quota_holds_like_the_quota_close_it_would_have_met() {
    let refused = |status: u16| RelayTurnError::Ticket {
        machine: "machine".to_owned(),
        source: CoreCallError::Refused {
            call: "relay ticket",
            status: reqwest::StatusCode::from_u16(status).expect("a valid status"),
            body: String::new(),
        },
    };
    assert_eq!(refused(429).relay_close(), Some(RelayClose::OverQuota));
    assert_eq!(
        waits(&[(SHORT, refused(429).relay_close())]),
        [Some(HELD_REDIAL)]
    );
    for status in [401, 403, 500] {
        assert_eq!(refused(status).relay_close(), None, "{status}");
    }
}
