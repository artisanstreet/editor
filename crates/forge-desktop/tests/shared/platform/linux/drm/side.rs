use super::Kind;

fn kind(pairs: &[(&str, &str)]) -> Kind {
    Kind::of(|wanted| {
        pairs
            .iter()
            .find(|(name, _)| *name == wanted)
            .map(|(_, value)| (*value).to_owned())
    })
}

#[test]
fn the_greeter_is_recognised_like_the_desktop_it_belongs_to() {
    let wayland = ("WAYLAND_DISPLAY", "wayland-0");
    assert_eq!(
        kind(&[wayland, ("XDG_CURRENT_DESKTOP", "GNOME-Greeter:GNOME")]),
        Kind::Gnome
    );
    assert_eq!(
        kind(&[wayland, ("DISPLAY", ":0"), ("DESKTOP_SESSION", "plasma")]),
        Kind::Kde
    );
    assert_eq!(kind(&[wayland]), Kind::Wayland);
    assert_eq!(kind(&[("DISPLAY", ":0")]), Kind::X11);
    assert_eq!(kind(&[]), Kind::Text);
}
