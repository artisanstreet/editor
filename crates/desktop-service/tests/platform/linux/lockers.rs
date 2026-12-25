use super::{locks, socket_file};
use std::path::PathBuf;

#[test]
fn a_locker_is_known_by_its_whole_program_name() {
    assert!(locks("swaylock"));
    assert!(locks("kscreenlocker_greet"));
    assert!(locks("xfce4-screensaver-dialog"));
    assert!(!locks("sway"));
}

#[test]
fn a_locker_started_through_a_wrapper_or_replaced_by_an_update_still_locks() {
    assert!(locks(".swaylock-wrapped"));
    assert!(locks(".xfce4-screensaver-dialog-wrapped"));
    assert!(locks(".gtklock-wrapped_"));
    assert!(locks("i3lock (deleted)"));
}

#[test]
fn a_screensaver_waiting_in_the_background_does_not_lock() {
    assert!(!locks("xfce4-screensaver"));
    assert!(!locks("xfce4-screensav"));
    assert!(!locks("mate-screensave"));
    assert!(!locks(".xfce4-screensaver-wrapped"));
}

#[test]
fn the_message_bus_is_reached_only_through_a_socket_file() {
    let file = |address| socket_file(address, 1000).ok();
    assert_eq!(
        file("unix:path=/run/user/1000/bus,guid=2a5b33c1f05f6d0a7c0a4ed867600000"),
        Some(PathBuf::from("/run/user/1000/bus"))
    );
    assert_eq!(file("unix:abstract=/tmp/dbus-abc"), None);
    assert_eq!(file("tcp:host=localhost,port=4000"), None);
}
