use super::{Reach, Variables, allowed, reach};
use crate::ipc::{Access, Account, HelperRole, SessionScene};

fn variables(pairs: &[(&str, &str)]) -> Variables {
    pairs
        .iter()
        .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
        .collect()
}

fn active() -> SessionScene {
    SessionScene::Active {
        account: Account::new("1000"),
    }
}

#[test]
fn desktops_that_allow_capture_reach_the_screen_themselves() {
    let sway = variables(&[("WAYLAND_DISPLAY", "wayland-1"), ("SWAYSOCK", "/s")]);
    let labwc = variables(&[
        ("WAYLAND_DISPLAY", "wayland-0"),
        ("XDG_CURRENT_DESKTOP", "labwc:wlroots"),
    ]);
    let x11 = variables(&[("DISPLAY", ":0")]);
    for (desktop, wanted) in [
        (sway, Reach::ItselfWatched),
        (labwc, Reach::ItselfWatched),
        (x11, Reach::Itself),
    ] {
        assert_eq!(
            reach(HelperRole::Screen, &active(), &desktop, Access::Unattended),
            wanted
        );
        assert_eq!(
            reach(
                HelperRole::Screen,
                &SessionScene::SignIn,
                &desktop,
                Access::Unattended
            ),
            Reach::Service
        );
    }
}

#[test]
fn gnome_needs_the_service_only_when_nobody_can_answer_the_portal() {
    let gnome = variables(&[
        ("WAYLAND_DISPLAY", "wayland-0"),
        ("DISPLAY", ":0"),
        ("XDG_CURRENT_DESKTOP", "GNOME"),
    ]);
    assert_eq!(
        reach(HelperRole::Screen, &active(), &gnome, Access::Unattended),
        Reach::Service
    );
    assert_eq!(
        reach(HelperRole::Screen, &active(), &gnome, Access::AskSomeone),
        Reach::ItselfWatched
    );
}

#[test]
fn only_a_portal_that_stops_at_the_lock_screen_hands_over_to_the_service() {
    let gnome = variables(&[
        ("WAYLAND_DISPLAY", "wayland-0"),
        ("XDG_CURRENT_DESKTOP", "GNOME"),
    ]);
    let locked = SessionScene::Locked {
        account: Account::new("1000"),
    };
    assert_eq!(
        reach(HelperRole::Screen, &locked, &gnome, Access::AskSomeone),
        Reach::Service
    );
    let kde = variables(&[
        ("WAYLAND_DISPLAY", "wayland-0"),
        ("XDG_CURRENT_DESKTOP", "KDE"),
    ]);
    assert_eq!(
        reach(HelperRole::Screen, &locked, &kde, Access::AskSomeone),
        Reach::ItselfWatched
    );
}

#[test]
fn a_text_console_is_read_by_the_service() {
    assert_eq!(
        reach(
            HelperRole::Screen,
            &active(),
            &Variables::new(),
            Access::AskSomeone
        ),
        Reach::Service
    );
}

#[test]
fn agents_only_get_the_unlocked_desktop_of_a_person() {
    let locked = SessionScene::Locked {
        account: Account::new("1000"),
    };
    assert!(allowed(HelperRole::Agent, &active(), 1000));
    assert!(!allowed(HelperRole::Agent, &active(), 0));
    assert!(!allowed(HelperRole::Agent, &locked, 1000));
    assert!(!allowed(HelperRole::Agent, &SessionScene::SignIn, 1000));
    assert!(allowed(HelperRole::Screen, &locked, 1000));
}

#[test]
fn agents_never_reach_the_devices_of_the_service() {
    for access in [Access::Unattended, Access::AskSomeone] {
        assert_eq!(
            reach(HelperRole::Agent, &active(), &Variables::new(), access),
            Reach::Itself
        );
    }
}
