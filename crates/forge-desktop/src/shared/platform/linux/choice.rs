use desktop_service::ipc::{DeviceAccess, SessionScene};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Method {
    Drm,
    Portal,
    Wlroots,
    Hyprland,
    X11,
}

enum Compositor {
    Hyprland,
    Wlroots,
    Other,
}

fn compositor(variable: &impl Fn(&str) -> Option<String>) -> Compositor {
    if variable("HYPRLAND_INSTANCE_SIGNATURE").is_some() {
        return Compositor::Hyprland;
    }
    let wlroots = variable("XDG_CURRENT_DESKTOP").is_some_and(|names| {
        names.split(':').any(|name| {
            ["sway", "river", "labwc", "wayfire", "dwl", "wlroots"]
                .iter()
                .any(|known| name.eq_ignore_ascii_case(known))
        })
    });
    if wlroots || variable("SWAYSOCK").is_some() {
        Compositor::Wlroots
    } else {
        Compositor::Other
    }
}

pub(super) fn choose(
    scene: &SessionScene,
    devices: &DeviceAccess,
    variable: impl Fn(&str) -> Option<String>,
) -> Method {
    let wayland = variable("WAYLAND_DISPLAY").is_some();
    let x11 = variable("DISPLAY").is_some();
    match (scene, devices) {
        (SessionScene::Active { .. } | SessionScene::Locked { .. }, _) if x11 && !wayland => {
            Method::X11
        }
        (SessionScene::SignIn, _) | (_, DeviceAccess::Channel(_)) => Method::Drm,
        (
            SessionScene::Active { .. } | SessionScene::Locked { .. },
            DeviceAccess::Own | DeviceAccess::Touches(_),
        ) => match compositor(&variable) {
            Compositor::Hyprland => Method::Hyprland,
            Compositor::Wlroots => Method::Wlroots,
            Compositor::Other => Method::Portal,
        },
    }
}

#[cfg(test)]
#[path = "../../../../tests/shared/platform/linux/choice.rs"]
mod tests;
