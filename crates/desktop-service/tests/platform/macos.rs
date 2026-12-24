use desktop_service::{
    ipc::{Account, ScreenSession, Seat, SessionId, SessionScene},
    platform::macos::{ConsoleUser, Resident, open_to_agents, seat_of},
};

fn user(session: &str, account: &str) -> ConsoleUser {
    ConsoleUser {
        session: SessionId::new(session),
        account: Account::new(account),
        at_the_screen: true,
        signed_in: true,
        locked: false,
    }
}

fn away(user: ConsoleUser) -> ConsoleUser {
    ConsoleUser {
        at_the_screen: false,
        ..user
    }
}

fn resident(session: &str, account: &str) -> Resident {
    Resident {
        session: SessionId::new(session),
        account: Account::new(account),
    }
}

fn showing(session: &str, scene: SessionScene) -> Seat {
    Seat::Showing(ScreenSession {
        id: SessionId::new(session),
        scene,
    })
}

#[test]
fn locking_keeps_the_session_and_changes_only_what_it_shows() {
    let agents = [resident("100", "501")];
    let account = Account::new("501");
    let open = user("100", "501");
    let locked = ConsoleUser {
        locked: true,
        ..open.clone()
    };
    assert_eq!(
        seat_of(&[open], &agents),
        showing(
            "100",
            SessionScene::Active {
                account: account.clone()
            }
        )
    );
    assert_eq!(
        seat_of(&[locked], &agents),
        showing("100", SessionScene::Locked { account })
    );
}

#[test]
fn a_session_is_shown_only_once_its_own_agent_can_start_a_helper() {
    let users = [away(user("100", "501")), user("200", "502")];
    let first = resident("100", "501");
    assert_eq!(
        seat_of(&users, std::slice::from_ref(&first)),
        Seat::Changing,
        "the agent of the account that left must not stand in"
    );
    assert_eq!(
        seat_of(&users, &[first, resident("200", "502")]),
        showing(
            "200",
            SessionScene::Active {
                account: Account::new("502")
            }
        )
    );
}

#[test]
fn switching_to_the_login_window_leaves_the_signed_in_session_behind() {
    let users = [away(user("100", "501"))];
    let agents = [resident("100", "501"), resident("300", "0")];
    assert_eq!(
        seat_of(&users, &agents),
        showing("300", SessionScene::SignIn)
    );
}

#[test]
fn a_session_that_is_still_signing_in_is_not_shown_as_a_desktop() {
    let signing_in = ConsoleUser {
        signed_in: false,
        ..user("200", "502")
    };
    assert_eq!(
        seat_of(std::slice::from_ref(&signing_in), &[]),
        Seat::Changing
    );
    assert_eq!(
        seat_of(&[signing_in], &[resident("200", "0")]),
        showing("200", SessionScene::SignIn)
    );
}

#[test]
fn agents_only_get_the_unlocked_desktop_of_the_account_that_owns_it() {
    let account = Account::new("501");
    let session = |scene| ScreenSession {
        id: SessionId::new("100"),
        scene,
    };
    let active = session(SessionScene::Active {
        account: account.clone(),
    });
    assert!(open_to_agents(&active, &[resident("100", "501")]));
    assert!(
        !open_to_agents(&active, &[resident("100", "0")]),
        "a root agent must not start one"
    );
    assert!(
        !open_to_agents(&active, &[resident("200", "501")]),
        "another session must not start one"
    );
    for scene in [SessionScene::Locked { account }, SessionScene::SignIn] {
        assert!(!open_to_agents(
            &session(scene),
            &[resident("100", "501"), resident("100", "0")]
        ));
    }
}
