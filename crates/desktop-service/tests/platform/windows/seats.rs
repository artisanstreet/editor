use super::{Present, can_be_shown, choose};
use crate::ipc::{Account, ScreenSession, Seat, SessionId, SessionScene};
use windows::Win32::System::RemoteDesktop::{WTSActive, WTSConnected, WTSDisconnected, WTSListen};

fn owner() -> Account {
    Account::new("S-1-5-21-1-1001")
}

fn other() -> Account {
    Account::new("S-1-5-21-1-1002")
}

fn session(id: u32, account: Option<Account>) -> Present {
    Present {
        id,
        active: true,
        locked: false,
        account,
    }
}

fn showing(id: u32, scene: SessionScene) -> Seat {
    Seat::Showing(ScreenSession {
        id: SessionId::new(id.to_string()),
        scene,
    })
}

#[test]
fn the_owner_is_followed_from_the_console_to_remote_desktop() {
    let remote = [session(1, None), session(3, Some(owner()))];
    assert_eq!(
        choose(&remote, Some(1), &owner()),
        showing(3, SessionScene::Active { account: owner() }),
        "the owner's remote session wins over an empty console"
    );
    let both = [session(3, Some(owner())), session(4, Some(owner()))];
    assert_eq!(
        choose(&both, Some(4), &owner()),
        showing(4, SessionScene::Active { account: owner() }),
        "the console wins between two sessions of the owner"
    );
}

#[test]
fn the_console_is_shown_when_the_owner_is_away() {
    let switched = Present {
        active: false,
        ..session(1, Some(owner()))
    };
    assert_eq!(
        choose(
            &[switched.clone(), session(2, Some(other()))],
            Some(2),
            &owner()
        ),
        showing(2, SessionScene::Active { account: other() }),
        "a user switch shows the other person's session"
    );
    assert_eq!(
        choose(&[switched.clone(), session(2, None)], Some(2), &owner()),
        showing(2, SessionScene::SignIn),
        "nobody signed in at the console means the sign-in screen"
    );
    assert_eq!(
        choose(&[switched], None, &owner()),
        Seat::Changing,
        "no console while Windows switches sessions"
    );
}

#[test]
fn a_locked_owner_stays_in_the_same_session() {
    let locked = Present {
        locked: true,
        ..session(1, Some(owner()))
    };
    assert_eq!(
        choose(&[locked], Some(1), &owner()),
        showing(1, SessionScene::Locked { account: owner() }),
        "locking changes the scene and not the session"
    );
}

#[test]
fn the_sign_in_screen_is_shown_before_anyone_is_active() {
    let shown = [
        (0, WTSDisconnected),
        (1, WTSConnected),
        (2, WTSActive),
        (3, WTSDisconnected),
        (65_536, WTSListen),
    ]
    .into_iter()
    .filter(|(session, state)| can_be_shown(*session, *state))
    .map(|(session, _)| session)
    .collect::<Vec<_>>();
    assert_eq!(
        shown,
        [1, 2],
        "a console nobody signed in to is only connected"
    );
}
