use super::{Process, surroundings};
use crate::{ipc::SessionId, platform::linux::login::Graphics};

fn process(user: u32, groups: &str, environment: &str) -> Process {
    Process {
        user,
        group: 100,
        groups: groups.to_owned(),
        environment: environment.replace(' ', "\0").into_bytes(),
    }
}

const MANAGER: &str =
    "0::/user.slice/user-1000.slice/user@1000.service/session.slice/shell.service";

#[test]
fn the_desktop_of_the_shown_session_wins_over_a_shell_elsewhere() {
    let found = surroundings(
        [
            process(
                1000,
                "0::/user.slice/user-1000.slice/session-7.scope",
                "WAYLAND_DISPLAY=wayland-9 DISPLAY=localhost:10.0 HOME=/home/a",
            ),
            process(
                1000,
                MANAGER,
                "XDG_RUNTIME_DIR=/run/user/1000 LD_PRELOAD=/tmp/x.so",
            ),
            process(
                1000,
                MANAGER,
                "WAYLAND_DISPLAY=wayland-0 DISPLAY=:0 XDG_SESSION_ID=2",
            ),
            process(1001, MANAGER, "WAYLAND_DISPLAY=wayland-1 SWAYSOCK=/x"),
        ],
        1000,
        &SessionId::new("2"),
        Graphics::Wayland,
    );
    let names: Vec<_> = found
        .variables
        .iter()
        .map(|(name, value)| format!("{name}={value}"))
        .collect();
    assert_eq!(
        names,
        [
            "DISPLAY=:0",
            "WAYLAND_DISPLAY=wayland-0",
            "XDG_RUNTIME_DIR=/run/user/1000",
            "XDG_SESSION_ID=2",
        ]
    );
    assert_eq!(found.group, Some(100));
}

#[test]
fn an_x11_session_ignores_a_nested_wayland_display() {
    let found = surroundings(
        [
            process(1000, MANAGER, "WAYLAND_DISPLAY=wayland-5"),
            process(1000, "1:name=systemd:/session-c3.scope", "DISPLAY=:0"),
        ],
        1000,
        &SessionId::new("c3"),
        Graphics::X11,
    );
    assert!(!found.variables.contains_key("WAYLAND_DISPLAY"));
    assert_eq!(found.variables["DISPLAY"], ":0");
}
