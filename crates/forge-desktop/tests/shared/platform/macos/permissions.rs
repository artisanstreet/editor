use super::*;

#[test]
fn the_control_permission_is_named_as_each_macos_version_shows_it() {
    let named = |major, minor| ControlName::on(SystemVersion { major, minor });
    assert_eq!(named(15, 7), ControlName::Accessibility);
    assert_eq!(named(26, 4), ControlName::Accessibility);
    assert_eq!(named(27, 0), ControlName::DeviceControl);
    assert_eq!(named(27, 2), ControlName::DeviceControl);
    assert_eq!(named(27, 3), ControlName::OverrideProtections);
    assert_eq!(named(28, 0), ControlName::OverrideProtections);
}
