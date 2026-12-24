use super::{Method, choose};
use desktop_service::ipc::{Account, DeviceAccess, Endpoint, SessionScene};

fn pick(scene: &SessionScene, granted: bool, variables: &[(&str, &str)]) -> Method {
    let devices = if granted {
        DeviceAccess::Channel(Endpoint::Socket("/run/devices".into()))
    } else {
        DeviceAccess::Own
    };
    choose(scene, &devices, |name| {
        variables
            .iter()
            .find(|(known, _)| *known == name)
            .map(|(_, value)| (*value).to_owned())
    })
}

#[test]
fn every_session_gets_a_way_to_share_that_works_there() {
    let account = Account::new("sander");
    let active = SessionScene::Active {
        account: account.clone(),
    };
    let locked = SessionScene::Locked { account };
    let wayland = ("WAYLAND_DISPLAY", "wayland-1");
    let xwayland = ("DISPLAY", ":0");
    let gnome = [wayland, xwayland, ("XDG_CURRENT_DESKTOP", "ubuntu:GNOME")];
    let sway = [wayland, xwayland, ("XDG_CURRENT_DESKTOP", "sway")];
    let hyprland = [wayland, ("HYPRLAND_INSTANCE_SIGNATURE", "one")];
    assert_eq!(pick(&SessionScene::SignIn, true, &[]), Method::Drm);
    assert_eq!(pick(&locked, true, &gnome), Method::Drm);
    assert_eq!(pick(&active, true, &sway), Method::Drm);
    assert_eq!(pick(&active, false, &gnome), Method::Portal);
    assert_eq!(pick(&active, false, &sway), Method::Wlroots);
    assert_eq!(pick(&active, false, &hyprland), Method::Hyprland);
    assert_eq!(pick(&locked, true, &[xwayland]), Method::X11);
}
