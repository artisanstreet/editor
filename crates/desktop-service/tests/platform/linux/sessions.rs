use super::{Display, Facts, Sighting, follow, seat};
use crate::ipc::{Account, ScreenSession, Seat, SessionId, SessionScene};
use std::time::Duration;

fn facts(class: &str) -> Facts {
    Facts {
        id: "4".to_owned(),
        user: 1000,
        class: class.to_owned(),
        state: "active".to_owned(),
        lock_hint: false,
    }
}

fn showing(id: &str, scene: SessionScene) -> Seat {
    Seat::Showing(ScreenSession {
        id: SessionId::new(id),
        scene,
    })
}

fn account() -> Account {
    Account::new("1000")
}

#[test]
fn greeters_show_sign_in_and_people_show_their_desktop() {
    let look = |facts: &Facts| seat(Some(facts), false, Duration::ZERO);
    assert_eq!(look(&facts("greeter")), showing("4", SessionScene::SignIn));
    assert_eq!(
        look(&facts("lock-screen")),
        showing("4", SessionScene::SignIn)
    );
    assert_eq!(
        look(&facts("user")),
        showing("4", SessionScene::Active { account: account() })
    );
}

#[test]
fn either_the_hint_or_a_covered_screen_means_locked() {
    let locked = showing("4", SessionScene::Locked { account: account() });
    let hinted = Facts {
        lock_hint: true,
        ..facts("user")
    };
    assert_eq!(seat(Some(&hinted), false, Duration::ZERO), locked);
    assert_eq!(seat(Some(&facts("user")), true, Duration::ZERO), locked);
}

#[test]
fn an_empty_seat_becomes_a_text_sign_in_only_after_a_handover() {
    assert_eq!(seat(None, false, Duration::from_secs(1)), Seat::Changing);
    assert_eq!(
        seat(None, false, Duration::from_secs(5)),
        showing("console", SessionScene::SignIn)
    );
    let closing = Facts {
        state: "closing".to_owned(),
        ..facts("user")
    };
    assert_eq!(seat(Some(&closing), false, Duration::ZERO), Seat::Changing);
}

#[test]
fn a_desktop_that_starts_slowly_is_opened_again_once_it_appears() {
    let mut display = Display::Awaited;
    let ready = [
        Sighting::Missing,
        Sighting::MissingTooLong,
        Sighting::MissingTooLong,
        Sighting::Shown,
        Sighting::Shown,
    ]
    .map(|sighting| {
        let (next, ready) = follow(display, sighting);
        display = next;
        ready
    });
    assert_eq!(ready, [false, true, true, false, true]);
}
